//! CONTRACT STUB — replaced by the "system" agent. Port of Output in ../Support.cs.

use crate::image::Image;
use std::path::{Path, PathBuf};

/// Clipboard: registered "PNG" format + CF_DIB (white-flattened if transparent). Retries up to 4x.
pub fn copy_to_clipboard(_img: &Image) -> bool {
    false
}

/// Save as "Snip Pro yyyy-MM-dd HHmmss.png" (never overwrites: " (2)", " (3)"...). Creates the folder.
pub fn save_to(_img: &Image, _folder: &Path) -> std::io::Result<PathBuf> {
    Err(std::io::Error::other("stub"))
}

/// Open a file/folder with its default app.
pub fn open(_path: &Path) {}

/// Show a file selected in Explorer (or open its folder).
pub fn reveal(_path: &Path) {}
