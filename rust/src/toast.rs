//! CONTRACT STUB — replaced by the "overlay" agent. Port of ../ToastForm.cs.
//! Small corner card after a snip: thumbnail, "Copied" (or "Couldn't copy"), Mark up / Show in folder.
//! Auto-closes after a few seconds unless hovered. "Mark up" posts Command::OpenEditor.

use crate::gfx::Rect;
use crate::image::Image;
use std::path::PathBuf;
use windows::Win32::Foundation::HWND;

pub fn show(_img: &Image, _copied: bool, _path: Option<PathBuf>, _near: Rect) -> HWND {
    HWND::default()
}
