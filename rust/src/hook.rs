//! CONTRACT STUB — replaced by the "system" agent. Port of ../KeyboardHook.cs.
//! Low-level keyboard hook (WH_KEYBOARD_LL) on its own thread with its own message pump.
//! Swallows bound hotkeys (and injects VK 0xE8 when Win/Alt is involved so the Start menu doesn't
//! open), re-installs itself every 10 s and on `reinstall()`, posts app::Command::{Snip(..), MarkUpLast,
//! CancelSnip} — never does work inside the callback.

use crate::hotkey::{Hotkey, HotkeyAction};
use windows::Win32::Foundation::HWND;

/// Start the hook thread (idempotent).
pub fn start() {}
/// Stop it (on exit).
pub fn stop() {}
/// Re-install the hook (after resume / unlock / display change).
pub fn reinstall() {}
pub fn set_bindings(_b: Vec<(Hotkey, HotkeyAction)>) {}
pub fn set_print_screen(_on: bool) {}
/// While snipping, Esc is swallowed and posts Command::CancelSnip.
pub fn set_intercept_escape(_on: bool) {}
/// Recording mode for the shortcuts window: the next key combo (with or without modifiers) is
/// swallowed and sent to `target` as WM_APP_RECORDED with wparam = pack(hotkey). None = off.
pub fn set_recorder(_target: Option<HWND>) {}

pub fn pack(h: Hotkey) -> usize {
    (h.vk as usize) | (h.win as usize) << 16 | (h.ctrl as usize) << 17 | (h.alt as usize) << 18 | (h.shift as usize) << 19
}
pub fn unpack(v: usize) -> Hotkey {
    Hotkey { vk: (v & 0xFFFF) as u32, win: v >> 16 & 1 == 1, ctrl: v >> 17 & 1 == 1, alt: v >> 18 & 1 == 1, shift: v >> 19 & 1 == 1 }
}
