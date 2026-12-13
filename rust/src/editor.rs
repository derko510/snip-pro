//! CONTRACT STUB — replaced by the "editor" agent. Port of ../EditorForm.cs (markup editor).

use crate::image::Image;
use std::path::PathBuf;
use windows::Win32::Foundation::HWND;

/// Open the markup editor on a copy of `img`. `path`: the saved file, if any (Ctrl+S / auto-save writes back).
pub fn open(_img: Image, _path: Option<PathBuf>) -> HWND {
    HWND::default()
}
