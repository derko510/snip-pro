//! Keyboard shortcuts window. Port of ../ShortcutsForm.cs.

use crate::app::{self, Command};
use crate::gfx::{self, Cap, Canvas, Color, Font, Rect};
use crate::hook;
use crate::hotkey::HotkeyAction;
use crate::settings::{self, Settings};
use crate::theme;
use crate::win;
use std::cell::Cell;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

const ROWS: [(HotkeyAction, &str); 4] = [
    (HotkeyAction::Snip, "New snip"),
    (HotkeyAction::SnipWindow, "Window snip"),
    (HotkeyAction::SnipFullScreen, "Full-screen snip"),
    (HotkeyAction::MarkUpLast, "Mark up last snip"),
];

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0);
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(0);

thread_local! {
    static SHORTCUTS_HWND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    None,
    Pill(usize),
    Clear(usize),
    Reset,
    Done,
}

struct Fonts {
    title: Font,
    body: Font,
    key: Font,
}

impl Fonts {
    fn new(s: f32) -> Self {
        Self {
            title: Font::new(true, 19.0 * s),
            body: Font::new(false, 14.0 * s),
            key: Font::new(true, 13.5 * s),
        }
    }
}

pub(crate) struct ShortcutsState {
    s: f32,
    fonts: Fonts,
    client_w: i32,
    client_h: i32,
    pill: [Rect; 4],
    clear: [Rect; 4],
    reset: Rect,
    done: Rect,
    recording: Option<usize>,
    hover: Hit,
    note: String,
    note_is_error: bool,
    tracking_leave: bool,
}

impl ShortcutsState {
    fn new() -> Self {
        let mut st = Self {
            s: 1.0,
            fonts: Fonts::new(1.0),
            client_w: 480,
            client_h: 376,
            pill: [Rect::default(); 4],
            clear: [Rect::default(); 4],
            reset: Rect::default(),
            done: Rect::default(),
            recording: None,
            hover: Hit::None,
            note: String::new(),
            note_is_error: false,
            tracking_leave: false,
        };
        st.compute_layout(1.0);
        st
    }

    fn r(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    fn compute_layout(&mut self, s: f32) {
        self.s = s;
        self.fonts = Fonts::new(s);
        let w = self.r(480.0);
        let pad = self.r(28.0);
        let row_h = self.r(52.0);
        let top = self.r(96.0);
        for i in 0..ROWS.len() {
            let y = top + i as i32 * row_h;
            self.pill[i] = Rect::new(w - pad - self.r(190.0), y + self.r(9.0), self.r(158.0), self.r(34.0));
            self.clear[i] = Rect::new(self.pill[i].right() + self.r(6.0), y + self.r(13.0), self.r(26.0), self.r(26.0));
        }
        let foot_y = top + ROWS.len() as i32 * row_h + self.r(44.0);
        self.done = Rect::new(w - pad - self.r(96.0), foot_y, self.r(96.0), self.r(36.0));
        self.reset = Rect::new(pad - self.r(8.0), foot_y, self.r(150.0), self.r(36.0));
        self.client_w = w;
        self.client_h = foot_y + self.r(36.0) + pad;
    }

    fn rescale(&mut self, hwnd: HWND, center: bool) {
        let s = win::scale(hwnd);
        self.compute_layout(s);
        let (ow, oh) = outer_size_for_client(hwnd, self.client_w, self.client_h);
        unsafe {
            if center {
                let mut wa = RECT::default();
                let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
                let x = wa.left + ((wa.right - wa.left) - ow) / 2;
                let y = wa.top + ((wa.bottom - wa.top) - oh) / 2;
                let _ = SetWindowPos(hwnd, None, x, y, ow, oh, SWP_NOZORDER | SWP_NOACTIVATE);
            } else {
                let _ = SetWindowPos(hwnd, None, 0, 0, ow, oh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        win::invalidate(hwnd);
    }

    fn render(&self, c: &mut Canvas) {
        c.clear(theme::SURFACE);
        let pad = self.r(28.0);
        let st = settings::get();

        c.text(
            "Keyboard shortcuts",
            &self.fonts.title,
            Rect::new(pad, self.r(24.0), self.client_w, self.r(28.0)),
            theme::TEXT,
            gfx::LEFT,
        );
        c.text(
            "Click a shortcut, then press the new keys.",
            &self.fonts.body,
            Rect::new(pad, self.r(56.0), self.client_w - pad * 2, self.r(22.0)),
            theme::TEXT_DIM,
            gfx::END_ELLIPSIS,
        );

        for (i, &(action, label)) in ROWS.iter().enumerate() {
            let p = self.pill[i];
            let y = p.y - self.r(9.0);
            if i > 0 {
                c.line(pad as f32, y as f32, (self.client_w - pad) as f32, y as f32, theme::EDGE, 1.0, Cap::Flat);
            }
            c.text(label, &self.fonts.body, Rect::new(pad, y, self.r(220.0), self.r(52.0)), theme::TEXT, gfx::VCENTER);

            let rec = self.recording == Some(i);
            let hover = self.hover == Hit::Pill(i);
            let hk = st.hotkey(action);

            let bg = if rec {
                Color::rgb(0x10, 0x1C, 0x30)
            } else if hover {
                theme::SURFACE_ACTIVE
            } else {
                theme::SURFACE_HOVER
            };
            let radius = self.r(8.0) as f32;
            c.fill_round(p.f(), radius, bg);
            let edge_col = if rec { theme::SIGNAL } else { theme::EDGE };
            let edge_w = if rec { (1.5 * self.s).max(1.5) } else { 1.0 };
            c.stroke_round(p.f(), radius, edge_col, edge_w);

            let text = if rec {
                "Press keys\u{2026}".to_string()
            } else {
                hk.map(|h| h.to_string()).unwrap_or_else(|| "Not set".to_string())
            };
            let color = if rec {
                theme::SIGNAL
            } else if hk.is_some() {
                theme::TEXT
            } else {
                theme::TEXT_DIM
            };
            let font = if rec || hk.is_none() { &self.fonts.body } else { &self.fonts.key };
            c.text(&text, font, p, color, gfx::CENTER | gfx::VCENTER | gfx::END_ELLIPSIS);

            if hk.is_some() && !rec {
                let cl = self.clear[i];
                let chover = self.hover == Hit::Clear(i);
                if chover {
                    c.fill_round(cl.f(), self.r(6.0) as f32, theme::SURFACE_HOVER);
                }
                let xcol = if chover { theme::TEXT } else { theme::TEXT_DIM };
                let cx = cl.x as f32 + cl.w as f32 / 2.0;
                let cy = cl.y as f32 + cl.h as f32 / 2.0;
                let a = 4.5 * self.s;
                let w = 1.5 * self.s;
                c.line(cx - a, cy - a, cx + a, cy + a, xcol, w, Cap::Flat);
                c.line(cx + a, cy - a, cx - a, cy + a, xcol, w, Cap::Flat);
            }
        }

        if !self.note.is_empty() {
            let ny = self.pill[ROWS.len() - 1].bottom() + self.r(18.0);
            let col = if self.note_is_error { Color::rgb(0xFF, 0x6B, 0x60) } else { theme::SIGNAL };
            c.text(
                &self.note,
                &self.fonts.body,
                Rect::new(pad, ny, self.client_w - pad * 2, self.r(22.0)),
                col,
                gfx::END_ELLIPSIS,
            );
        }

        c.text(
            "Reset to defaults",
            &self.fonts.body,
            self.reset,
            if self.hover == Hit::Reset { theme::TEXT } else { theme::TEXT_DIM },
            gfx::VCENTER | gfx::CENTER,
        );

        let done_bg = if self.hover == Hit::Done { Color::rgb(0x4A, 0x9C, 0xFF) } else { theme::SIGNAL };
        c.fill_round(self.done.f(), self.r(8.0) as f32, done_bg);
        c.text("Done", &self.fonts.key, self.done, theme::SIGNAL_INK, gfx::CENTER | gfx::VCENTER);
    }

    fn hit_test(&self, x: i32, y: i32) -> Hit {
        let st = settings::get();
        for (i, &(action, _)) in ROWS.iter().enumerate() {
            if self.pill[i].contains(x, y) {
                return Hit::Pill(i);
            }
            if self.clear[i].contains(x, y) && st.hotkey(action).is_some() {
                return Hit::Clear(i);
            }
        }
        if self.reset.contains(x, y) {
            return Hit::Reset;
        }
        if self.done.contains(x, y) {
            return Hit::Done;
        }
        Hit::None
    }

    fn start_recording(&mut self, hwnd: HWND, row: usize) {
        self.recording = Some(row);
        self.set_note(hwnd, "Press the new keys. Esc cancels, Backspace clears.", false);
        hook::set_recorder(Some(hwnd));
        win::invalidate(hwnd);
    }

    fn stop_recording(&mut self, hwnd: HWND) {
        if self.recording.is_none() {
            return;
        }
        self.recording = None;
        hook::set_recorder(None);
        win::invalidate(hwnd);
    }

    fn on_recorded(&mut self, hwnd: HWND, packed: usize) {
        let Some(row) = self.recording.take() else {
            return;
        };
        hook::set_recorder(None);
        let hk = hook::unpack(packed);

        if !hk.has_modifier() && hk.vk == 0x1B {
            win::invalidate(hwnd);
            return;
        }
        if !hk.has_modifier() && (hk.vk == 0x08 || hk.vk == 0x2E) {
            self.set_hotkey(hwnd, row, "");
            self.set_note(hwnd, &format!("{} has no shortcut now.", ROWS[row].1), false);
            return;
        }
        if !hk.has_modifier() && !hk.safe_alone() {
            self.set_note(hwnd, "Add Ctrl, Alt, Shift or Win so normal typing still works.", true);
            return;
        }

        let text = hk.to_string();
        let st = settings::get();
        if let Some(prev) = (0..ROWS.len()).find(|&i| i != row && st.hotkey(ROWS[i].0) == Some(hk)) {
            settings::update(|s| {
                s.set_hotkey(ROWS[prev].0, String::new());
                s.set_hotkey(ROWS[row].0, text.clone());
            });
            app::post(Command::SettingsChanged);
            self.set_note(hwnd, &format!("{text} moved here from {}.", ROWS[prev].1), false);
            return;
        }
        self.set_hotkey(hwnd, row, &text);
        self.set_note(hwnd, &format!("{} is now {text}.", ROWS[row].1), false);
    }

    fn set_hotkey(&mut self, hwnd: HWND, row: usize, text: &str) {
        settings::update(|s| s.set_hotkey(ROWS[row].0, text.to_string()));
        app::post(Command::SettingsChanged);
        win::invalidate(hwnd);
    }

    fn reset_defaults(&mut self, hwnd: HWND) {
        self.stop_recording(hwnd);
        let d = Settings::default();
        settings::update(|s| {
            for &(action, _) in &ROWS {
                s.set_hotkey(action, d.hotkey_text(action).to_string());
            }
        });
        app::post(Command::SettingsChanged);
        self.set_note(hwnd, &format!("Shortcuts reset. New snip is {}.", d.hotkey_snip), false);
    }

    fn set_note(&mut self, hwnd: HWND, text: &str, error: bool) {
        self.note = text.to_string();
        self.note_is_error = error;
        win::invalidate(hwnd);
    }
}

impl win::Handler for ShortcutsState {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => win::paint(hwnd, |c| self.render(c)),
            WM_DPICHANGED => {
                self.rescale(hwnd, false);
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    win::set_cursor_hand(self.hover != Hit::None);
                    return Some(LRESULT(1));
                }
                None
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    self.tracking_leave = true;
                }
                let (x, y) = win::mouse_pos(lp);
                let h = self.hit_test(x, y);
                if h != self.hover {
                    self.hover = h;
                    win::set_cursor_hand(h != Hit::None);
                    win::invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                if self.hover != Hit::None {
                    self.hover = Hit::None;
                    win::invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = win::mouse_pos(lp);
                match self.hit_test(x, y) {
                    Hit::Pill(i) => self.start_recording(hwnd, i),
                    Hit::Clear(i) => {
                        self.stop_recording(hwnd);
                        self.set_hotkey(hwnd, i, "");
                        self.set_note(hwnd, &format!("{} has no shortcut now.", ROWS[i].1), false);
                    }
                    Hit::Reset => self.reset_defaults(hwnd),
                    Hit::Done => win::post_close(hwnd),
                    Hit::None => self.stop_recording(hwnd),
                }
                Some(LRESULT(0))
            }
            win::WM_APP_RECORDED => {
                self.on_recorded(hwnd, wp.0);
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                hook::set_recorder(None);
                SHORTCUTS_HWND.with(|c| {
                    if c.get() == hwnd {
                        c.set(HWND::default());
                    }
                });
                None
            }
            _ => None,
        }
    }
}

fn outer_size_for_client(hwnd: HWND, cw: i32, ch: i32) -> (i32, i32) {
    let mut rc = RECT { left: 0, top: 0, right: cw, bottom: ch };
    unsafe {
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        let dpi = if dpi == 0 { 96 } else { dpi };
        let _ = AdjustWindowRectExForDpi(&mut rc, STYLE, false, EX_STYLE, dpi);
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

fn create_window_hidden() -> HWND {
    let hwnd = win::create(
        win::Create {
            class: "SnipPro.Shortcuts",
            title: "Keyboard shortcuts",
            style: STYLE,
            ex_style: EX_STYLE,
            rect: Some((0, 0, 480, 376)),
            owner: None,
        },
        Box::new(ShortcutsState::new()),
    );
    if !hwnd.is_invalid() {
        win::dark_frame(hwnd, false);
        win::with::<ShortcutsState, _>(hwnd, |st| st.rescale(hwnd, true));
    }
    hwnd
}

#[cfg(test)]
pub(crate) fn create_hidden() -> HWND {
    create_window_hidden()
}

/// Open (or raise) the Keyboard shortcuts window. Saving posts Command::SettingsChanged.
pub fn open() {
    let existing = SHORTCUTS_HWND.with(|c| c.get());
    if win::is_window(existing) {
        win::bring_to_front(existing);
        return;
    }
    let hwnd = create_window_hidden();
    if !hwnd.is_invalid() {
        SHORTCUTS_HWND.with(|c| c.set(hwnd));
        win::bring_to_front(hwnd);
    }
}

#[cfg(test)]
pub(crate) fn render_offscreen(hwnd: HWND) -> crate::image::Image {
    let (w, h) = win::client_size(hwnd);
    gfx::render_offscreen(w, h, |c| {
        win::with::<ShortcutsState, _>(hwnd, |st| st.render(c));
    })
}

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::mainwin::APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Hotkey;

    fn click(hwnd: HWND, pt: (i32, i32)) {
        let lp = win::make_lparam(pt.0, pt.1);
        win::send(hwnd, WM_LBUTTONUP, 0, lp);
    }

    #[test]
    fn recording_a_new_shortcut_saves_it() {
        let _g = test_lock();
        let mut s = Settings::default();
        s.hotkey_snip = "Win+Shift+S".into();
        settings::set_for_test(s);
        let _ = app::drain();

        win::test_thread(|| {
            let hwnd = create_hidden();
            let pill1 = win::with::<ShortcutsState, _>(hwnd, |st| st.pill[1].center()).unwrap();

            click(hwnd, pill1);
            let recording = win::with::<ShortcutsState, _>(hwnd, |st| st.recording).unwrap();
            assert_eq!(recording, Some(1));

            let hk = Hotkey::parse("Ctrl+Alt+W").unwrap();
            win::send(hwnd, win::WM_APP_RECORDED, hook::pack(hk), 0);

            assert_eq!(settings::get().hotkey_window, "Ctrl+Alt+W");
            let cmds = app::drain();
            assert!(cmds.iter().any(|c| matches!(c, Command::SettingsChanged)));

            win::destroy(hwnd);
        });
    }

    #[test]
    fn a_plain_letter_is_refused() {
        let _g = test_lock();
        let mut s = Settings::default();
        s.hotkey_snip = "Win+Shift+S".into();
        settings::set_for_test(s);
        let _ = app::drain();

        win::test_thread(|| {
            let hwnd = create_hidden();
            let pill0 = win::with::<ShortcutsState, _>(hwnd, |st| st.pill[0].center()).unwrap();

            click(hwnd, pill0);
            let q = Hotkey { win: false, ctrl: false, alt: false, shift: false, vk: b'Q' as u32 };
            win::send(hwnd, win::WM_APP_RECORDED, hook::pack(q), 0);

            assert_eq!(settings::get().hotkey_snip, "Win+Shift+S");
            let (err, note) = win::with::<ShortcutsState, _>(hwnd, |st| (st.note_is_error, st.note.clone())).unwrap();
            assert!(err);
            assert!(note.contains("Ctrl, Alt, Shift or Win"));

            win::destroy(hwnd);
        });
    }

    #[test]
    fn conflicting_shortcut_moves_over_and_esc_cancels_and_backspace_clears() {
        let _g = test_lock();
        let mut s = Settings::default();
        s.hotkey_snip = "Win+Shift+S".into();
        s.hotkey_window = "Ctrl+Alt+W".into();
        settings::set_for_test(s);

        win::test_thread(|| {
            let hwnd = create_hidden();
            let (p0, p2) = win::with::<ShortcutsState, _>(hwnd, |st| (st.pill[0].center(), st.pill[2].center())).unwrap();

            // Esc cancels without changing
            click(hwnd, p0);
            let esc = Hotkey { vk: 0x1B, ..Default::default() };
            win::send(hwnd, win::WM_APP_RECORDED, hook::pack(esc), 0);
            assert_eq!(settings::get().hotkey_snip, "Win+Shift+S");

            // Conflict moves over
            click(hwnd, p2);
            let conflict = Hotkey::parse("Ctrl+Alt+W").unwrap();
            win::send(hwnd, win::WM_APP_RECORDED, hook::pack(conflict), 0);
            let cur = settings::get();
            assert_eq!(cur.hotkey_window, "");
            assert_eq!(cur.hotkey_full_screen, "Ctrl+Alt+W");

            // Backspace clears
            click(hwnd, p2);
            let bs = Hotkey { vk: 0x08, ..Default::default() };
            win::send(hwnd, win::WM_APP_RECORDED, hook::pack(bs), 0);
            assert_eq!(settings::get().hotkey_full_screen, "");

            win::destroy(hwnd);
        });
    }
}
