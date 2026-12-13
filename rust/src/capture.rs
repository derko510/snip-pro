//! Port of ScreenGrab (../Support.cs) and WgcCapture (../Capture.cs).
//! GDI (`BitBlt` with `SRCCOPY | CAPTUREBLT`) of the whole virtual screen by default — it is fast
//! and allocates no GPU memory. Windows.Graphics.Capture (D3D11) is ONLY used when at least one
//! monitor is HDR (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`): device created lazily on first
//! HDR snip, released after 60 s idle, captured on a worker thread with a 450 ms timeout and GDI
//! fallback, and `SetIsBorderRequired(false)` attempted.

use crate::gfx::{Rect, Surface};
use crate::image::Image;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{Interface, BOOL};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{
    BitBlt, EnumDisplayMonitors, GetDC, GetMonitorInfoW, ReleaseDC, CAPTUREBLT, HDC, HMONITOR,
    MONITORINFOEXW, SRCCOPY,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    WS_EX_TOOLWINDOW,
};

/// The whole virtual screen (all monitors) in physical pixels, and its bounds in screen coordinates.
pub fn capture_virtual_screen() -> (Image, Rect) {
    let bounds = virtual_screen_bounds();
    if let Some(hdr_monitors) = query_hdr_monitors() {
        if !hdr_monitors.is_empty() {
            if let Some(img) = wgc_try_capture(bounds, &hdr_monitors) {
                return (img, bounds);
            }
        }
    }
    (capture_gdi(bounds), bounds)
}

/// Top-level visible windows, front to back, with their visible frame bounds (DWM extended frame,
/// excluding cloaked/minimised/tool windows and our own). Used for Window mode.
pub fn visible_windows() -> Vec<(HWND, Rect)> {
    struct Ctx {
        me: u32,
        out: Vec<(HWND, Rect)>,
        cls_buf: [u16; 64],
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return TRUE;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.me {
            return TRUE;
        }
        let mut cloaked = 0i32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut i32 as *mut _,
            std::mem::size_of::<i32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return TRUE;
        }

        let cls_len = GetClassNameW(hwnd, &mut ctx.cls_buf) as usize;
        let cls = String::from_utf16_lossy(&ctx.cls_buf[..cls_len]);
        if cls == "Progman" || cls == "WorkerW" {
            return TRUE;
        }

        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let tool = (ex & WS_EX_TOOLWINDOW.0 as i32) != 0;
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len == 0
            && !cls.starts_with("#32768")
            && (tool || (cls != "Shell_TrayWnd" && cls != "Shell_SecondaryTrayWnd"))
        {
            return TRUE;
        }

        let mut rc = RECT::default();
        let got_rect = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(hwnd, &mut rc).is_ok();
        let r = if got_rect {
            Rect::from_win(&rc)
        } else {
            Rect::default()
        };

        if r.w > 4 && r.h > 4 {
            ctx.out.push((hwnd, r));
        }
        TRUE
    }

    let mut ctx = Ctx {
        me: unsafe { GetCurrentProcessId() },
        out: Vec::new(),
        cls_buf: [0u16; 64],
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

/// Monitor full rects (screen coordinates), for the overlay toolbar and full-screen mode.
pub fn monitors() -> Vec<Rect> {
    unsafe extern "system" fn proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lp: LPARAM,
    ) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<Rect>);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut mi.monitorInfo).as_bool() {
            let r = Rect::from_win(&mi.monitorInfo.rcMonitor);
            if !r.is_empty() {
                out.push(r);
            }
        }
        TRUE
    }

    let mut out = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(proc), LPARAM(&mut out as *mut Vec<Rect> as isize));
    }
    out
}

fn virtual_screen_bounds() -> Rect {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        Rect::new(x, y, w, h)
    }
}

fn capture_gdi(bounds: Rect) -> Image {
    let surf = Surface::new(bounds.w, bounds.h);
    unsafe {
        let screen_dc = GetDC(None);
        let _ = BitBlt(
            surf.dc,
            0,
            0,
            bounds.w,
            bounds.h,
            Some(screen_dc),
            bounds.x,
            bounds.y,
            SRCCOPY | CAPTUREBLT,
        );
        let _ = ReleaseDC(None, screen_dc);
    }
    surf.to_image()
}

// ------------------------------------------------------------------ HDR / WGC capture

const FRAME_TIMEOUT_MS: u64 = 300;
const CALL_TIMEOUT_MS: u64 = 450;
const DEVICE_IDLE_SECS: u64 = 60;

static BUSY: AtomicBool = AtomicBool::new(false);
static UNSUPPORTED: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicI32 = AtomicI32::new(0);
static SKIP_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

static START: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

struct WgcCache {
    device: Option<ID3D11Device>,
    ctx: Option<ID3D11DeviceContext>,
    rt_device: Option<IDirect3DDevice>,
    item_interop: Option<IGraphicsCaptureItemInterop>,
    staging: HashMap<(usize, u32, u32, u32), ID3D11Texture2D>,
    hdr_luts: HashMap<u32, Vec<u8>>,
    last_used: Option<Instant>,
    reaper_running: bool,
}

unsafe impl Send for WgcCache {}

impl WgcCache {
    fn new() -> Self {
        Self {
            device: None,
            ctx: None,
            rt_device: None,
            item_interop: None,
            staging: HashMap::new(),
            hdr_luts: HashMap::new(),
            last_used: None,
            reaper_running: false,
        }
    }

    fn reset(&mut self) {
        self.staging.clear();
        self.rt_device = None;
        if let Some(ctx) = &self.ctx {
            unsafe {
                ctx.ClearState();
            }
        }
        self.ctx = None;
        self.device = None;
        self.item_interop = None;
        self.last_used = None;
    }
}

static WGC_CACHE: OnceLock<Mutex<WgcCache>> = OnceLock::new();

fn wgc_cache() -> &'static Mutex<WgcCache> {
    WGC_CACHE.get_or_init(|| Mutex::new(WgcCache::new()))
}

fn query_hdr_monitors() -> Option<HashSet<isize>> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut hdr = HashSet::new();
        let mut a = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            let mut o = 0u32;
            while let Ok(output) = adapter.EnumOutputs(o) {
                if let Ok(o6) = output.cast::<IDXGIOutput6>() {
                    if let Ok(desc) = o6.GetDesc1() {
                        if desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
                            hdr.insert(desc.Monitor.0 as isize);
                        }
                    }
                }
                o += 1;
            }
            a += 1;
        }
        Some(hdr)
    }
}

struct JobState {
    done: bool,
    abandoned: bool,
    result: Option<Image>,
}

fn wgc_try_capture(bounds: Rect, hdr_monitors: &HashSet<isize>) -> Option<Image> {
    if UNSUPPORTED.load(Ordering::Relaxed) || bounds.w <= 0 || bounds.h <= 0 {
        return None;
    }
    if now_ms() < SKIP_UNTIL_MS.load(Ordering::Relaxed) {
        return None;
    }
    if BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        crate::logf!("WGC: previous capture still running, using GDI");
        return None;
    }

    let job = Arc::new((
        Mutex::new(JobState {
            done: false,
            abandoned: false,
            result: None,
        }),
        Condvar::new(),
    ));
    let job_worker = Arc::clone(&job);
    let hdr_set = hdr_monitors.clone();

    if let Err(e) = std::thread::Builder::new()
        .name("Snip Pro WGC capture".into())
        .spawn(move || {
            struct BusyGuard;
            impl Drop for BusyGuard {
                fn drop(&mut self) {
                    BUSY.store(false, Ordering::Release);
                }
            }
            let _guard = BusyGuard;
            crate::image::com_init();

            let res = run_wgc(bounds, &hdr_set);
            let (lock, cvar) = &*job_worker;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.done = true;
            if !st.abandoned {
                st.result = res;
            }
            cvar.notify_all();
        })
    {
        BUSY.store(false, Ordering::Release);
        crate::logf!("WGC thread spawn failed: {e}");
        return None;
    }

    let (lock, cvar) = &*job;
    let deadline = Instant::now() + Duration::from_millis(CALL_TIMEOUT_MS);
    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !st.done {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let (guard, timeout) = cvar
            .wait_timeout(st, rem)
            .unwrap_or_else(|e| e.into_inner());
        st = guard;
        if timeout.timed_out() {
            break;
        }
    }

    if !st.done {
        st.abandoned = true;
        note_failure(&format!("WGC: capture took longer than {CALL_TIMEOUT_MS} ms, using GDI"));
        return None;
    }
    st.result.take()
}

fn disable_wgc(why: &str) {
    if !UNSUPPORTED.swap(true, Ordering::Relaxed) {
        crate::logf!("{why}");
    }
}

fn note_failure(msg: &str) {
    let n = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
    if n >= 3 {
        let secs = (30u64 << (n - 3).min(5) as u32).min(600);
        let until = now_ms().saturating_add(secs * 1000);
        SKIP_UNTIL_MS.store(until, Ordering::Relaxed);
        crate::logf!("{msg} (failure #{n}, skipping WGC for {secs} s)");
    } else {
        crate::logf!("{msg}");
    }
}

struct MonitorInfo {
    hmon: HMONITOR,
    rect: Rect,
    device: String,
    hdr: bool,
    sdr_white_level: u32,
}

struct FrameSlot {
    closed: bool,
    frame: Option<Direct3D11CaptureFrame>,
}

struct CaptureSession {
    mon: MonitorInfo,
    pool: Option<Direct3D11CaptureFramePool>,
    session: Option<GraphicsCaptureSession>,
    slot: Arc<(Mutex<FrameSlot>, Condvar)>,
    format: DXGI_FORMAT,
    w: i32,
    h: i32,
    stage: Option<ID3D11Texture2D>,
}

impl CaptureSession {
    fn stop(&mut self) {
        {
            let (lock, _) = &*self.slot;
            let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
            s.closed = true;
            if let Some(f) = s.frame.take() {
                let _ = f.Close();
            }
        }
        if let Some(sess) = self.session.take() {
            let _ = sess.Close();
        }
        if let Some(pool) = self.pool.take() {
            let _ = pool.Close();
        }
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_wgc(bounds: Rect, hdr_monitors: &HashSet<isize>) -> Option<Image> {
    let mut cache = wgc_cache().lock().unwrap_or_else(|e| e.into_inner());
    match run_wgc_locked(&mut cache, bounds, hdr_monitors) {
        Ok(img) => {
            cache.last_used = Some(Instant::now());
            FAILURES.store(0, Ordering::Relaxed);
            Some(img)
        }
        Err((is_timeout, msg)) => {
            note_failure(&format!("WGC capture failed: {msg}"));
            if !is_timeout {
                cache.reset();
            }
            None
        }
    }
}

fn run_wgc_locked(
    cache: &mut WgcCache,
    bounds: Rect,
    hdr_monitors: &HashSet<isize>,
) -> Result<Image, (bool, String)> {
    ensure_device(cache).map_err(|e| (false, e))?;

    let mut mons = enum_monitors(bounds);
    if mons.is_empty() {
        return Err((false, "no monitors".into()));
    }
    for m in &mut mons {
        m.hdr = hdr_monitors.contains(&(m.hmon.0 as isize));
    }
    if mons.iter().any(|m| m.hdr) {
        read_sdr_white_levels(&mut mons);
    }

    let rt_device = cache.rt_device.as_ref().unwrap().clone();
    let item_interop = cache.item_interop.as_ref().unwrap().clone();
    let ctx = cache.ctx.as_ref().unwrap().clone();
    let device = cache.device.as_ref().unwrap().clone();

    let t_start = Instant::now();
    let mut caps = Vec::with_capacity(mons.len());
    for m in mons {
        let cap = start_monitor_capture(m, &rt_device, &item_interop).map_err(|e| (false, e))?;
        caps.push(cap);
    }

    let frame_deadline = t_start + Duration::from_millis(FRAME_TIMEOUT_MS);
    for cap in &caps {
        let (lock, cvar) = &*cap.slot;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        while s.frame.is_none() {
            let Some(rem) = frame_deadline.checked_duration_since(Instant::now()) else {
                return Err((
                    true,
                    format!("no frame from {} within {FRAME_TIMEOUT_MS} ms", cap.mon.device),
                ));
            };
            let (guard, timeout) = cvar
                .wait_timeout(s, rem)
                .unwrap_or_else(|e| e.into_inner());
            s = guard;
            if timeout.timed_out() && s.frame.is_none() {
                return Err((
                    true,
                    format!("no frame from {} within {FRAME_TIMEOUT_MS} ms", cap.mon.device),
                ));
            }
        }
    }

    for (slot_idx, cap) in caps.iter_mut().enumerate() {
        copy_to_staging(cap, slot_idx, &device, &ctx, &mut cache.staging)
            .map_err(|e| (false, e))?;
    }

    for cap in &mut caps {
        cap.stop();
    }

    let mut out = if covers(&caps, bounds) {
        Image::new(bounds.w as u32, bounds.h as u32)
    } else {
        Image::filled(bounds.w as u32, bounds.h as u32, [0, 0, 0, 255])
    };

    for cap in &caps {
        map_into(cap, bounds, &ctx, &mut cache.hdr_luts, &mut out).map_err(|e| (false, e))?;
    }

    Ok(out)
}

fn ensure_device(cache: &mut WgcCache) -> Result<(), String> {
    if let Some(dev) = &cache.device {
        let reason = unsafe { dev.GetDeviceRemovedReason() };
        if reason.is_ok() {
            return Ok(());
        }
        crate::logf!("WGC: D3D device removed ({reason:?}), recreating");
        cache.reset();
    }

    match GraphicsCaptureSession::IsSupported() {
        Ok(true) => {}
        _ => {
            disable_wgc("WGC: GraphicsCaptureSession not supported, using GDI");
            return Err("WGC not supported".into());
        }
    }

    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut dev = None;
    let mut ctx = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )
        .map_err(|e| format!("D3D11CreateDevice: {e}"))?;
    }
    let dev = dev.ok_or_else(|| "D3D11CreateDevice returned null device".to_string())?;
    let ctx = ctx.ok_or_else(|| "D3D11CreateDevice returned null context".to_string())?;

    if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }

    let dxgi: IDXGIDevice = dev.cast().map_err(|e| format!("IDXGIDevice cast: {e}"))?;
    let insp = unsafe {
        CreateDirect3D11DeviceFromDXGIDevice(&dxgi)
            .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))?
    };
    let rt_device: IDirect3DDevice = insp.cast().map_err(|e| format!("IDirect3DDevice cast: {e}"))?;
    let item_interop: IGraphicsCaptureItemInterop =
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| format!("IGraphicsCaptureItemInterop factory: {e}"))?;

    cache.device = Some(dev);
    cache.ctx = Some(ctx);
    cache.rt_device = Some(rt_device);
    cache.item_interop = Some(item_interop);
    cache.last_used = Some(Instant::now());
    spawn_reaper_if_needed(cache);
    Ok(())
}

fn spawn_reaper_if_needed(cache: &mut WgcCache) {
    if cache.reaper_running {
        return;
    }
    cache.reaper_running = true;
    let _ = std::thread::Builder::new()
        .name("Snip Pro WGC reaper".into())
        .spawn(|| loop {
            std::thread::sleep(Duration::from_secs(10));
            if BUSY.load(Ordering::Acquire) {
                continue;
            }
            let mut guard = match wgc_cache().try_lock() {
                Ok(g) => g,
                Err(_) => continue,
            };
            if guard.device.is_none() {
                guard.reaper_running = false;
                break;
            }
            if let Some(last) = guard.last_used {
                if last.elapsed() >= Duration::from_secs(DEVICE_IDLE_SECS) {
                    guard.reset();
                    guard.reaper_running = false;
                    crate::logf!("WGC: released D3D11 device after 60 s idle");
                    break;
                }
            }
        });
}

fn start_monitor_capture(
    mon: MonitorInfo,
    rt_device: &IDirect3DDevice,
    item_interop: &IGraphicsCaptureItemInterop,
) -> Result<CaptureSession, String> {
    let item: GraphicsCaptureItem = unsafe {
        item_interop
            .CreateForMonitor(mon.hmon)
            .map_err(|e| format!("CreateForMonitor: {e}"))?
    };
    let size = item.Size().map_err(|e| format!("item.Size: {e}"))?;
    let px_fmt = if mon.hdr {
        DirectXPixelFormat::R16G16B16A16Float
    } else {
        DirectXPixelFormat::B8G8R8A8UIntNormalized
    };
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(rt_device, px_fmt, 1, size)
        .map_err(|e| format!("CreateFreeThreaded: {e}"))?;

    let slot = Arc::new((
        Mutex::new(FrameSlot {
            closed: false,
            frame: None,
        }),
        Condvar::new(),
    ));
    let slot_cb = Arc::clone(&slot);
    pool.FrameArrived(&TypedEventHandler::new(
        move |sender: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
            if let Some(pool) = sender.as_ref() {
                if let Ok(frame) = pool.TryGetNextFrame() {
                    let (lock, cvar) = &*slot_cb;
                    let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if !s.closed && s.frame.is_none() {
                        s.frame = Some(frame);
                        cvar.notify_all();
                    } else {
                        let _ = frame.Close();
                    }
                }
            }
            Ok(())
        },
    ))
    .map_err(|e| format!("FrameArrived: {e}"))?;

    let session = pool
        .CreateCaptureSession(&item)
        .map_err(|e| format!("CreateCaptureSession: {e}"))?;

    let _ = session.SetIsCursorCaptureEnabled(false);
    if let Err(e) = session.SetIsBorderRequired(false) {
        crate::logf!("WGC SetIsBorderRequired(false): {e}");
    }

    session
        .StartCapture()
        .map_err(|e| format!("StartCapture: {e}"))?;

    Ok(CaptureSession {
        format: if mon.hdr {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        },
        mon,
        pool: Some(pool),
        session: Some(session),
        slot,
        w: 0,
        h: 0,
        stage: None,
    })
}

fn copy_to_staging(
    cap: &mut CaptureSession,
    slot_idx: usize,
    device: &ID3D11Device,
    ctx: &ID3D11DeviceContext,
    staging: &mut HashMap<(usize, u32, u32, u32), ID3D11Texture2D>,
) -> Result<(), String> {
    let frame = {
        let (lock, _) = &*cap.slot;
        let s = lock.lock().unwrap_or_else(|e| e.into_inner());
        s.frame
            .as_ref()
            .cloned()
            .ok_or_else(|| "frame missing".to_string())?
    };

    let surface = frame.Surface().map_err(|e| format!("frame.Surface: {e}"))?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .map_err(|e| format!("IDirect3DDxgiInterfaceAccess: {e}"))?;
    let tex: ID3D11Texture2D = unsafe {
        access
            .GetInterface()
            .map_err(|e| format!("GetInterface<ID3D11Texture2D>: {e}"))?
    };

    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { tex.GetDesc(&mut desc) };

    cap.w = (desc.Width as i32).min(cap.mon.rect.w);
    cap.h = (desc.Height as i32).min(cap.mon.rect.h);
    cap.format = desc.Format;

    let key = (slot_idx, desc.Width, desc.Height, desc.Format.0 as u32);
    if !staging.contains_key(&key) {
        staging.retain(|k, _| k.0 != slot_idx);
        let stage_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut stage = None;
        unsafe {
            device
                .CreateTexture2D(&stage_desc, None, Some(&mut stage))
                .map_err(|e| format!("CreateTexture2D staging: {e}"))?;
        }
        staging.insert(key, stage.unwrap());
    }

    let stage = staging.get(&key).unwrap().clone();
    unsafe {
        ctx.CopyResource(&stage, &tex);
    }
    cap.stage = Some(stage);
    Ok(())
}

fn map_into(
    cap: &CaptureSession,
    bounds: Rect,
    ctx: &ID3D11DeviceContext,
    hdr_luts: &mut HashMap<u32, Vec<u8>>,
    out: &mut Image,
) -> Result<(), String> {
    let stage = cap.stage.as_ref().ok_or_else(|| "staging texture missing".to_string())?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        ctx.Map(stage, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Map staging: {e}"))?;
    }

    struct UnmapGuard<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);
    impl Drop for UnmapGuard<'_> {
        fn drop(&mut self) {
            unsafe { self.0.Unmap(self.1, 0) };
        }
    }
    let _unmap = UnmapGuard(ctx, stage);

    let r = Rect::new(cap.mon.rect.x, cap.mon.rect.y, cap.w, cap.h).intersect(&bounds);
    if r.is_empty() {
        return Ok(());
    }
    let sx = (r.x - cap.mon.rect.x) as usize;
    let sy = (r.y - cap.mon.rect.y) as usize;
    let dx = (r.x - bounds.x) as usize;
    let dy = (r.y - bounds.y) as usize;
    let w = r.w as usize;
    let h = r.h as usize;
    let src_pitch = mapped.RowPitch as usize;
    let src0 = mapped.pData as *const u8;
    let dst_stride = (out.w as usize) * 4;

    if cap.format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        let lut = get_hdr_lut(hdr_luts, cap.mon.sdr_white_level);
        for y in 0..h {
            let s_row = unsafe { src0.add((sy + y) * src_pitch) as *const u16 };
            let s_px = unsafe { s_row.add(sx * 4) };
            let d_off = (dy + y) * dst_stride + dx * 4;
            let d_row = &mut out.px[d_off..d_off + w * 4];
            for x in 0..w {
                let r16 = unsafe { *s_px.add(x * 4) } as usize;
                let g16 = unsafe { *s_px.add(x * 4 + 1) } as usize;
                let b16 = unsafe { *s_px.add(x * 4 + 2) } as usize;
                d_row[x * 4] = lut[b16];
                d_row[x * 4 + 1] = lut[g16];
                d_row[x * 4 + 2] = lut[r16];
                d_row[x * 4 + 3] = 255;
            }
        }
    } else if cap.format == DXGI_FORMAT_B8G8R8A8_UNORM {
        for y in 0..h {
            let s_off = (sy + y) * src_pitch + sx * 4;
            let s_row = unsafe { std::slice::from_raw_parts(src0.add(s_off), w * 4) };
            let d_off = (dy + y) * dst_stride + dx * 4;
            let d_row = &mut out.px[d_off..d_off + w * 4];
            d_row.copy_from_slice(s_row);
            for px in d_row.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
    } else {
        return Err(format!("unexpected frame format {:?}", cap.format));
    }
    Ok(())
}

fn covers(caps: &[CaptureSession], bounds: Rect) -> bool {
    let mut area: i64 = 0;
    let mut distinct = HashSet::new();
    for c in caps {
        let r = c.mon.rect.intersect(&bounds);
        area += (r.w.max(0) as i64) * (r.h.max(0) as i64);
        distinct.insert(c.mon.rect);
    }
    area == (bounds.w as i64) * (bounds.h as i64) && distinct.len() == caps.len()
}

pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = (bits >> 10) & 0x1F;
    let mant = (bits & 0x03FF) as u32;
    let f_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127i32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | ((e as u32) << 23) | (m << 13)
        }
    } else if exp == 0x1F {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        sign | (((exp as u32) + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(f_bits)
}

pub(crate) fn build_hdr_lut(sdr_white_level: u32) -> Vec<u8> {
    let level = if (1000..=20000).contains(&sdr_white_level) {
        sdr_white_level
    } else {
        1000
    };
    let mut lut = vec![0u8; 65536];
    let scale = 1000.0_f32 / level as f32;
    for (i, slot) in lut.iter_mut().enumerate() {
        let raw = f16_to_f32(i as u16) * scale;
        let v = if raw.is_nan() || raw <= 0.0 {
            0.0
        } else {
            raw.min(1.0)
        };
        let s = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        *slot = (s * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

fn get_hdr_lut(luts: &mut HashMap<u32, Vec<u8>>, sdr_white_level: u32) -> &[u8] {
    let key = if (1000..=20000).contains(&sdr_white_level) {
        sdr_white_level
    } else {
        1000
    };
    if !luts.contains_key(&key) {
        if luts.len() > 8 {
            luts.clear();
        }
        luts.insert(key, build_hdr_lut(key));
    }
    luts.get(&key).unwrap()
}

fn enum_monitors(bounds: Rect) -> Vec<MonitorInfo> {
    struct Ctx {
        bounds: Rect,
        list: Vec<MonitorInfo>,
    }

    unsafe extern "system" fn proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lp: LPARAM,
    ) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut mi.monitorInfo).as_bool() {
            let r = Rect::from_win(&mi.monitorInfo.rcMonitor);
            if !r.is_empty() && r.intersects(&ctx.bounds) {
                let end = mi
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(mi.szDevice.len());
                let device = String::from_utf16_lossy(&mi.szDevice[..end]);
                ctx.list.push(MonitorInfo {
                    hmon,
                    rect: r,
                    device,
                    hdr: false,
                    sdr_white_level: 1000,
                });
            }
        }
        TRUE
    }

    let mut ctx = Ctx {
        bounds,
        list: Vec::new(),
    };
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(proc), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.list
}

fn read_sdr_white_levels(mons: &mut [MonitorInfo]) {
    for m in mons.iter_mut() {
        m.sdr_white_level = 1000;
    }
    unsafe {
        let mut np = 0u32;
        let mut nm = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm)
            != windows::Win32::Foundation::ERROR_SUCCESS
        {
            return;
        }
        if np == 0 {
            return;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm.max(1) as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        ) != windows::Win32::Foundation::ERROR_SUCCESS
        {
            return;
        }

        for path in paths.iter().take(np as usize) {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let end = src
                .viewGdiDeviceName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(src.viewGdiDeviceName.len());
            let gdi_name = String::from_utf16_lossy(&src.viewGdiDeviceName[..end]);

            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                SDRWhiteLevel: 1000,
            };
            if DisplayConfigGetDeviceInfo(&mut white.header) != 0 {
                continue;
            }

            for m in mons.iter_mut() {
                if m.device.eq_ignore_ascii_case(&gdi_name) {
                    m.sdr_white_level = white.SDRWhiteLevel;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_capture_covers_every_monitor_and_is_not_blank() {
        let (img, bounds) = capture_virtual_screen();
        let expected = virtual_screen_bounds();
        assert_eq!(bounds, expected);
        assert_eq!(img.w as i32, bounds.w);
        assert_eq!(img.h as i32, bounds.h);
        assert!(!img.has_transparency());

        let mons = monitors();
        assert!(!mons.is_empty());
        for m in mons {
            assert!(bounds.intersects(&m));
        }

        let mut colours = HashSet::new();
        for i in 0..400u32 {
            let x = (i * 37) % img.w;
            let y = (i * 53) % img.h;
            colours.insert(img.get(x, y));
        }
        assert!(colours.len() > 5, "capture looks blank: {colours:?}");
    }

    #[test]
    fn ten_captures_in_a_row_all_succeed_quickly() {
        let start = Instant::now();
        for _ in 0..10 {
            let (img, _) = capture_virtual_screen();
            assert!(!img.is_empty());
        }
        let elapsed = start.elapsed();
        assert!(elapsed.as_millis() < 10 * 400, "10 captures took {} ms", elapsed.as_millis());
    }

    #[test]
    fn visible_windows_returns_valid_rects() {
        let wins = visible_windows();
        for (hwnd, r) in wins {
            assert!(!hwnd.is_invalid());
            assert!(r.w > 4 && r.h > 4);
        }
    }

    #[test]
    fn hdr_lut_maps_zero_and_sdr_white_cleanly() {
        let lut = build_hdr_lut(1000);
        assert_eq!(lut[0x0000], 0);
        assert_eq!(lut[0x8000], 0);
        assert_eq!(lut[0x3C00], 255); // FP16 1.0 -> 255 at 80 nits
        // At 160 nits (SDRWhiteLevel = 2000), FP16 1.0 is half white -> ~188 sRGB
        let lut2 = build_hdr_lut(2000);
        assert!((lut2[0x3C00] as i32 - 188).abs() <= 1, "got {}", lut2[0x3C00]);
        assert_eq!(lut2[0x4000], 255); // FP16 2.0 -> 255 at 160 nits
    }
}
