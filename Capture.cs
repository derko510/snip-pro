using System.Diagnostics;
using System.Drawing.Imaging;
using System.Numerics;
using System.Runtime.InteropServices;
using Vortice.Direct3D;
using Vortice.Direct3D11;
using Vortice.DXGI;
using Windows.Foundation.Metadata;
using Windows.Graphics.Capture;
using WinRT;
using static SnipPro.Native;
using RtD3DDevice = Windows.Graphics.DirectX.Direct3D11.IDirect3DDevice;
using RtPixelFormat = Windows.Graphics.DirectX.DirectXPixelFormat;

// WGC APIs need newer builds than SupportedOSPlatformVersion; every entry point is guarded at runtime
// (CheckPlatform + ApiInformation), so the platform analyzer is silenced for this file.
#pragma warning disable CA1416

namespace SnipPro;

/// <summary>
/// Screen capture through Windows.Graphics.Capture: one frame from every monitor, all monitors at once.
/// Unlike GDI it sees hardware-accelerated / protected-path video surfaces, and on HDR monitors it lets
/// us read the compositor's scRGB output and convert it to SDR ourselves (GDI gives a washed-out image).
///
/// Everything runs on a worker thread and the caller waits a bounded time, so a stuck driver or
/// compositor can never hang the UI: <see cref="TryCapture"/> returns null and the caller uses GDI.
/// </summary>
internal static unsafe class WgcCapture
{
    /// <summary>Max wait for every monitor's first frame, measured from the start of the capture.</summary>
    private const int FrameTimeoutMs = 300;
    /// <summary>Max time the caller blocks for a whole attempt (sessions + frames + copy-out).</summary>
    private const int CallTimeoutMs = 450;
    /// <summary>The background warm-up may take longer: it creates the D3D device (~200 ms) and JITs this code.</summary>
    private const int WarmupTimeoutMs = 5000;

    private static readonly object Gate = new();          // one attempt at a time owns the GPU state
    private static int _busy;                             // 1 while a worker is running (even if abandoned)
    private static volatile bool _unsupported;            // permanently off (old Windows, no border control, ...)
    private static int _failures;                         // consecutive failures, for back-off
    private static long _skipUntil;                       // Stopwatch timestamp; skip WGC until then
    private static Task? _warmup;

    // Cached GPU / WinRT state. Only touched while holding Gate.
    private static ID3D11Device? _device;
    private static ID3D11DeviceContext? _ctx;
    private static RtD3DDevice? _rtDevice;
    private static IDXGIFactory1? _factory;
    private static IntPtr _itemInterop;                   // IGraphicsCaptureItemInterop*
    private static readonly Dictionary<(int slot, int w, int h, Format fmt), ID3D11Texture2D> Staging = new();
    private static readonly Dictionary<uint, byte[]> HdrLuts = new();

    private static readonly Guid IID_IGraphicsCaptureItemInterop = new("3628E81B-3CAC-4C60-B7F4-23CE0E0C3356");
    private static readonly Guid IID_IGraphicsCaptureItem = new("79C3F95B-31F7-4EC2-A464-632EF5D30760");
    private static readonly Guid IID_IDirect3DDxgiInterfaceAccess = new("A9B3D012-3DF2-4EE3-B8D1-8695F457D3C1");
    private static readonly Guid IID_ID3D11Texture2D = new("6F15AAF2-D208-4E89-9AB4-489535D34F9C");

    /// <summary>Last capture's diagnostics (for logging / tests).</summary>
    public static string LastInfo { get; private set; } = "";

    /// <summary>Test hooks: FP16 scRGB → sRGB path even on SDR monitors; leave the yellow border on.</summary>
    internal static bool ForceHdrPathForTesting = false, BorderRequiredForTesting = false;

    /// <summary>
    /// Warms up automatically shortly after the app starts, so the first snip doesn't pay for D3D device
    /// creation and JIT (~250-350 ms cold vs ~16 ms warm). Background only; failures just mean GDI.
    /// </summary>
    [System.Runtime.CompilerServices.ModuleInitializer]
    internal static void ScheduleWarmup()
    {
        try { Task.Delay(1500).ContinueWith(_ => Warmup(), TaskScheduler.Default); } catch { }
    }

    /// <summary>
    /// Creates the D3D device and runs one throw-away capture in the background so the first real
    /// snip is fast. Safe to call any number of times, from any thread.
    /// </summary>
    public static void Warmup()
    {
        if (_unsupported || _warmup != null) return;
        _warmup = Task.Run(() =>
        {
            try { TryCapture(SystemInformation.VirtualScreen, WarmupTimeoutMs)?.Dispose(); }
            catch (Exception ex) { Log.Write("WGC warmup failed: " + ex.Message); }
        });
    }

    /// <summary>
    /// Captures the whole virtual screen (physical pixels) into a 32bppPArgb bitmap, or returns null if
    /// WGC is unavailable, fails, or is too slow. Never throws.
    /// </summary>
    public static Bitmap? TryCapture(Rectangle bounds) => TryCapture(bounds, CallTimeoutMs);

    private static Bitmap? TryCapture(Rectangle bounds, int timeout)
    {
        try
        {
            if (_unsupported || bounds.Width <= 0 || bounds.Height <= 0) return null;
            if (Stopwatch.GetTimestamp() < Interlocked.Read(ref _skipUntil)) return null;
            if (!CheckPlatform()) return null;

            if (Interlocked.CompareExchange(ref _busy, 1, 0) != 0)
            {
                Log.Write("WGC: previous capture still running, using GDI");
                return null;
            }

            var job = new Job();
            Task<Bitmap?> task;
            try
            {
                task = Task.Run(() =>
                {
                    try { return Run(bounds, job); }
                    finally { Volatile.Write(ref _busy, 0); }
                });
            }
            catch
            {
                Volatile.Write(ref _busy, 0);
                throw;
            }

            if (!task.Wait(timeout))
            {
                lock (job)
                {
                    if (!job.Delivered)
                    {
                        job.Abandoned = true;   // the worker disposes whatever it produces
                        NoteFailure($"WGC: capture took longer than {timeout} ms, using GDI");
                        return null;
                    }
                }
            }
            return task.Result;               // completed (Result may be null on failure)
        }
        catch (Exception ex)
        {
            NoteFailure("WGC: " + ex.GetBaseException().Message);
            return null;
        }
    }

    private sealed class Job { public bool Delivered, Abandoned; }

    private static bool CheckPlatform()
    {
        // IsBorderRequired (no yellow border) exists from Windows 10 build 20348 / Windows 11.
        // Capturing with a flashing border is worse than GDI, so older builds simply use GDI.
        if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 20348))
        {
            Disable("WGC: Windows build too old for borderless capture, using GDI");
            return false;
        }
        return true;
    }

    private static void Disable(string why)
    {
        if (!_unsupported) Log.Write(why);
        _unsupported = true;
    }

    private static void NoteFailure(string msg)
    {
        int n = Interlocked.Increment(ref _failures);
        // After repeated failures stop paying the timeout on every snip: back off 30 s, 60 s, ... 10 min.
        if (n >= 3)
        {
            int secs = Math.Min(600, 30 << Math.Min(5, n - 3));
            Interlocked.Exchange(ref _skipUntil, Stopwatch.GetTimestamp() + secs * Stopwatch.Frequency);
            msg += $" (failure #{n}, skipping WGC for {secs} s)";
        }
        Log.Write(msg);
    }

    // ------------------------------------------------------------------ the capture

    private sealed class Monitor
    {
        public IntPtr Handle;
        public Rectangle Rect;          // physical pixels, virtual-screen coordinates
        public string Device = "";
        public bool Hdr;
        public uint SdrWhiteLevel;      // DISPLAYCONFIG units: 1000 == 80 nits
    }

    private sealed class Cap
    {
        public Monitor Mon = null!;
        public GraphicsCaptureItem? Item;
        public Direct3D11CaptureFramePool? Pool;
        public GraphicsCaptureSession? Session;
        public Direct3D11CaptureFrame? Frame;
        public readonly ManualResetEventSlim Arrived = new(false);
        public bool Closed;
        public Format Format;
        public ID3D11Texture2D? Stage;  // cached; not owned
        public int W, H;
    }

    private static Bitmap? Run(Rectangle bounds, Job job)
    {
        Bitmap? bmp = null;
        try
        {
            lock (Gate)
            {
                var sw = Stopwatch.StartNew();
                EnsureDevice();
                double tDevice = sw.Elapsed.TotalMilliseconds;

                var mons = EnumMonitors(bounds);
                if (mons.Count == 0) throw new InvalidOperationException("no monitors");
                QueryHdr(mons);
                double tEnum = sw.Elapsed.TotalMilliseconds;

                var caps = new List<Cap>(mons.Count);
                try
                {
                    // 1) start every monitor's session before waiting on any of them
                    foreach (var m in mons) Start(m, caps);
                    double tStart = sw.Elapsed.TotalMilliseconds;

                    // 2) wait for one frame from each
                    foreach (var c in caps)
                    {
                        int left = FrameTimeoutMs - (int)(sw.Elapsed.TotalMilliseconds - tEnum);
                        if (left < 0 || !c.Arrived.Wait(left))
                            throw new TimeoutException($"no frame from {c.Mon.Device} within {FrameTimeoutMs} ms");
                    }
                    double tFrames = sw.Elapsed.TotalMilliseconds;

                    // 3) GPU copy every frame into a CPU-readable staging texture
                    for (int i = 0; i < caps.Count; i++) CopyToStaging(caps[i], i);

                    // frames are copied; stop capturing right away
                    foreach (var c in caps) Stop(c);

                    // 4) map and write into the bitmap
                    bmp = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format32bppPArgb);
                    var data = bmp.LockBits(new Rectangle(Point.Empty, bounds.Size), ImageLockMode.WriteOnly, PixelFormat.Format32bppPArgb);
                    try
                    {
                        if (!Covers(mons, bounds)) ClearOpaqueBlack(data);
                        foreach (var c in caps) MapInto(c, bounds, data);
                    }
                    finally { bmp.UnlockBits(data); }

                    double tTotal = sw.Elapsed.TotalMilliseconds;
                    LastInfo = $"WGC {tTotal:0.0} ms (device {tDevice:0.0}, enum {tEnum - tDevice:0.0}, start {tStart - tEnum:0.0}, " +
                               $"frames {tFrames - tStart:0.0}, copy {tTotal - tFrames:0.0}) " +
                               string.Join(", ", mons.Select(m => $"{m.Device} {m.Rect.Width}x{m.Rect.Height}@{m.Rect.X},{m.Rect.Y}" +
                                                                  (m.Hdr ? $" HDR white={m.SdrWhiteLevel * 80 / 1000}nits" : " SDR")));
                }
                finally
                {
                    foreach (var c in caps) Stop(c);
                }
            }

            Interlocked.Exchange(ref _failures, 0);
            lock (job)
            {
                if (job.Abandoned) { bmp.Dispose(); return null; }
                job.Delivered = true;
                return bmp;
            }
        }
        catch (Exception ex)
        {
            bmp?.Dispose();
            bool abandoned;
            lock (job) abandoned = job.Abandoned;
            if (!abandoned) NoteFailure("WGC capture failed: " + ex.GetBaseException().GetType().Name + ": " + ex.GetBaseException().Message);
            else Log.Write("WGC (abandoned attempt) failed: " + ex.GetBaseException().Message);
            // A late frame is not a device problem; anything else may be, so start clean next time.
            if (ex is not TimeoutException) lock (Gate) ResetDevice();
            return null;
        }
    }

    private static Cap Start(Monitor m, List<Cap> owner)
    {
        var c = new Cap { Mon = m, Format = m.Hdr ? Format.R16G16B16A16_Float : Format.B8G8R8A8_UNorm };
        owner.Add(c);   // registered first so a half-built capture is still cleaned up by the caller
        c.Item = CreateItemForMonitor(m.Handle);
        var size = c.Item.Size;
        c.Pool = Direct3D11CaptureFramePool.CreateFreeThreaded(_rtDevice!,
            m.Hdr ? RtPixelFormat.R16G16B16A16Float : RtPixelFormat.B8G8R8A8UIntNormalized, 1, size);
        c.Pool.FrameArrived += (pool, _) =>
        {
            try
            {
                var f = pool.TryGetNextFrame();
                if (f == null) return;
                bool keep;
                lock (c) { keep = !c.Closed && c.Frame == null; if (keep) c.Frame = f; }
                if (!keep) f.Dispose();
                c.Arrived.Set();
            }
            catch { /* never let an exception escape onto the WinRT thread pool */ }
        };
        c.Session = c.Pool.CreateCaptureSession(c.Item);
        c.Session.IsCursorCaptureEnabled = false;   // the overlay draws the live cursor itself
        // No yellow frame around the monitor. If Windows refuses, a flashing border on every snip is
        // worse than GDI's shortcomings, so turn WGC off for the rest of the session.
        bool borderOff;
        try
        {
            c.Session.IsBorderRequired = BorderRequiredForTesting;
            borderOff = !c.Session.IsBorderRequired;
        }
        catch (Exception ex)
        {
            Disable("WGC: cannot disable capture border (" + ex.Message + "), using GDI");
            throw new NotSupportedException("border cannot be disabled", ex);
        }
        if (!borderOff && !BorderRequiredForTesting)
        {
            Disable("WGC: capture border could not be disabled, using GDI");
            throw new NotSupportedException("border cannot be disabled");
        }
        c.Session.StartCapture();
        return c;
    }

    private static void Stop(Cap c)
    {
        Direct3D11CaptureFrame? f;
        lock (c) { c.Closed = true; f = c.Frame; c.Frame = null; }
        try { f?.Dispose(); } catch { }
        try { c.Session?.Dispose(); } catch { }
        try { c.Pool?.Dispose(); } catch { }
        c.Session = null; c.Pool = null; c.Item = null;
    }

    private static void CopyToStaging(Cap c, int slot)
    {
        var frame = c.Frame ?? throw new InvalidOperationException("frame missing");
        using var surface = frame.Surface;
        using var tex = TextureFromSurface(surface);
        var desc = tex.Description;
        c.W = Math.Min((int)desc.Width, c.Mon.Rect.Width);
        c.H = Math.Min((int)desc.Height, c.Mon.Rect.Height);
        c.Stage = GetStaging(slot, (int)desc.Width, (int)desc.Height, desc.Format);
        c.Format = desc.Format;
        _ctx!.CopyResource(c.Stage, tex);
    }

    private static void MapInto(Cap c, Rectangle bounds, BitmapData data)
    {
        var map = _ctx!.Map(c.Stage!, 0, MapMode.Read, Vortice.Direct3D11.MapFlags.None);
        try
        {
            // Visible part of this monitor inside the bitmap.
            var r = Rectangle.Intersect(new Rectangle(c.Mon.Rect.Location, new Size(c.W, c.H)), bounds);
            if (r.Width <= 0 || r.Height <= 0) return;
            int sx = r.X - c.Mon.Rect.X, sy = r.Y - c.Mon.Rect.Y;
            int dx = r.X - bounds.X, dy = r.Y - bounds.Y;
            byte* src0 = (byte*)map.DataPointer;
            byte* dst0 = (byte*)data.Scan0;
            int srcPitch = (int)map.RowPitch, dstPitch = data.Stride, w = r.Width;

            if (c.Format == Format.R16G16B16A16_Float)
            {
                var lut = GetLut(c.Mon.SdrWhiteLevel);
                ForRows(r.Height, y =>
                {
                    ushort* s = (ushort*)(src0 + (long)(sy + y) * srcPitch) + sx * 4;
                    uint* d = (uint*)(dst0 + (long)(dy + y) * dstPitch) + dx;
                    fixed (byte* l = lut)
                        for (int x = 0; x < w; x++, s += 4)
                            d[x] = 0xFF000000u | ((uint)l[s[0]] << 16) | ((uint)l[s[1]] << 8) | l[s[2]];
                });
            }
            else if (c.Format == Format.B8G8R8A8_UNorm)
            {
                ForRows(r.Height, y =>
                {
                    uint* s = (uint*)(src0 + (long)(sy + y) * srcPitch) + sx;
                    uint* d = (uint*)(dst0 + (long)(dy + y) * dstPitch) + dx;
                    Buffer.MemoryCopy(s, d, (long)w * 4, (long)w * 4);
                    ForceOpaque(d, w);
                });
            }
            else throw new NotSupportedException("unexpected frame format " + c.Format);
        }
        finally { _ctx!.Unmap(c.Stage!, 0); }
    }

    private static void ForRows(int rows, Action<int> body)
    {
        const int Chunk = 32;
        int chunks = (rows + Chunk - 1) / Chunk;
        Parallel.For(0, chunks, ci =>
        {
            int end = Math.Min(rows, (ci + 1) * Chunk);
            for (int y = ci * Chunk; y < end; y++) body(y);
        });
    }

    private static void ForceOpaque(uint* d, int n)
    {
        int i = 0;
        if (Vector.IsHardwareAccelerated && n >= Vector<uint>.Count)
        {
            var a = new Vector<uint>(0xFF000000u);
            for (; i <= n - Vector<uint>.Count; i += Vector<uint>.Count)
                *(Vector<uint>*)(d + i) |= a;   // unaligned load/store via pointer is fine for Vector<T>
        }
        for (; i < n; i++) d[i] |= 0xFF000000u;
    }

    private static bool Covers(List<Monitor> mons, Rectangle bounds)
    {
        long area = 0;
        foreach (var m in mons)
        {
            var r = Rectangle.Intersect(m.Rect, bounds);
            area += (long)r.Width * r.Height;
        }
        // Monitors don't overlap (except when mirrored), so full coverage <=> areas add up.
        return area == (long)bounds.Width * bounds.Height && mons.Count == mons.Select(m => m.Rect).Distinct().Count();
    }

    private static void ClearOpaqueBlack(BitmapData data)
    {
        byte* p = (byte*)data.Scan0;
        int w = data.Width, stride = data.Stride;
        ForRows(data.Height, y => new Span<uint>(p + (long)y * stride, w).Fill(0xFF000000u));
    }

    // ------------------------------------------------------------------ HDR → SDR

    /// <summary>
    /// 64K-entry table: FP16 scRGB channel (raw half bits) → 8-bit sRGB. scRGB 1.0 = 80 nits; the user's
    /// "SDR content brightness" maps to SdrWhiteLevel/1000, so dividing by that puts SDR white at 1.0
    /// (exactly how the desktop looks), then clip and apply the sRGB curve. HDR highlights above SDR
    /// white clip, which is what an SDR screenshot of an HDR desktop should do.
    /// </summary>
    private static byte[] GetLut(uint sdrWhiteLevel)
    {
        if (sdrWhiteLevel < 1000 || sdrWhiteLevel > 20000) sdrWhiteLevel = 1000;
        if (HdrLuts.TryGetValue(sdrWhiteLevel, out var lut)) return lut;
        lut = new byte[65536];
        float scale = 1000f / sdrWhiteLevel;
        for (int i = 0; i < 65536; i++)
        {
            float v = (float)BitConverter.UInt16BitsToHalf((ushort)i) * scale;
            if (!(v > 0f)) v = 0f;                 // negatives (out of sRGB gamut) and NaN
            if (v > 1f) v = 1f;
            float s = v <= 0.0031308f ? v * 12.92f : 1.055f * MathF.Pow(v, 1f / 2.4f) - 0.055f;
            lut[i] = (byte)Math.Clamp((int)MathF.Round(s * 255f), 0, 255);
        }
        if (HdrLuts.Count > 8) HdrLuts.Clear();
        HdrLuts[sdrWhiteLevel] = lut;
        return lut;
    }

    private static void QueryHdr(List<Monitor> mons)
    {
        try
        {
            if (_factory == null || !_factory.IsCurrent)
            {
                _factory?.Dispose();
                _factory = DXGI.CreateDXGIFactory1<IDXGIFactory1>();
            }
            var hdr = new HashSet<IntPtr>();
            for (uint a = 0; _factory.EnumAdapters1(a, out var adapter).Success; a++)
            {
                using (adapter)
                    for (uint o = 0; adapter.EnumOutputs(o, out var output).Success; o++)
                    {
                        using (output)
                        using (var o6 = output.QueryInterfaceOrNull<IDXGIOutput6>())
                        {
                            if (o6 == null) continue;
                            var d = o6.Description1;
                            if (d.ColorSpace == ColorSpaceType.RgbFullG2084NoneP2020) hdr.Add(d.Monitor);
                        }
                    }
            }
            foreach (var m in mons) m.Hdr = ForceHdrPathForTesting || hdr.Contains(m.Handle);
            if (mons.Any(m => m.Hdr)) ReadSdrWhiteLevels(mons);
        }
        catch (Exception ex)
        {
            // Can't tell → assume SDR (8-bit capture, same as before). Worst case HDR looks like GDI did.
            Log.Write("WGC: HDR query failed: " + ex.Message);
        }
    }

    private static void ReadSdrWhiteLevels(List<Monitor> mons)
    {
        foreach (var m in mons) m.SdrWhiteLevel = 1000;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, out uint np, out uint nm) != 0) return;
        var paths = new DISPLAYCONFIG_PATH_INFO[np];
        var modes = new byte[Math.Max(1, nm) * 64];
        fixed (byte* pm = modes)
            if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, ref np, paths, ref nm, (IntPtr)pm, IntPtr.Zero) != 0) return;

        for (int i = 0; i < np; i++)
        {
            var src = new DISPLAYCONFIG_SOURCE_DEVICE_NAME();
            src.header.type = 1; // DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME
            src.header.size = (uint)sizeof(DISPLAYCONFIG_SOURCE_DEVICE_NAME);
            src.header.adapterId = paths[i].sourceAdapterId;
            src.header.id = paths[i].sourceId;
            if (DisplayConfigGetDeviceInfo(&src.header) != 0) continue;
            string gdi = new string(src.viewGdiDeviceName);

            var white = new DISPLAYCONFIG_SDR_WHITE_LEVEL();
            white.header.type = 11; // DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL
            white.header.size = (uint)sizeof(DISPLAYCONFIG_SDR_WHITE_LEVEL);
            white.header.adapterId = paths[i].targetAdapterId;
            white.header.id = paths[i].targetId;
            if (DisplayConfigGetDeviceInfo(&white.header) != 0) continue;

            foreach (var m in mons)
                if (string.Equals(m.Device, gdi, StringComparison.OrdinalIgnoreCase)) m.SdrWhiteLevel = white.SDRWhiteLevel;
        }
    }

    // ------------------------------------------------------------------ device / interop

    private static void EnsureDevice()
    {
        if (_device != null)
        {
            if (_device.DeviceRemovedReason.Success) return;
            Log.Write("WGC: D3D device removed (" + _device.DeviceRemovedReason + "), recreating");
            ResetDevice();
        }

        if (!GraphicsCaptureSession.IsSupported()) { Disable("WGC: GraphicsCaptureSession not supported, using GDI"); throw new NotSupportedException("WGC not supported"); }
        if (!ApiInformation.IsPropertyPresent("Windows.Graphics.Capture.GraphicsCaptureSession", "IsBorderRequired") ||
            !ApiInformation.IsPropertyPresent("Windows.Graphics.Capture.GraphicsCaptureSession", "IsCursorCaptureEnabled"))
        {
            Disable("WGC: borderless capture not available, using GDI");
            throw new NotSupportedException("no IsBorderRequired");
        }

        var levels = new[] { FeatureLevel.Level_11_1, FeatureLevel.Level_11_0, FeatureLevel.Level_10_1, FeatureLevel.Level_10_0 };
        D3D11.D3D11CreateDevice(null, DriverType.Hardware, DeviceCreationFlags.BgraSupport, levels, out ID3D11Device dev, out ID3D11DeviceContext ctx).CheckError();
        _device = dev; _ctx = ctx;
        using (var mt = dev.QueryInterfaceOrNull<ID3D11Multithread>()) mt?.SetMultithreadProtected(true);

        using var dxgi = dev.QueryInterface<IDXGIDevice>();
        Marshal.ThrowExceptionForHR(CreateDirect3D11DeviceFromDXGIDevice(dxgi.NativePointer, out var insp));
        try { _rtDevice = MarshalInterface<RtD3DDevice>.FromAbi(insp); }
        finally { Marshal.Release(insp); }
    }

    private static void ResetDevice()
    {
        foreach (var t in Staging.Values) try { t.Dispose(); } catch { }
        Staging.Clear();
        try { (_rtDevice as IDisposable)?.Dispose(); } catch { }
        try { _ctx?.ClearState(); _ctx?.Dispose(); } catch { }
        try { _device?.Dispose(); } catch { }
        try { _factory?.Dispose(); } catch { }
        _rtDevice = null; _ctx = null; _device = null; _factory = null;
        if (_itemInterop != IntPtr.Zero) { try { Marshal.Release(_itemInterop); } catch { } _itemInterop = IntPtr.Zero; }
    }

    private static ID3D11Texture2D GetStaging(int slot, int w, int h, Format fmt)
    {
        var key = (slot, w, h, fmt);
        if (Staging.TryGetValue(key, out var t)) return t;
        // Monitor layout changed: drop textures this slot no longer uses.
        foreach (var k in Staging.Keys.Where(k => k.slot == slot).ToList()) { Staging[k].Dispose(); Staging.Remove(k); }
        t = _device!.CreateTexture2D(new Texture2DDescription
        {
            Width = (uint)w, Height = (uint)h, MipLevels = 1, ArraySize = 1, Format = fmt,
            SampleDescription = new SampleDescription(1, 0),
            Usage = ResourceUsage.Staging, BindFlags = BindFlags.None,
            CPUAccessFlags = CpuAccessFlags.Read, MiscFlags = ResourceOptionFlags.None,
        });
        Staging[key] = t;
        return t;
    }

    private static GraphicsCaptureItem CreateItemForMonitor(IntPtr hmon)
    {
        if (_itemInterop == IntPtr.Zero)
        {
            const string cls = "Windows.Graphics.Capture.GraphicsCaptureItem";
            Marshal.ThrowExceptionForHR(WindowsCreateString(cls, cls.Length, out var hs));
            try
            {
                var iid = IID_IGraphicsCaptureItemInterop;
                Marshal.ThrowExceptionForHR(RoGetActivationFactory(hs, ref iid, out _itemInterop));
            }
            finally { WindowsDeleteString(hs); }
        }

        // IGraphicsCaptureItemInterop: IUnknown(0..2), CreateForWindow(3), CreateForMonitor(4)
        var vtbl = *(IntPtr**)_itemInterop;
        var create = (delegate* unmanaged[Stdcall]<IntPtr, IntPtr, Guid*, IntPtr*, int>)vtbl[4];
        Guid itemIid = IID_IGraphicsCaptureItem;
        IntPtr p;
        Marshal.ThrowExceptionForHR(create(_itemInterop, hmon, &itemIid, &p));
        try { return GraphicsCaptureItem.FromAbi(p); }
        finally { Marshal.Release(p); }
    }

    private static ID3D11Texture2D TextureFromSurface(Windows.Graphics.DirectX.Direct3D11.IDirect3DSurface surface)
    {
        IntPtr unk = ((IWinRTObject)surface).NativeObject.ThisPtr;
        Guid accessIid = IID_IDirect3DDxgiInterfaceAccess;
        Marshal.ThrowExceptionForHR(Marshal.QueryInterface(unk, ref accessIid, out var access));
        try
        {
            // IDirect3DDxgiInterfaceAccess: IUnknown(0..2), GetInterface(3)
            var vtbl = *(IntPtr**)access;
            var get = (delegate* unmanaged[Stdcall]<IntPtr, Guid*, IntPtr*, int>)vtbl[3];
            Guid texIid = IID_ID3D11Texture2D;
            IntPtr tex;
            Marshal.ThrowExceptionForHR(get(access, &texIid, &tex));
            return new ID3D11Texture2D(tex);   // takes ownership of the reference
        }
        finally { Marshal.Release(access); }
    }

    private static List<Monitor> EnumMonitors(Rectangle bounds)
    {
        var list = new List<Monitor>();
        EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (IntPtr h, IntPtr _, ref RECT _, IntPtr _) =>
        {
            var mi = new MONITORINFOEX { cbSize = Marshal.SizeOf<MONITORINFOEX>() };
            if (GetMonitorInfo(h, ref mi))
            {
                var r = mi.rcMonitor.ToRectangle();
                if (r.Width > 0 && r.Height > 0 && r.IntersectsWith(bounds))
                    list.Add(new Monitor { Handle = h, Rect = r, Device = mi.szDevice ?? "" });
            }
            return true;
        }, IntPtr.Zero);
        return list;
    }

    // ------------------------------------------------------------------ P/Invoke

    [DllImport("d3d11.dll", ExactSpelling = true)]
    private static extern int CreateDirect3D11DeviceFromDXGIDevice(IntPtr dxgiDevice, out IntPtr graphicsDevice);

    [DllImport("combase.dll", ExactSpelling = true)]
    private static extern int RoGetActivationFactory(IntPtr activatableClassId, ref Guid iid, out IntPtr factory);

    [DllImport("combase.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern int WindowsCreateString(string src, int length, out IntPtr hstring);

    [DllImport("combase.dll", ExactSpelling = true)]
    private static extern int WindowsDeleteString(IntPtr hstring);

    private const uint QDC_ONLY_ACTIVE_PATHS = 2;

    [StructLayout(LayoutKind.Sequential)]
    private struct LUID { public uint Low; public int High; }

    [StructLayout(LayoutKind.Sequential)]
    private struct DISPLAYCONFIG_PATH_INFO
    {
        public LUID sourceAdapterId; public uint sourceId, sourceModeInfoIdx, sourceStatusFlags;
        public LUID targetAdapterId; public uint targetId, targetModeInfoIdx, outputTechnology, rotation, scaling;
        public uint refreshNumerator, refreshDenominator, scanLineOrdering, targetAvailable, targetStatusFlags;
        public uint flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DISPLAYCONFIG_DEVICE_INFO_HEADER { public uint type, size; public LUID adapterId; public uint id; }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DISPLAYCONFIG_SOURCE_DEVICE_NAME
    {
        public DISPLAYCONFIG_DEVICE_INFO_HEADER header;
        public fixed char viewGdiDeviceName[32];
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DISPLAYCONFIG_SDR_WHITE_LEVEL { public DISPLAYCONFIG_DEVICE_INFO_HEADER header; public uint SDRWhiteLevel; }

    [DllImport("user32.dll")]
    private static extern int GetDisplayConfigBufferSizes(uint flags, out uint numPaths, out uint numModes);

    [DllImport("user32.dll")]
    private static extern int QueryDisplayConfig(uint flags, ref uint numPaths, [Out] DISPLAYCONFIG_PATH_INFO[] paths,
                                                 ref uint numModes, IntPtr modes, IntPtr topologyId);

    [DllImport("user32.dll")]
    private static extern int DisplayConfigGetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_HEADER* packet);
}
