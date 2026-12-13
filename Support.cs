using System.Diagnostics;
using System.Drawing.Imaging;
using System.Text;
using System.Text.Json;
using Microsoft.Win32;
using static SnipPro.Native;

namespace SnipPro;

internal enum SnipMode { Rectangle, Window, FullScreen, Freeform }

internal static class Log
{
    public static readonly string Dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "SnipPro");
    private static readonly object Gate = new();

    public static void Write(string line)
    {
        try
        {
            lock (Gate)
            {
                Directory.CreateDirectory(Dir);
                var path = Path.Combine(Dir, "snip.log");
                if (File.Exists(path) && new FileInfo(path).Length > 1_000_000) File.Delete(path);
                File.AppendAllText(path, $"{DateTime.Now:yyyy-MM-dd HH:mm:ss.fff}  {line}{Environment.NewLine}");
            }
        }
        catch { }
    }
}

internal sealed class Settings
{
    public SnipMode Mode { get; set; } = SnipMode.Rectangle;
    public bool AutoSave { get; set; } = true;
    public bool PrintScreen { get; set; } = false;
    public string SaveFolder { get; set; } = DefaultFolder;
    public bool FirstRunDone { get; set; }
    public bool ShowPreview { get; set; } = false;
    public bool OpenMarkup { get; set; } = false;
    public bool ShowTrayIcon { get; set; } = false; // the app window is the main way in; the tray icon is optional
    public string? ExitedSession { get; set; }

    // Keyboard shortcuts, stored as text like "Win+Shift+S". Empty = not set.
    public string HotkeySnip { get; set; } = "Win+Shift+S";
    public string HotkeyWindow { get; set; } = "";
    public string HotkeyFullScreen { get; set; } = "";
    public string HotkeyMarkUp { get; set; } = "";

    public string GetHotkey(HotkeyAction a) => a switch
    {
        HotkeyAction.Snip => HotkeySnip,
        HotkeyAction.SnipWindow => HotkeyWindow,
        HotkeyAction.SnipFullScreen => HotkeyFullScreen,
        _ => HotkeyMarkUp,
    };

    public void SetHotkey(HotkeyAction a, string value)
    {
        switch (a)
        {
            case HotkeyAction.Snip: HotkeySnip = value; break;
            case HotkeyAction.SnipWindow: HotkeyWindow = value; break;
            case HotkeyAction.SnipFullScreen: HotkeyFullScreen = value; break;
            default: HotkeyMarkUp = value; break;
        }
    }

    public static string DefaultFolder =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyPictures), "Screenshots");

    private static string FilePath => Path.Combine(Log.Dir, "settings.json");

    public static Settings Load()
    {
        try
        {
            foreach (var old in new[] { "SnipeX", "Snipe", "Snip" }) // earlier names of this app
            {
                var legacy = Path.Combine(Path.GetDirectoryName(Log.Dir)!, old, "settings.json");
                if (!File.Exists(FilePath) && File.Exists(legacy)) { Directory.CreateDirectory(Log.Dir); File.Copy(legacy, FilePath); }
            }

            if (File.Exists(FilePath))
                return JsonSerializer.Deserialize<Settings>(File.ReadAllText(FilePath)) ?? new Settings();
        }
        catch (Exception ex) { Log.Write("settings load: " + ex.Message); }
        return new Settings();
    }

    public void Save()
    {
        try
        {
            Directory.CreateDirectory(Log.Dir);
            File.WriteAllText(FilePath, JsonSerializer.Serialize(this, new JsonSerializerOptions { WriteIndented = true }));
        }
        catch (Exception ex) { Log.Write("settings save: " + ex.Message); }
    }
}

/// <summary>
/// Starts Snip at sign-in through Task Scheduler instead of the Run key. The trigger repeats every
/// minute and the task ignores new runs while Snip is alive, so if Snip ever stops it is back within
/// a minute. Optionally runs with admin rights so the shortcut also works over admin windows.
/// </summary>
internal static class Autostart
{
    private const string TaskName = "SnipPro";
    private const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

    public static bool IsElevated
    {
        get
        {
            using var id = System.Security.Principal.WindowsIdentity.GetCurrent();
            return new System.Security.Principal.WindowsPrincipal(id).IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator);
        }
    }

    /// <summary>True when installed from the Microsoft Store (MSIX). Then Windows' StartupTask is used instead.</summary>
    public static bool IsPackaged { get; } = DetectPackage();

    private const string StoreStartupId = "SnipProStartup"; // matches the manifest's uap5:StartupTask TaskId

    private static bool DetectPackage()
    {
        try { uint len = 0; return Native.GetCurrentPackageFullName(ref len, null) != 15700; } // APPMODEL_ERROR_NO_PACKAGE
        catch { return false; }
    }

    /// <summary>Store build only: Windows started us at sign-in through the StartupTask (stay in the background).</summary>
    public static bool LaunchedByStartupTask()
    {
        if (!IsPackaged) return false;
        try { return Windows.ApplicationModel.AppInstance.GetActivatedEventArgs()?.Kind == Windows.ApplicationModel.Activation.ActivationKind.StartupTask; }
        catch { return false; }
    }

    private static Windows.ApplicationModel.StartupTask StoreTask() =>
        Windows.ApplicationModel.StartupTask.GetAsync(StoreStartupId).AsTask().GetAwaiter().GetResult();

    public static bool TaskExists()
    {
        if (IsPackaged)
        {
            try { return StoreTask().State is Windows.ApplicationModel.StartupTaskState.Enabled or Windows.ApplicationModel.StartupTaskState.EnabledByPolicy; }
            catch { return false; }
        }
        return Schtasks($"/query /tn {TaskName}", out _) == 0;
    }

    public static bool TaskIsElevated() => Schtasks($"/query /tn {TaskName} /xml", out var xml) == 0 && xml.Contains("HighestAvailable");

    /// <summary>Create or replace the task. Admin mode (or replacing an admin task) shows one UAC prompt.</summary>
    public static bool Install(bool admin, out string error)
    {
        error = "";
        if (IsPackaged)
        {
            try
            {
                var state = StoreTask().RequestEnableAsync().AsTask().GetAwaiter().GetResult();
                if (state is Windows.ApplicationModel.StartupTaskState.Enabled or Windows.ApplicationModel.StartupTaskState.EnabledByPolicy) return true;
                error = state == Windows.ApplicationModel.StartupTaskState.DisabledByUser
                    ? "Turned off in Settings > Apps > Startup. Turn Snip Pro on there."
                    : "Startup is blocked by policy.";
                return false;
            }
            catch (Exception ex) { error = ex.Message; return false; }
        }
        var file = Path.Combine(Path.GetTempPath(), "snip-task.xml");
        File.WriteAllText(file, Xml(admin), Encoding.Unicode);
        var args = $"/create /tn {TaskName} /xml \"{file}\" /f";
        bool needAdmin = (admin || TaskIsElevated()) && !IsElevated;
        int code = needAdmin ? SchtasksElevated(args, out error) : Schtasks(args, out error);
        try { File.Delete(file); } catch { }
        if (code == 0) RemoveRunKey();
        return code == 0;
    }

    public static bool Remove(out string error)
    {
        error = "";
        if (IsPackaged)
        {
            try { StoreTask().Disable(); return true; } catch (Exception ex) { error = ex.Message; return false; }
        }
        var args = $"/delete /tn {TaskName} /f";
        int code = TaskIsElevated() && !IsElevated ? SchtasksElevated(args, out error) : Schtasks(args, out error);
        RemoveRunKey();
        return code == 0;
    }

    /// <summary>Start the task's copy of Snip a moment after this one exits.</summary>
    public static void RelaunchViaTaskAfterExit()
    {
        Process.Start(new ProcessStartInfo("cmd.exe", $"/c ping -n 3 127.0.0.1 >nul & schtasks /run /tn {TaskName}")
        {
            CreateNoWindow = true,
            UseShellExecute = false,
            WindowStyle = ProcessWindowStyle.Hidden,
        });
    }

    /// <summary>Older builds used the Run key. Move them over to the task.</summary>
    public static void MigrateFromRunKey()
    {
        if (IsPackaged) return;
        using var k = Registry.CurrentUser.OpenSubKey(RunKey);
        if (k?.GetValue("Snip") == null && k?.GetValue("SnipPro") == null) return;
        if (!TaskExists()) Install(false, out _);
        RemoveRunKey();
    }

    private static void RemoveRunKey()
    {
        try { using var k = Registry.CurrentUser.OpenSubKey(RunKey, true); k?.DeleteValue("Snip", false); k?.DeleteValue("SnipPro", false); } catch { }
    }

    private static string Xml(bool admin)
    {
        using var id = System.Security.Principal.WindowsIdentity.GetCurrent();
        var user = System.Security.SecurityElement.Escape(id.Name);
        var exe = System.Security.SecurityElement.Escape(Environment.ProcessPath ?? "");
        return $"""
            <?xml version="1.0" encoding="UTF-16"?>
            <Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
              <RegistrationInfo>
                <Description>Snip Pro: Win+Shift+S screenshot tool. Starts at sign-in and comes back within a minute if it stops.</Description>
              </RegistrationInfo>
              <Triggers>
                <LogonTrigger>
                  <Enabled>true</Enabled>
                  <UserId>{user}</UserId>
                  <Repetition><Interval>PT1M</Interval><StopAtDurationEnd>false</StopAtDurationEnd></Repetition>
                </LogonTrigger>
              </Triggers>
              <Principals>
                <Principal id="Author">
                  <UserId>{user}</UserId>
                  <LogonType>InteractiveToken</LogonType>
                  <RunLevel>{(admin ? "HighestAvailable" : "LeastPrivilege")}</RunLevel>
                </Principal>
              </Principals>
              <Settings>
                <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
                <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
                <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
                <StartWhenAvailable>true</StartWhenAvailable>
                <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
                <AllowStartOnDemand>true</AllowStartOnDemand>
                <Enabled>true</Enabled>
                <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
                <Priority>4</Priority>
              </Settings>
              <Actions Context="Author">
                <Exec><Command>{exe}</Command><Arguments>--background</Arguments></Exec>
              </Actions>
            </Task>
            """;
    }

    private static int Schtasks(string args, out string output)
    {
        try
        {
            using var p = Process.Start(new ProcessStartInfo("schtasks.exe", args)
            {
                CreateNoWindow = true, UseShellExecute = false,
                RedirectStandardOutput = true, RedirectStandardError = true,
            })!;
            output = p.StandardOutput.ReadToEnd() + p.StandardError.ReadToEnd();
            p.WaitForExit(10_000);
            return p.ExitCode;
        }
        catch (Exception ex) { output = ex.Message; return -1; }
    }

    private static int SchtasksElevated(string args, out string error)
    {
        error = "";
        try
        {
            using var p = Process.Start(new ProcessStartInfo("schtasks.exe", args)
            {
                UseShellExecute = true, Verb = "runas", WindowStyle = ProcessWindowStyle.Hidden,
            })!;
            p.WaitForExit(30_000);
            return p.ExitCode;
        }
        catch (System.ComponentModel.Win32Exception ex) when (ex.NativeErrorCode == 1223)
        {
            error = "cancelled";
            return -1;
        }
        catch (Exception ex) { error = ex.Message; return -1; }
    }
}

/// <summary>Freezes the screen and finds the windows that are on it.</summary>
internal static class ScreenGrab
{
    public static Bitmap CaptureVirtualScreen(out Rectangle bounds)
    {
        // Windows.Graphics.Capture first (HDR-correct, sees GPU/video content, fast);
        // GDI whenever WGC is unavailable, fails or is slow. Never throws from WGC.
        bounds = SystemInformation.VirtualScreen;
        var wgc = WgcCapture.TryCapture(bounds);
        if (wgc != null) return wgc;
        return CaptureVirtualScreenGdi(out bounds);
    }

    public static Bitmap CaptureVirtualScreenGdi(out Rectangle bounds)
    {
        bounds = SystemInformation.VirtualScreen;
        var bmp = new Bitmap(bounds.Width, bounds.Height, PixelFormat.Format32bppPArgb);
        using var g = Graphics.FromImage(bmp);
        g.CopyFromScreen(bounds.Location, Point.Empty, bounds.Size, CopyPixelOperation.SourceCopy);
        return bmp;
    }

    /// <summary>Visible top-level windows, front to back, in screen coordinates.</summary>
    public static List<Rectangle> VisibleWindows()
    {
        var list = new List<Rectangle>();
        uint me = (uint)Environment.ProcessId;
        var cls = new StringBuilder(64);

        EnumWindows((h, _) =>
        {
            if (!IsWindowVisible(h) || IsIconic(h)) return true;
            GetWindowThreadProcessId(h, out var pid);
            if (pid == me) return true;
            if (DwmGetWindowAttribute(h, DWMWA_CLOAKED, out int cloaked, 4) == 0 && cloaked != 0) return true;

            cls.Clear();
            GetClassName(h, cls, cls.Capacity);
            var c = cls.ToString();
            if (c is "Progman" or "WorkerW") return true;

            int ex = GetWindowLong(h, GWL_EXSTYLE);
            bool tool = (ex & WS_EX_TOOLWINDOW) != 0;
            if (GetWindowTextLength(h) == 0 && c != "Shell_TrayWnd" && c != "Shell_SecondaryTrayWnd" && !c.StartsWith("#32768")) return true;
            if (tool && GetWindowTextLength(h) == 0 && !c.StartsWith("#32768")) return true;

            Rectangle r = DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, out RECT rc, 16) == 0
                ? rc.ToRectangle()
                : (GetWindowRect(h, out var wr) ? wr.ToRectangle() : Rectangle.Empty);
            if (r.Width > 4 && r.Height > 4) list.Add(r);
            return true;
        }, IntPtr.Zero);

        return list;
    }
}

/// <summary>Clipboard and disk output.</summary>
internal static class Output
{
    public static bool CopyToClipboard(Bitmap bmp, bool hasTransparency)
    {
        // Other apps (password managers, remote desktop, browsers) briefly lock the clipboard.
        // Retry a few rounds rather than silently dropping the snip.
        for (int attempt = 0; attempt < 4; attempt++)
        {
            try
            {
                var data = new DataObject();
                var png = new MemoryStream();
                bmp.Save(png, ImageFormat.Png);
                data.SetData("PNG", false, png);

                if (hasTransparency)
                {
                    using var flat = new Bitmap(bmp.Width, bmp.Height, PixelFormat.Format24bppRgb);
                    using (var g = Graphics.FromImage(flat)) { g.Clear(Color.White); g.DrawImageUnscaled(bmp, 0, 0); }
                    data.SetImage(new Bitmap(flat));
                }
                else
                {
                    data.SetImage(new Bitmap(bmp));
                }

                Clipboard.SetDataObject(data, true, 10, 60);
                return true;
            }
            catch (Exception ex)
            {
                Log.Write($"clipboard attempt {attempt + 1}: {ex.Message}");
                Thread.Sleep(120);
            }
        }
        return false;
    }

    public static string SaveTo(Bitmap bmp, string folder)
    {
        Directory.CreateDirectory(folder);
        var stamp = DateTime.Now.ToString("yyyy-MM-dd HHmmss");
        var path = Path.Combine(folder, $"Snip Pro {stamp}.png");
        for (int i = 2; File.Exists(path); i++) path = Path.Combine(folder, $"Snip Pro {stamp} ({i}).png");
        bmp.Save(path, ImageFormat.Png);
        return path;
    }

    public static void Open(string path)
    {
        try { Process.Start(new ProcessStartInfo(path) { UseShellExecute = true }); }
        catch (Exception ex) { Log.Write("open: " + ex.Message); }
    }

    public static void Reveal(string path)
    {
        try
        {
            if (File.Exists(path)) Process.Start("explorer.exe", $"/select,\"{path}\"");
            else Process.Start(new ProcessStartInfo(Path.GetDirectoryName(path) ?? path) { UseShellExecute = true });
        }
        catch (Exception ex) { Log.Write("reveal: " + ex.Message); }
    }
}

/// <summary>Shared palette and type for the overlay, toast and tray icon.</summary>
internal static class Theme
{
    public static readonly Color Signal = Color.FromArgb(0x2E, 0x8B, 0xFF);      // electric blue marquee
    public static readonly Color SignalInk = Color.FromArgb(0xFF, 0xFF, 0xFF);   // text on blue
    public static readonly Color Surface = Color.FromArgb(0x00, 0x00, 0x00);     // black toolbar / toast
    public static readonly Color SurfaceHover = Color.FromArgb(0x1A, 0x1A, 0x1C);
    public static readonly Color SurfaceActive = Color.FromArgb(0x22, 0x22, 0x25);
    public static readonly Color Edge = Color.FromArgb(0x2A, 0x2A, 0x2D);        // neutral outline
    public static readonly Color Text = Color.FromArgb(0xF5, 0xF5, 0xF5);
    public static readonly Color TextDim = Color.FromArgb(0x8E, 0x8E, 0x93);
    public const int DimAlpha = 120;

    // Bahnschrift: Windows' built-in DIN face. Squared, technical, reads like a measuring instrument.
    public static string FontFamily { get; } = PickFont("Bahnschrift", "Segoe UI");
    public static string FontFamilyStrong { get; } = PickFont("Bahnschrift SemiBold", "Segoe UI Semibold");

    private static string PickFont(params string[] names)
    {
        using var fonts = new System.Drawing.Text.InstalledFontCollection();
        foreach (var name in names)
            if (fonts.Families.Any(f => f.Name == name)) return name;
        return SystemFonts.MessageBoxFont?.FontFamily.Name ?? "Segoe UI";
    }

    /// <summary>Native GDI ClearType text: crisper than GDI+ anti-aliasing.</summary>
    public static void DrawText(Graphics g, string s, Font f, Rectangle r, Color c, TextFormatFlags extra = 0) =>
        TextRenderer.DrawText(g, s, f, r, c, TextFormatFlags.NoPadding | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | extra);

    public static System.Drawing.Drawing2D.GraphicsPath Rounded(RectangleF r, float radius)
    {
        var p = new System.Drawing.Drawing2D.GraphicsPath();
        float d = radius * 2;
        p.AddArc(r.X, r.Y, d, d, 180, 90);
        p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
        p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
        p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
        p.CloseFigure();
        return p;
    }

    /// <summary>Tray icon: four amber corner marks framing an empty selection.</summary>
    public static Icon MakeIcon(int size)
    {
        using var bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
            float s = size, w = Math.Max(2f, s / 9f), inset = w / 2 + s * 0.06f, arm = s * 0.32f;
            using var pen = new Pen(Signal, w) { StartCap = System.Drawing.Drawing2D.LineCap.Square, EndCap = System.Drawing.Drawing2D.LineCap.Square };
            float a = inset, b = s - inset;
            g.DrawLines(pen, new[] { new PointF(a, a + arm), new PointF(a, a), new PointF(a + arm, a) });
            g.DrawLines(pen, new[] { new PointF(b - arm, a), new PointF(b, a), new PointF(b, a + arm) });
            g.DrawLines(pen, new[] { new PointF(b, b - arm), new PointF(b, b), new PointF(b - arm, b) });
            g.DrawLines(pen, new[] { new PointF(a + arm, b), new PointF(a, b), new PointF(a, b - arm) });
            using var dot = new SolidBrush(Color.White);
            float r = s * 0.11f;
            g.FillEllipse(dot, s / 2 - r, s / 2 - r, r * 2, r * 2);
        }
        return Icon.FromHandle(bmp.GetHicon());
    }
}

/// <summary>Start menu entry for the downloaded exe (the Store version gets one from Windows).</summary>
internal static class StartMenu
{
    public static string LinkPath =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "Snip Pro.lnk");

    public static void Ensure()
    {
        var exe = Environment.ProcessPath;
        if (exe == null || Autostart.IsPackaged) return;
        if (exe.Contains(@"\bin\", StringComparison.OrdinalIgnoreCase)) return; // a dev build, not an install
        var shellType = Type.GetTypeFromProgID("WScript.Shell");
        if (shellType == null) return;
        dynamic shell = Activator.CreateInstance(shellType)!;
        try
        {
            dynamic link = shell.CreateShortcut(LinkPath);
            if (File.Exists(LinkPath) && string.Equals((string)link.TargetPath, exe, StringComparison.OrdinalIgnoreCase)) return;
            link.TargetPath = exe;
            link.WorkingDirectory = Path.GetDirectoryName(exe);
            link.Description = "Snip Pro: snip any part of the screen";
            link.IconLocation = exe + ",0";
            link.Save();
            Log.Write("start menu shortcut: " + LinkPath);
        }
        finally { System.Runtime.InteropServices.Marshal.FinalReleaseComObject(shell); }
    }
}
