//! CONTRACT STUB — replaced by the "overlay" agent. Port of ../OverlayForm.cs.
//! Full-virtual-screen topmost window showing the frozen screenshot dimmed, with a mode toolbar.
//! When done posts app::Command::SnipDone { image, screen } then closes; on close posts
//! app::Command::OverlayClosed. Changing the mode on the toolbar saves it via settings::update.

use crate::gfx::Rect;
use crate::image::Image;
use crate::settings::SnipMode;
use windows::Win32::Foundation::HWND;

/// Show the overlay. Returns its window.
pub fn show(_shot: Image, _bounds: Rect, _windows: Vec<(HWND, Rect)>, _mode: SnipMode) -> HWND {
    HWND::default()
}

/// Close without snipping (Esc from the hook).
pub fn cancel(_overlay: HWND) {}
