//! CONTRACT STUB — replaced by the "app window" agent. Port of ../MainForm.cs.
//! The Snip Pro window: New snip target, mode switch, recent snips gallery, Settings page.
//! Closing hides it. Actions post app::Command values (SnipFromWindow, OpenShortcuts, ToggleStartup,
//! ToggleAdmin, Quit, SettingsChanged, OpenEditor).

use crate::image::Image;
use std::path::PathBuf;

/// Show (creating if needed) and bring to front.
pub fn show() {}
/// Hide (before a snip started from the window).
pub fn hide() {}
pub fn is_visible() -> bool {
    false
}
/// A snip finished: put it first in Recent snips.
pub fn add_snip(_img: &Image, _path: Option<PathBuf>) {}
/// A line under the snip target ("Copied to the clipboard.", errors). Sticky stays until clicked.
pub fn show_notice(_text: &str, _sticky: bool) {}
/// Repaint (settings changed elsewhere).
pub fn refresh() {}
/// Destroy for real (app exit).
pub fn destroy() {}
