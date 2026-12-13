//! The app: one hidden message window on the UI thread that owns the snip flow. Every other part
//! (hook thread, windows, tray) talks to it by posting a `Command`, never by calling into it, so
//! nothing re-enters anything.

use crate::gfx::Rect;
use crate::image::Image;
use crate::settings::SnipMode;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::Win32::Foundation::HWND;

#[derive(Debug)]
pub enum Command {
    /// Start a snip now (hotkey, tray). None = the saved mode.
    Snip(Option<SnipMode>),
    /// Start a snip from the app window: hide the window first, bring it back after.
    SnipFromWindow(Option<SnipMode>),
    /// The overlay finished: `image` is the snip, `screen` where it was on screen (for the toast).
    SnipDone { image: Image, screen: Rect },
    /// The overlay closed (after SnipDone, or cancelled).
    OverlayClosed,
    /// Escape pressed while snipping (from the hook).
    CancelSnip,
    /// Open/raise the app window.
    ShowMain,
    MarkUpLast,
    OpenEditor { image: Image, path: Option<PathBuf> },
    OpenShortcuts,
    /// Settings were changed and saved: re-apply hotkeys, Print Screen, tray icon.
    SettingsChanged,
    ToggleStartup,
    ToggleAdmin,
    /// Quit until the next sign-in.
    Quit,
    /// Show a message: balloon if the tray icon is on, otherwise a line in the app window.
    Notify { title: String, text: String },
}

static QUEUE: Mutex<VecDeque<Command>> = Mutex::new(VecDeque::new());
static APP_HWND: Mutex<isize> = Mutex::new(0);

/// Queue a command for the app (any thread).
pub fn post(cmd: Command) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(cmd);
    let h = *APP_HWND.lock().unwrap_or_else(|e| e.into_inner());
    if h != 0 {
        crate::win::post(HWND(h as *mut _), crate::win::WM_APP_CMD, 0, 0);
    }
}

pub fn app_hwnd() -> HWND {
    HWND(*APP_HWND.lock().unwrap_or_else(|e| e.into_inner()) as *mut _)
}

pub(crate) fn set_app_hwnd(h: HWND) {
    *APP_HWND.lock().unwrap_or_else(|e| e.into_inner()) = h.0 as isize;
}

pub(crate) fn drain() -> Vec<Command> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
}

/// Whether the startup task is registered (cached; refreshed by the app). Read by the window.
pub static STARTUP_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn startup_on() -> bool {
    STARTUP_ON.load(std::sync::atomic::Ordering::Relaxed)
}

// The App window itself (message handling, the snip flow) is written in main.rs during integration.
