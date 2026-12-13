//! Settings, stored as %LOCALAPPDATA%\SnipPro\settings.json in exactly the C# app's format
//! (PascalCase keys, Mode as a number), so switching between builds keeps your settings.
//!
//! Access from any thread: `settings::get()` for a copy, `settings::update(|s| ...)` to change and save.

use crate::hotkey::{Hotkey, HotkeyAction};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnipMode {
    Rectangle = 0,
    Window = 1,
    FullScreen = 2,
}

impl SnipMode {
    pub fn from_i32(v: i32) -> SnipMode {
        match v {
            1 => SnipMode::Window,
            2 => SnipMode::FullScreen,
            _ => SnipMode::Rectangle, // 3 was Freeform, which was removed
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SnipMode::Rectangle => "Rectangle",
            SnipMode::Window => "Window",
            SnipMode::FullScreen => "Full screen",
        }
    }
    pub const ALL: [SnipMode; 3] = [SnipMode::Rectangle, SnipMode::Window, SnipMode::FullScreen];
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    /// Use `mode()` / `set_mode()`.
    pub mode: i32,
    pub auto_save: bool,
    pub print_screen: bool,
    pub save_folder: String,
    pub first_run_done: bool,
    pub show_preview: bool,
    pub open_markup: bool,
    pub show_tray_icon: bool,
    pub exited_session: Option<String>,
    pub hotkey_snip: String,
    pub hotkey_window: String,
    pub hotkey_full_screen: String,
    pub hotkey_mark_up: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: 0,
            auto_save: true,
            print_screen: false,
            save_folder: default_folder().to_string_lossy().into_owned(),
            first_run_done: false,
            show_preview: false,
            open_markup: false,
            show_tray_icon: false,
            exited_session: None,
            hotkey_snip: crate::channel::DEFAULT_SNIP_KEY.into(),
            hotkey_window: String::new(),
            hotkey_full_screen: String::new(),
            hotkey_mark_up: String::new(),
        }
    }
}

impl Settings {
    pub fn mode(&self) -> SnipMode {
        SnipMode::from_i32(self.mode)
    }
    pub fn set_mode(&mut self, m: SnipMode) {
        self.mode = m as i32;
    }

    pub fn hotkey_text(&self, a: HotkeyAction) -> &str {
        match a {
            HotkeyAction::Snip => &self.hotkey_snip,
            HotkeyAction::SnipWindow => &self.hotkey_window,
            HotkeyAction::SnipFullScreen => &self.hotkey_full_screen,
            HotkeyAction::MarkUpLast => &self.hotkey_mark_up,
        }
    }
    pub fn hotkey(&self, a: HotkeyAction) -> Option<Hotkey> {
        Hotkey::parse(self.hotkey_text(a))
    }
    pub fn set_hotkey(&mut self, a: HotkeyAction, value: String) {
        match a {
            HotkeyAction::Snip => self.hotkey_snip = value,
            HotkeyAction::SnipWindow => self.hotkey_window = value,
            HotkeyAction::SnipFullScreen => self.hotkey_full_screen = value,
            HotkeyAction::MarkUpLast => self.hotkey_mark_up = value,
        }
    }

    /// "Win+Shift+S", or "your shortcut" if none is set.
    pub fn snip_key_text(&self) -> String {
        self.hotkey(HotkeyAction::Snip).map(|h| h.to_string()).unwrap_or_else(|| "your shortcut".into())
    }

    pub fn bindings(&self) -> Vec<(Hotkey, HotkeyAction)> {
        HotkeyAction::ALL.iter().filter_map(|&a| self.hotkey(a).map(|h| (h, a))).collect()
    }

    pub fn file() -> PathBuf {
        crate::log::dir().join("settings.json")
    }

    pub fn load() -> Settings {
        let path = Self::file();
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Settings>(text.trim_start_matches('\u{feff}')) {
                Ok(s) => s,
                Err(e) => {
                    crate::logf!("settings load: {e}");
                    Settings::default()
                }
            },
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self) {
        if cfg!(test) {
            return; // tests never write the settings file
        }
        let path = Self::file();
        let _ = std::fs::create_dir_all(crate::log::dir());
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                // Write then rename, so a crash never leaves a half-written file.
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, text).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(e) => crate::logf!("settings save: {e}"),
        }
    }
}

/// Pictures\Screenshots (follows a moved/OneDrive Pictures folder).
pub fn default_folder() -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s).join("Screenshots");
            }
        }
    }
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Pictures").join("Screenshots")
}

static CURRENT: OnceLock<Mutex<Settings>> = OnceLock::new();

fn cell() -> &'static Mutex<Settings> {
    CURRENT.get_or_init(|| Mutex::new(Settings::load()))
}

/// A copy of the current settings.
pub fn get() -> Settings {
    cell().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Change the settings and save them. Returns whatever the closure returns.
pub fn update<R>(f: impl FnOnce(&mut Settings) -> R) -> R {
    let mut g = cell().lock().unwrap_or_else(|e| e.into_inner());
    let r = f(&mut g);
    g.save();
    r
}

/// Tests: replace the in-memory settings without touching disk.
#[cfg(test)]
pub fn set_for_test(s: Settings) {
    *cell().lock().unwrap_or_else(|e| e.into_inner()) = s;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_csharp_file_format() {
        let json = r#"{ "Mode": 1, "AutoSave": true, "PrintScreen": false,
            "SaveFolder": "C:\\Pics", "FirstRunDone": true, "SomethingNew": 5 }"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.mode(), SnipMode::Window);
        assert_eq!(s.save_folder, "C:\\Pics");
        assert!(s.first_run_done);
        assert!(!s.show_tray_icon);
        let out = serde_json::to_string(&s).unwrap();
        assert!(out.contains("\"Mode\":1") && out.contains("\"HotkeySnip\""));
    }

    #[test]
    fn freeform_maps_to_rectangle() {
        assert_eq!(SnipMode::from_i32(3), SnipMode::Rectangle);
    }
}
