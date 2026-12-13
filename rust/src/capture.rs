//! CONTRACT STUB — replaced by the "system" agent. Port of the capture parts of ../Support.cs and ../Capture.cs.
//! GDI (BitBlt + CAPTUREBLT) of the whole virtual screen by default — it is fast and needs no GPU memory.
//! Windows.Graphics.Capture (D3D11) only when some monitor is HDR: device created lazily, released
//! after 60 s idle, all on a worker thread with a timeout and GDI fallback.

use crate::gfx::Rect;
use crate::image::Image;
use windows::Win32::Foundation::HWND;

/// The whole virtual screen (all monitors) in physical pixels, and its bounds in screen coordinates.
pub fn capture_virtual_screen() -> (Image, Rect) {
    (Image::new(1, 1), Rect::new(0, 0, 1, 1))
}

/// Top-level visible windows, front to back, with their visible frame bounds (DWM extended frame,
/// excluding cloaked/minimised/tool windows and our own). Used for Window mode.
pub fn visible_windows() -> Vec<(HWND, Rect)> {
    Vec::new()
}

/// Monitor work/full rects (screen coordinates), for the overlay toolbar and full-screen mode.
pub fn monitors() -> Vec<Rect> {
    Vec::new()
}
