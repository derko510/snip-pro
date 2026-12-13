//! Colours and type. Same tokens as the C# app: black first, electric blue as the one accent,
//! Bahnschrift (Windows' built-in DIN face) rendered with ClearType.

use crate::gfx::Color;

pub const SIGNAL: Color = Color::rgb(0x2E, 0x8B, 0xFF); // electric blue: selection, switches, focus
pub const SIGNAL_INK: Color = Color::rgb(0xFF, 0xFF, 0xFF); // text on blue
pub const SIGNAL_WASH: Color = Color::rgb(0x0A, 0x14, 0x24); // blue-black fill behind a hovered target / notice
pub const SURFACE: Color = Color::rgb(0x00, 0x00, 0x00); // window background
pub const SURFACE_HOVER: Color = Color::rgb(0x1A, 0x1A, 0x1C);
pub const SURFACE_ACTIVE: Color = Color::rgb(0x22, 0x22, 0x25);
pub const EDGE: Color = Color::rgb(0x2A, 0x2A, 0x2D); // neutral outline / divider
pub const EDGE_STRONG: Color = Color::rgb(0x3A, 0x3A, 0x3F);
pub const TEXT: Color = Color::rgb(0xF5, 0xF5, 0xF5);
pub const TEXT_DIM: Color = Color::rgb(0x8E, 0x8E, 0x93);
pub const EDITOR_BG: Color = Color::rgb(0x0C, 0x0C, 0x0D);
/// Overlay dimming over the frozen screen (alpha out of 255).
pub const DIM_ALPHA: u8 = 120;

// Tray/popup menu panel (softer than black so it sits next to the taskbar).
pub const MENU_PANEL: Color = Color::rgb(0x20, 0x20, 0x23);
pub const MENU_HOVER: Color = Color::rgb(0x30, 0x30, 0x35);
pub const MENU_LINE: Color = Color::rgb(0x36, 0x36, 0x3B);

/// Regular weight face.
pub const FONT: &str = "Bahnschrift";
/// Strong weight face (titles, key caps, buttons).
pub const FONT_STRONG: &str = "Bahnschrift SemiBold";
/// Fallbacks when Bahnschrift is missing (very old Windows 10).
pub const FONT_FALLBACK: &str = "Segoe UI";
pub const FONT_STRONG_FALLBACK: &str = "Segoe UI Semibold";
