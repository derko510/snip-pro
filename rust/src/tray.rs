//! CONTRACT STUB — replaced by the "app window" agent. Optional notification-area icon (off by default)
//! with a dark popup menu (Open Snip Pro, New snip, Mark up last snip, Quit). Left click = ShowMain.

/// Create/remove the icon to match the setting.
pub fn set_visible(_on: bool) {}
pub fn is_visible() -> bool {
    false
}
/// Balloon notification (only when visible).
pub fn balloon(_title: &str, _text: &str) {}
