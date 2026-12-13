//! Optional notification-area icon and dark popup menu.

use crate::app::{self, Command};
use crate::gfx;
use crate::hotkey::HotkeyAction;
use crate::settings;
use crate::win;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 100;
const ICON_ID: u32 = 1;

const ID_OPEN: usize = 1;
const ID_SNIP: usize = 2;
const ID_MARKUP: usize = 3;
const ID_QUIT: usize = 4;

static VISIBLE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static TRAY_HWND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

struct TrayState {
    taskbar_created: u32,
    icon: HICON,
    visible: bool,
}

impl TrayState {
    fn base_nid(&self, hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn tooltip_text() -> String {
        match settings::get().hotkey(HotkeyAction::Snip) {
            Some(hk) => format!("Snip Pro ({hk})"),
            None => "Snip Pro".to_string(),
        }
    }

    fn add_icon(&mut self, hwnd: HWND) {
        let mut nid = self.base_nid(hwnd);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = self.icon;
        copy_wide_into(&Self::tooltip_text(), &mut nid.szTip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
        self.visible = true;
        VISIBLE.store(true, Ordering::Relaxed);
    }

    fn update_tooltip(&self, hwnd: HWND) {
        if !self.visible {
            return;
        }
        let mut nid = self.base_nid(hwnd);
        nid.uFlags = NIF_TIP;
        copy_wide_into(&Self::tooltip_text(), &mut nid.szTip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn remove_icon(&mut self, hwnd: HWND) {
        if !self.visible {
            return;
        }
        let nid = self.base_nid(hwnd);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.visible = false;
        VISIBLE.store(false, Ordering::Relaxed);
    }

    fn show_balloon(&self, hwnd: HWND, title: &str, text: &str) {
        if !self.visible {
            return;
        }
        let mut nid = self.base_nid(hwnd);
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_WARNING;
        copy_wide_into(title, &mut nid.szInfoTitle);
        copy_wide_into(text, &mut nid.szInfo);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn show_menu(&self, hwnd: HWND) {
        enable_dark_menu_for_window(hwnd);
        unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let st = settings::get();
            let snip_label = match st.hotkey(HotkeyAction::Snip) {
                Some(hk) => format!("New snip\t{hk}"),
                None => "New snip".to_string(),
            };
            let markup_label = match st.hotkey(HotkeyAction::MarkUpLast) {
                Some(hk) => format!("Mark up last snip\t{hk}"),
                None => "Mark up last snip".to_string(),
            };

            let w_open = gfx::wide("Open Snip Pro");
            let w_snip = gfx::wide(&snip_label);
            let w_markup = gfx::wide(&markup_label);
            let w_quit = gfx::wide("Quit Snip Pro");

            let _ = AppendMenuW(hmenu, MF_STRING, ID_OPEN, PCWSTR(w_open.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_STRING, ID_SNIP, PCWSTR(w_snip.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_STRING, ID_MARKUP, PCWSTR(w_markup.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(hmenu, MF_STRING, ID_QUIT, PCWSTR(w_quit.as_ptr()));
            let _ = SetMenuDefaultItem(hmenu, ID_OPEN as u32, 0);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(hmenu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None).0 as usize;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(hmenu);

            match cmd {
                ID_OPEN => app::post(Command::ShowMain),
                ID_SNIP => app::post(Command::Snip(None)),
                ID_MARKUP => app::post(Command::MarkUpLast),
                ID_QUIT => app::post(Command::Quit),
                _ => {}
            }
        }
    }
}

impl win::Handler for TrayState {
    fn handle(&mut self, hwnd: HWND, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if msg == WM_TRAY {
            let ev = (lp.0 & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP => app::post(Command::ShowMain),
                WM_RBUTTONUP => self.show_menu(hwnd),
                _ => {}
            }
            return Some(LRESULT(0));
        }
        if self.taskbar_created != 0 && msg == self.taskbar_created {
            if self.visible {
                self.add_icon(hwnd);
            }
            return Some(LRESULT(0));
        }
        if msg == WM_DESTROY {
            self.remove_icon(hwnd);
            if !self.icon.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(self.icon);
                }
                self.icon = HICON::default();
            }
            TRAY_HWND.with(|c| {
                if c.get() == hwnd {
                    c.set(HWND::default());
                }
            });
            return None;
        }
        None
    }
}

fn copy_wide_into(s: &str, dst: &mut [u16]) {
    if dst.is_empty() {
        return;
    }
    let mut i = 0;
    for unit in s.encode_utf16() {
        if i + 1 >= dst.len() {
            break;
        }
        dst[i] = unit;
        i += 1;
    }
    dst[i] = 0;
}

fn enable_dark_menu_for_window(hwnd: HWND) {
    static INIT: Once = Once::new();
    INIT.call_once(|| unsafe {
        let lib_w = gfx::wide("uxtheme.dll");
        if let Ok(hmod) = LoadLibraryW(PCWSTR(lib_w.as_ptr())) {
            if let Some(p) = GetProcAddress(hmod, PCSTR(135 as *const u8)) {
                let set_preferred_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(p);
                let _ = set_preferred_app_mode(1); // AllowDark
            }
        }
    });
    unsafe {
        let lib_w = gfx::wide("uxtheme.dll");
        if let Ok(hmod) = LoadLibraryW(PCWSTR(lib_w.as_ptr())) {
            if let Some(p) = GetProcAddress(hmod, PCSTR(133 as *const u8)) {
                let allow_dark_mode_for_window: unsafe extern "system" fn(HWND, bool) -> bool = std::mem::transmute(p);
                let _ = allow_dark_mode_for_window(hwnd, true);
            }
        }
    }
}

/// Create/remove the icon to match the setting.
pub fn set_visible(on: bool) {
    let existing = TRAY_HWND.with(|c| c.get());
    if on {
        if win::is_window(existing) {
            win::with::<TrayState, _>(existing, |st| {
                if st.visible {
                    st.update_tooltip(existing);
                } else {
                    st.add_icon(existing);
                }
            });
            return;
        }
        let tc_w = gfx::wide("TaskbarCreated");
        let taskbar_created = unsafe { RegisterWindowMessageW(PCWSTR(tc_w.as_ptr())) };
        let state = TrayState {
            taskbar_created,
            icon: win::app_icon(16),
            visible: false,
        };
        let hwnd = win::create(
            win::Create {
                class: "SnipPro.Tray",
                title: "",
                style: WINDOW_STYLE(0),
                ex_style: WS_EX_TOOLWINDOW,
                rect: Some((0, 0, 0, 0)),
                owner: None,
            },
            Box::new(state),
        );
        if !hwnd.is_invalid() {
            TRAY_HWND.with(|c| c.set(hwnd));
            enable_dark_menu_for_window(hwnd);
            win::with::<TrayState, _>(hwnd, |st| st.add_icon(hwnd));
        }
    } else if win::is_window(existing) {
        win::with::<TrayState, _>(existing, |st| st.remove_icon(existing));
        win::destroy(existing);
        TRAY_HWND.with(|c| c.set(HWND::default()));
        VISIBLE.store(false, Ordering::Relaxed);
    } else {
        VISIBLE.store(false, Ordering::Relaxed);
    }
}

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// Balloon notification (only when visible).
pub fn balloon(title: &str, text: &str) {
    if !is_visible() {
        return;
    }
    let hwnd = TRAY_HWND.with(|c| c.get());
    if win::is_window(hwnd) {
        win::with::<TrayState, _>(hwnd, |st| st.show_balloon(hwnd, title, text));
    }
}
