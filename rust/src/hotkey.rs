//! A key plus modifiers, e.g. Win+Shift+S. Stored in settings as that text (same format as the C# app).

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    Snip,
    SnipWindow,
    SnipFullScreen,
    MarkUpLast,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 4] = [HotkeyAction::Snip, HotkeyAction::SnipWindow, HotkeyAction::SnipFullScreen, HotkeyAction::MarkUpLast];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Hotkey {
    pub win: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub vk: u32,
}

impl Hotkey {
    pub fn has_modifier(&self) -> bool {
        self.win || self.ctrl || self.alt || self.shift
    }

    /// Keys that are fine to use alone because they don't type anything.
    pub fn safe_alone(&self) -> bool {
        matches!(self.vk, 0x2C | 0x13 | 0x91 | 0x2D | 0x70..=0x87)
    }

    pub fn parse(text: &str) -> Option<Hotkey> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let mut h = Hotkey::default();
        for raw in text.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            match raw.to_ascii_lowercase().as_str() {
                "win" => h.win = true,
                "ctrl" | "control" => h.ctrl = true,
                "alt" => h.alt = true,
                "shift" => h.shift = true,
                _ => h.vk = vk_from_name(raw),
            }
        }
        if h.vk == 0 { None } else { Some(h) }
    }

    /// The parts as shown on key caps: ["Win", "Shift", "S"].
    pub fn parts(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.win { p.push("Win".to_string()); }
        if self.ctrl { p.push("Ctrl".to_string()); }
        if self.alt { p.push("Alt".to_string()); }
        if self.shift { p.push("Shift".to_string()); }
        p.push(key_name(self.vk));
        p
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.parts().join("+"))
    }
}

pub fn key_name(vk: u32) -> String {
    match vk {
        0x2C => "Print Screen".into(),
        0x13 => "Pause".into(),
        0x91 => "Scroll Lock".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x1B => "Esc".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap().to_string(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("Key{}", vk),
    }
}

fn vk_from_name(name: &str) -> u32 {
    (1..0xFF).find(|&vk| key_name(vk).eq_ignore_ascii_case(name)).unwrap_or(0)
}

pub fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5 | 0x5B | 0x5C)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_the_same_text() {
        for t in ["Win+Shift+S", "Ctrl+Alt+F9", "Print Screen", "Win+Alt+Page Up", "Ctrl+Shift+Num 5", "Alt+/"] {
            assert_eq!(Hotkey::parse(t).unwrap().to_string(), t);
        }
    }

    #[test]
    fn plain_letters_are_not_safe_alone_but_function_keys_are() {
        assert!(!Hotkey::parse("S").unwrap().safe_alone());
        assert!(Hotkey::parse("F8").unwrap().safe_alone());
        assert!(Hotkey::parse("Print Screen").unwrap().safe_alone());
    }

    #[test]
    fn empty_text_means_no_shortcut() {
        assert!(Hotkey::parse("").is_none());
        assert!(Hotkey::parse("Win+Shift").is_none());
    }
}
