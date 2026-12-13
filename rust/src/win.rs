//! Minimal Win32 window framework.
//!
//! Each window is a `Box<dyn Handler>` stored in GWLP_USERDATA. `handle` gets every message; return
//! `Some(result)` to handle it, `None` for default processing. Messages can re-enter (e.g. calling
//! SetWindowPos or DestroyWindow from inside `handle` sends WM_SIZE / WM_DESTROY synchronously), so
//! prefer `post_close(hwnd)` over DestroyWindow inside a handler, and don't hold state borrowed across
//! such calls.
//!
//! Headless testing: create the window without WS_VISIBLE and drive it with `send(hwnd, msg, ...)`;
//! use `with::<T>(hwnd, |state| ...)` to inspect state, and `gfx::render_offscreen` to screenshot.

use crate::gfx::{wide, Canvas, Surface};
use std::any::Any;
use std::cell::RefCell;
use std::collections::HashSet;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

pub trait Handler: Any {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT>;
}

/// Our own messages (WM_APP range). Modules can use WM_APP + 100 and up for private ones.
pub const WM_APP_CMD: u32 = WM_APP + 1; // app command queue (see app.rs)
pub const WM_APP_RECORDED: u32 = WM_APP + 2; // hook recorder -> window: a recorded hotkey (wparam = packed Hotkey)

thread_local! {
    static CLASSES: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

pub fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default() }
}

/// The app icon (resource 1) at the given size, or the default icon.
pub fn app_icon(size: i32) -> HICON {
    unsafe {
        LoadImageW(Some(hinstance()), PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

fn register(class: &str) {
    let fresh = CLASSES.with(|c| c.borrow_mut().insert(class.to_string()));
    if !fresh {
        return;
    }
    let name = wide(class);
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance(),
            hIcon: app_icon(32),
            hIconSm: app_icon(16),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH::default(), // we paint everything (no flicker)
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

pub struct Create<'a> {
    pub class: &'a str,
    pub title: &'a str,
    pub style: WINDOW_STYLE,
    pub ex_style: WINDOW_EX_STYLE,
    /// Outer window rect in screen pixels; None = CW_USEDEFAULT.
    pub rect: Option<(i32, i32, i32, i32)>,
    pub owner: Option<HWND>,
}

/// Create a window owned by `handler`. The handler is dropped after WM_NCDESTROY.
pub fn create(c: Create, handler: Box<dyn Handler>) -> HWND {
    register(c.class);
    let class = wide(c.class);
    let title = wide(c.title);
    let raw: *mut Box<dyn Handler> = Box::into_raw(Box::new(handler));
    let (x, y, w, h) = c.rect.unwrap_or((CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT));
    unsafe {
        let hwnd = CreateWindowExW(
            c.ex_style,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            c.style,
            x, y, w, h,
            c.owner,
            None,
            Some(hinstance()),
            Some(raw as *const core::ffi::c_void),
        );
        match hwnd {
            Ok(h) => h,
            Err(e) => {
                crate::logf!("CreateWindow {} failed: {e}", c.class);
                drop(Box::from_raw(raw));
                HWND::default()
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lp.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
    }
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Box<dyn Handler>;
    let mut result = None;
    if !raw.is_null() {
        // A panic must never unwind into Windows: log it and fall back to default handling.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (*raw).handle(hwnd, msg, wp, lp)));
        match r {
            Ok(v) => result = v,
            Err(e) => crate::logf!("panic in window message {msg:#x}: {}", panic_text(&e)),
        }
    }
    if msg == WM_NCDESTROY && !raw.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(raw));
    }
    result.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}

pub fn panic_text(e: &Box<dyn Any + Send>) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".into()
    }
}

/// Run `f` on the window's handler state if it is a `T`.
pub fn with<T: 'static, R>(hwnd: HWND, f: impl FnOnce(&mut T) -> R) -> Option<R> {
    unsafe {
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Box<dyn Handler>;
        if raw.is_null() {
            return None;
        }
        let any: &mut dyn Any = &mut **raw;
        any.downcast_mut::<T>().map(f)
    }
}

pub fn is_window(hwnd: HWND) -> bool {
    !hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)).as_bool() }
}

pub fn is_visible(hwnd: HWND) -> bool {
    is_window(hwnd) && unsafe { IsWindowVisible(hwnd).as_bool() }
}

pub fn send(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}

pub fn post(hwnd: HWND, msg: u32, wp: usize, lp: isize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(lp));
    }
}

/// Close a window safely from inside its own handler.
pub fn post_close(hwnd: HWND) {
    post(hwnd, WM_CLOSE, 0, 0);
}

pub fn destroy(hwnd: HWND) {
    if is_window(hwnd) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn show(hwnd: HWND, cmd: SHOW_WINDOW_CMD) {
    unsafe {
        let _ = ShowWindow(hwnd, cmd);
    }
}

pub fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    (r.right - r.left, r.bottom - r.top)
}

pub fn window_rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    r
}

/// DPI scale (1.0 at 96 dpi).
pub fn scale(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

/// Signed client coordinates from a mouse message's lparam.
pub fn mouse_pos(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

pub fn make_lparam(x: i32, y: i32) -> isize {
    ((y as u16 as u32) << 16 | (x as u16 as u32)) as i32 as isize
}

/// Dark title bar with a black caption and a neutral border (Windows 11; ignored elsewhere).
/// `instant_hide`: no hide/show animation, so the window is gone in one frame (before a snip).
pub fn dark_frame(hwnd: HWND, instant_hide: bool) {
    unsafe {
        let set = |attr: DWMWINDOWATTRIBUTE, v: u32| {
            let _ = DwmSetWindowAttribute(hwnd, attr, &v as *const u32 as *const _, 4);
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        set(DWMWA_CAPTION_COLOR, 0x000000);
        let e = crate::theme::EDGE;
        set(DWMWA_BORDER_COLOR, e.r as u32 | (e.g as u32) << 8 | (e.b as u32) << 16);
        if instant_hide {
            set(DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        }
    }
}

/// Paint helper for WM_PAINT: double-buffered, calls `f` with a canvas the size of the client area.
/// Returns Some(LRESULT(0)) so a handler can `return win::paint(hwnd, |c| self.render(c));`.
pub fn paint(hwnd: HWND, f: impl FnOnce(&mut Canvas)) -> Option<LRESULT> {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let (w, h) = client_size(hwnd);
        let surface = Surface::new(w, h);
        {
            let mut c = surface.canvas();
            f(&mut c);
        }
        let _ = BitBlt(hdc, 0, 0, w, h, Some(surface.dc), 0, 0, SRCCOPY);
        let _ = EndPaint(hwnd, &ps);
    }
    Some(LRESULT(0))
}

/// Pump until WM_QUIT.
pub fn run_message_loop() {
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Process pending messages without blocking (tests).
pub fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    unsafe {
        SetTimer(Some(hwnd), id, ms, None);
    }
}

pub fn kill_timer(hwnd: HWND, id: usize) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
}

pub fn set_cursor_hand(hand: bool) {
    unsafe {
        SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
    }
}

/// Bring a window to the front (works when we were just allowed to by AllowSetForegroundWindow).
pub fn bring_to_front(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Is a key down right now (for Ctrl/Shift state in key handlers).
pub fn key_down(vk: u16) -> bool {
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(vk as i32) < 0 }
}

/// Run `f` on a fresh thread with its own message queue and wait (tests: windows need a thread
/// that pumps). Panics propagate.
#[cfg(test)]
pub fn test_thread<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        f()
    })
    .join()
    .unwrap()
}
