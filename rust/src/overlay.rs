//! Port of ../OverlayForm.cs.
//! Full-virtual-screen topmost window showing the frozen screenshot dimmed, with a mode toolbar.
//! When done posts app::Command::SnipDone { image, screen } then closes; on close posts
//! app::Command::OverlayClosed. Changing the mode on the toolbar saves it via settings::update.

use crate::app::{self, Command};
use crate::gfx::{self, Bitmap, Canvas, Cap, Color, Font, Interp, Rect, RectF};
use crate::image::Image;
use crate::settings::{self, SnipMode};
use crate::theme;
use crate::win;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_IDLE: usize = 1;
const WM_APP_CANCEL: u32 = WM_APP + 100;

const BTN_MODES: [SnipMode; 3] = [SnipMode::Rectangle, SnipMode::Window, SnipMode::FullScreen];
const BTN_NAMES: [&str; 4] = ["Rectangle", "Window", "Full screen", "Cancel  Esc"];

struct Overlay {
    shot: Image,
    shot_bmp: Bitmap,
    dim_bmp: Bitmap,
    bounds: Rect,
    windows: Vec<Rect>, // client coords, front to back
    mode: SnipMode,
    done: bool,
    closed_posted: bool,

    // interaction state (client coords)
    dragging: bool,
    start: (i32, i32),
    mouse: (i32, i32),
    sel: Rect,
    hover_win: Rect,
    hover_btn: i32,

    // toolbar & fonts
    s: f32,
    mon: Rect, // active monitor in client coords
    bar: Rect,
    btn: [Rect; 4],
    hint_font: Font,
    pill_font: Font,

    last_activity: Instant,
    visible: bool,
}

impl Overlay {
    fn new(shot: Image, bounds: Rect, windows_screen: Vec<(HWND, Rect)>, mode: SnipMode, visible: bool) -> Self {
        let shot_bmp = Bitmap::from_image(&shot);
        let dim_bmp = make_dimmed_bitmap(&shot);
        let mode = if mode == SnipMode::Window { SnipMode::Window } else { SnipMode::Rectangle };
        let windows = windows_screen
            .into_iter()
            .map(|(_, r)| r.offset(-bounds.x, -bounds.y))
            .collect();

        // Temporary 1.0 scale; finalized in WM_CREATE once hwnd exists for win::scale(hwnd).
        let s = 1.0;
        let hint_font = Font::new(false, 14.0 * s);
        let pill_font = Font::new(true, 13.0 * s);

        let mut ov = Overlay {
            shot,
            shot_bmp,
            dim_bmp,
            bounds,
            windows,
            mode,
            done: false,
            closed_posted: false,
            dragging: false,
            start: (0, 0),
            mouse: (-100, -100),
            sel: Rect::default(),
            hover_win: Rect::default(),
            hover_btn: -1,
            s,
            mon: Rect::new(0, 0, bounds.w, bounds.h),
            bar: Rect::default(),
            btn: [Rect::default(); 4],
            hint_font,
            pill_font,
            last_activity: Instant::now(),
            visible,
        };
        ov.layout_toolbar(cursor_pos());
        ov
    }

    fn init_dpi(&mut self, hwnd: HWND) {
        let s = win::scale(hwnd);
        if (s - self.s).abs() > f32::EPSILON {
            self.s = s;
            self.hint_font = Font::new(false, 14.0 * s);
            self.pill_font = Font::new(true, 13.0 * s);
        }
        self.layout_toolbar(cursor_pos());
    }

    fn r(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    fn monitor_at_screen(&self, pt: (i32, i32)) -> Rect {
        let client = Rect::new(0, 0, self.bounds.w, self.bounds.h);
        if !self.visible {
            return client;
        }
        if let Some(m) = monitor_rect(pt) {
            let rel = m.offset(-self.bounds.x, -self.bounds.y).intersect(&client);
            if !rel.is_empty() {
                return rel;
            }
        }
        client
    }

    fn layout_toolbar(&mut self, cursor_screen: (i32, i32)) {
        let mon = self.monitor_at_screen(cursor_screen);
        self.mon = mon;
        let b = self.r(40.0);
        let gap = self.r(4.0);
        let pad = self.r(6.0);
        let sep = self.r(13.0);
        let hint_w = self.r(150.0);
        let w = pad + 3 * b + 2 * gap + sep + b + self.r(14.0) + hint_w + pad;
        let h = b + pad * 2;
        self.bar = Rect::new(mon.x + (mon.w - w) / 2, mon.y + self.r(18.0), w, h);
        let mut x = self.bar.x + pad;
        let y = self.bar.y + pad;
        for i in 0..3 {
            self.btn[i] = Rect::new(x, y, b, b);
            x += b + gap;
        }
        x += sep - gap;
        self.btn[3] = Rect::new(x, y, b, b);
    }

    fn hint_rect(&self) -> Rect {
        Rect::from_ltrb(self.btn[3].right() + self.r(14.0), self.bar.y, self.bar.right() - self.r(6.0), self.bar.bottom())
    }

    fn hit_button(&self, x: i32, y: i32) -> Option<usize> {
        self.btn.iter().position(|r| r.contains(x, y))
    }

    fn clamp(&self, p: (i32, i32)) -> (i32, i32) {
        (p.0.clamp(0, (self.bounds.w - 1).max(0)), p.1.clamp(0, (self.bounds.h - 1).max(0)))
    }

    fn update_hover(&mut self, p: (i32, i32)) {
        self.hover_btn = self.hit_button(p.0, p.1).map(|i| i as i32).unwrap_or(-1);
        if self.mode == SnipMode::Window {
            let mut w = Rect::default();
            if !self.bar.contains(p.0, p.1) {
                for &r in &self.windows {
                    if r.contains(p.0, p.1) {
                        w = r;
                        break;
                    }
                }
                if w.is_empty() {
                    w = self.monitor_at_screen((p.0 + self.bounds.x, p.1 + self.bounds.y));
                }
            }
            self.hover_win = w;
        } else {
            self.hover_win = Rect::default();
        }
    }

    fn press_button(&mut self, hwnd: HWND, i: usize, click_pt: (i32, i32)) {
        if i == 3 {
            self.do_cancel(hwnd);
            return;
        }
        let m = BTN_MODES[i];
        if m == SnipMode::FullScreen {
            // Snip the whole monitor under the cursor.
            let mon = self.monitor_at_screen((click_pt.0 + self.bounds.x, click_pt.1 + self.bounds.y));
            let img = self.crop(mon);
            self.finish(hwnd, img, mon);
            return;
        }
        self.mode = m;
        self.dragging = false;
        self.sel = Rect::default();
        settings::update(|s| s.set_mode(m));
        self.update_hover(self.mouse);
        win::invalidate(hwnd);
    }

    fn crop(&self, r: Rect) -> Image {
        let clamped = r.intersect(&Rect::new(0, 0, self.shot.w as i32, self.shot.h as i32));
        self.shot.crop(clamped.x, clamped.y, clamped.w, clamped.h)
    }

    fn finish(&mut self, hwnd: HWND, image: Image, client_rect: Rect) {
        if self.done {
            return;
        }
        self.done = true;
        if self.dragging {
            self.dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        let screen = client_rect.offset(self.bounds.x, self.bounds.y);
        if self.visible {
            win::show(hwnd, SW_HIDE);
        }
        app::post(Command::SnipDone { image, screen });
        win::post_close(hwnd);
    }

    fn do_cancel(&mut self, hwnd: HWND) {
        if self.done {
            return;
        }
        self.done = true;
        if self.dragging {
            self.dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        win::post_close(hwnd);
    }

    fn post_closed_once(&mut self) {
        if !self.closed_posted {
            self.closed_posted = true;
            app::post(Command::OverlayClosed);
        }
    }

    // ---------- painting ----------

    fn render(&self, c: &mut Canvas) {
        let w = self.bounds.w;
        let h = self.bounds.h;
        c.set_copy_mode(true);
        c.draw_bitmap(&self.dim_bmp, RectF::new(0.0, 0.0, w as f32, h as f32), None, Interp::Nearest);

        let bright = match self.mode {
            SnipMode::Rectangle => self.sel,
            SnipMode::Window => self.hover_win,
            _ => Rect::default(),
        };
        let lit = bright.intersect(&Rect::new(0, 0, w, h));
        if !lit.is_empty() {
            c.draw_bitmap(&self.shot_bmp, lit.f(), Some(lit.f()), Interp::Nearest);
        }
        c.set_copy_mode(false);

        if !bright.is_empty() {
            self.draw_frame(c, bright);
        }
        self.draw_toolbar(c);
    }

    fn draw_frame(&self, c: &mut Canvas, r: Rect) {
        c.set_antialias(false);
        // 1px frame immediately outside the selection rect (PixelOffsetModeHalf shifts centers by 0.5).
        c.stroke_rect(
            RectF::new(r.x as f32 - 0.5, r.y as f32 - 0.5, r.w as f32 + 1.0, r.h as f32 + 1.0),
            theme::SIGNAL,
            1.0,
        );

        let t = self.r(3.0).max(3);
        let arm = self.r(16.0).min(r.w.min(r.h) / 2 + t);
        let (l, tp, rt, bm) = ((r.x - t) as f32, (r.y - t) as f32, r.right() as f32, r.bottom() as f32);
        let (tf, af) = (t as f32, arm as f32);
        c.fill_rect(RectF::new(l, tp, af, tf), theme::SIGNAL);
        c.fill_rect(RectF::new(l, tp, tf, af), theme::SIGNAL);
        c.fill_rect(RectF::new(rt + tf - af, tp, af, tf), theme::SIGNAL);
        c.fill_rect(RectF::new(rt, tp, tf, af), theme::SIGNAL);
        c.fill_rect(RectF::new(l, bm, af, tf), theme::SIGNAL);
        c.fill_rect(RectF::new(l, bm + tf - af, tf, af), theme::SIGNAL);
        c.fill_rect(RectF::new(rt + tf - af, bm, af, tf), theme::SIGNAL);
        c.fill_rect(RectF::new(rt, bm + tf - af, tf, af), theme::SIGNAL);

        let pill = self.pill_rect(r);
        let text = size_text(r);
        c.set_antialias(true);
        let rad = self.r(5.0) as f32;
        c.fill_round(pill.f(), rad, theme::SURFACE.with_alpha(235));
        c.stroke_round(pill.f(), rad, theme::SIGNAL, 1.0);
        c.text(&text, &self.pill_font, pill, theme::TEXT, gfx::CENTER | gfx::VCENTER);
        c.set_antialias(false);
    }

    fn pill_rect(&self, r: Rect) -> Rect {
        let (sw, sh) = gfx::measure(&size_text(r), &self.pill_font);
        let w = sw + self.r(10.0);
        let h = sh + self.r(6.0);
        let mut x = r.x;
        let mut y = r.bottom() + self.r(8.0);
        if y + h > self.bounds.h {
            y = r.bottom() - h - self.r(8.0);
        }
        if x + w > self.bounds.w {
            x = self.bounds.w - w - self.r(4.0);
        }
        Rect::new(x.max(0), y.max(0), w, h)
    }

    fn draw_toolbar(&self, c: &mut Canvas) {
        c.set_antialias(true);
        let bar_rad = self.r(12.0) as f32;
        c.fill_round(self.bar.f(), bar_rad, theme::SURFACE.with_alpha(245));
        c.stroke_round(self.bar.f(), bar_rad, theme::EDGE, 1.0);

        for (i, r) in self.btn.iter().enumerate() {
            let active = i < 3 && BTN_MODES[i] == self.mode;
            let hover = i as i32 == self.hover_btn;
            if active || hover {
                c.fill_round(
                    r.f(),
                    self.r(8.0) as f32,
                    if active { theme::SURFACE_ACTIVE } else { theme::SURFACE_HOVER },
                );
            }
            if active {
                let accent = RectF::new(
                    r.x as f32 + r.w as f32 * 0.3,
                    (r.bottom() - self.r(3.0)) as f32,
                    r.w as f32 * 0.4,
                    self.r(3.0) as f32,
                );
                c.fill_round(accent, 1.5 * self.s, theme::SIGNAL);
            }
            let icon_kind = if i == 3 { 4 } else { i };
            self.draw_icon(c, icon_kind, *r, if active { theme::SIGNAL } else { theme::TEXT });
        }

        let sx = (self.btn[2].right() + self.btn[3].x) as f32 / 2.0;
        c.line(
            sx,
            (self.bar.y + self.r(12.0)) as f32,
            sx,
            (self.bar.bottom() - self.r(12.0)) as f32,
            theme::EDGE,
            1.0,
            Cap::Flat,
        );

        let hint = if self.hover_btn >= 0 {
            BTN_NAMES[self.hover_btn as usize]
        } else if self.mode == SnipMode::Window {
            "Click a window"
        } else {
            "Drag to select"
        };
        let hint_col = if self.hover_btn >= 0 { theme::TEXT } else { theme::TEXT_DIM };
        c.text(hint, &self.hint_font, self.hint_rect(), hint_col, gfx::VCENTER | gfx::END_ELLIPSIS);
        c.set_antialias(false);
    }

    fn draw_icon(&self, c: &mut Canvas, kind: usize, box_rect: Rect, col: Color) {
        let u = self.s;
        let cx = box_rect.x as f32 + box_rect.w as f32 / 2.0;
        let cy = box_rect.y as f32 + box_rect.h as f32 / 2.0;
        let pw = 1.75 * u;
        match kind {
            0 => {
                // Rectangle: dashed marquee
                c.stroke_rect_dashed(RectF::new(cx - 8.0 * u, cy - 6.0 * u, 16.0 * u, 12.0 * u), col, pw, 2.2, 1.6);
            }
            1 => {
                // Window: frame with title bar
                c.stroke_rect(RectF::new(cx - 8.0 * u, cy - 6.5 * u, 16.0 * u, 13.0 * u), col, pw);
                c.fill_rect(RectF::new(cx - 8.0 * u, cy - 6.5 * u, 16.0 * u, 3.5 * u), col);
            }
            2 => {
                // Full screen: monitor
                c.stroke_rect(RectF::new(cx - 8.5 * u, cy - 7.0 * u, 17.0 * u, 11.0 * u), col, pw);
                c.line(cx, cy + 4.0 * u, cx, cy + 7.0 * u, col, pw, Cap::Round);
                c.line(cx - 4.0 * u, cy + 7.5 * u, cx + 4.0 * u, cy + 7.5 * u, col, pw, Cap::Round);
            }
            4 => {
                // Close
                c.line(cx - 5.5 * u, cy - 5.5 * u, cx + 5.5 * u, cy + 5.5 * u, col, pw, Cap::Round);
                c.line(cx + 5.5 * u, cy - 5.5 * u, cx - 5.5 * u, cy + 5.5 * u, col, pw, Cap::Round);
            }
            _ => {}
        }
    }
}

impl win::Handler for Overlay {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                self.init_dpi(hwnd);
                win::set_timer(hwnd, TIMER_IDLE, 5000);
                Some(LRESULT(0))
            }
            WM_DPICHANGED => Some(LRESULT(0)), // Never resize when spanning monitors with different DPI.
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => win::paint(hwnd, |c| self.render(c)),
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    unsafe {
                        let cur = if self.hover_btn >= 0 { IDC_HAND } else { IDC_CROSS };
                        SetCursor(LoadCursorW(None, cur).ok());
                    }
                    Some(LRESULT(1))
                } else {
                    None
                }
            }
            WM_KEYDOWN => {
                if wp.0 == VK_ESCAPE.0 as usize {
                    self.do_cancel(hwnd);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_RBUTTONDOWN => {
                self.last_activity = Instant::now();
                self.do_cancel(hwnd);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                self.last_activity = Instant::now();
                let (x, y) = win::mouse_pos(lp);
                if let Some(hit) = self.hit_button(x, y) {
                    self.press_button(hwnd, hit, (x, y));
                    return Some(LRESULT(0));
                }
                if self.bar.contains(x, y) {
                    return Some(LRESULT(0));
                }
                if self.mode == SnipMode::Rectangle {
                    self.dragging = true;
                    self.start = (x, y);
                    self.sel = Rect::default();
                    if self.visible {
                        unsafe {
                            SetCapture(hwnd);
                        }
                    }
                }
                win::invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                self.last_activity = Instant::now();
                let p = self.clamp(win::mouse_pos(lp));
                if self.dragging && self.mode == SnipMode::Rectangle {
                    self.sel = Rect::from_ltrb(
                        self.start.0.min(p.0),
                        self.start.1.min(p.1),
                        self.start.0.max(p.0) + 1,
                        self.start.1.max(p.1) + 1,
                    );
                }
                self.mouse = p;
                self.update_hover(p);
                win::invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                self.last_activity = Instant::now();
                let (x, y) = win::mouse_pos(lp);
                if self.dragging {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                if self.mode == SnipMode::Rectangle && self.dragging {
                    self.dragging = false;
                    if self.sel.w >= 3 && self.sel.h >= 3 {
                        let img = self.crop(self.sel);
                        self.finish(hwnd, img, self.sel);
                        return Some(LRESULT(0));
                    }
                    self.sel = Rect::default();
                } else if self.mode == SnipMode::Window && !self.bar.contains(x, y) && !self.hover_win.is_empty() {
                    let client = Rect::new(0, 0, self.bounds.w, self.bounds.h);
                    let r = self.hover_win.intersect(&client);
                    if r.w > 0 && r.h > 0 {
                        let img = self.crop(r);
                        self.finish(hwnd, img, r);
                        return Some(LRESULT(0));
                    }
                }
                win::invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                if wp.0 == TIMER_IDLE && self.last_activity.elapsed() > Duration::from_secs(120) {
                    self.do_cancel(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_APP_CANCEL => {
                self.do_cancel(hwnd);
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                win::destroy(hwnd);
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                win::kill_timer(hwnd, TIMER_IDLE);
                if self.dragging {
                    self.dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                self.post_closed_once();
                None
            }
            _ => None,
        }
    }
}

fn size_text(r: Rect) -> String {
    format!("{} \u{00D7} {}", r.w, r.h)
}

fn make_dimmed_bitmap(shot: &Image) -> Bitmap {
    let mut dim = shot.clone();
    let keep = 255u32 - theme::DIM_ALPHA as u32;
    for px in dim.px.chunks_exact_mut(4) {
        px[0] = ((px[0] as u32 * keep + 127) / 255) as u8;
        px[1] = ((px[1] as u32 * keep + 127) / 255) as u8;
        px[2] = ((px[2] as u32 * keep + 127) / 255) as u8;
        px[3] = 255;
    }
    Bitmap::from_image(&dim)
}

fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn monitor_rect(pt: (i32, i32)) -> Option<Rect> {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: pt.0, y: pt.1 }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            Some(Rect::from_win(&mi.rcMonitor))
        } else {
            None
        }
    }
}

pub(crate) fn create(shot: Image, bounds: Rect, windows: Vec<(HWND, Rect)>, mode: SnipMode, visible: bool) -> HWND {
    let state = Overlay::new(shot, bounds, windows, mode, visible);
    let hwnd = win::create(
        win::Create {
            class: "SnipPro.Overlay",
            title: "Snip Pro",
            style: WS_POPUP,
            ex_style: WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            rect: Some((bounds.x, bounds.y, bounds.w, bounds.h)),
            owner: None,
        },
        Box::new(state),
    );
    if !win::is_window(hwnd) {
        return HWND::default();
    }
    if visible {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                bounds.x,
                bounds.y,
                bounds.w,
                bounds.h,
                SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd);
        }
        let c = cursor_pos();
        let client = (c.0 - bounds.x, c.1 - bounds.y);
        win::with::<Overlay, _>(hwnd, |ov| ov.update_hover(client));
        win::invalidate(hwnd);
    }
    hwnd
}

/// Show the overlay. Returns its window.
pub fn show(shot: Image, bounds: Rect, windows: Vec<(HWND, Rect)>, mode: SnipMode) -> HWND {
    create(shot, bounds, windows, mode, true)
}

/// Close without snipping (Esc from the hook).
pub fn cancel(overlay: HWND) {
    if win::is_window(overlay) {
        win::send(overlay, WM_APP_CANCEL, 0, 0);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One lock for every test that touches the global settings or app queue.
    pub(crate) use crate::mainwin::APP_TEST_LOCK as QUEUE_LOCK;

    fn picture(w: u32, h: u32) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(x, y, [((x + y) * 3) as u8, (y * 5) as u8, (x * 7) as u8, 255]);
            }
        }
        img
    }

    fn move_to(hwnd: HWND, x: i32, y: i32, left_down: bool) {
        let wp = if left_down { 1 } else { 0 };
        win::send(hwnd, WM_MOUSEMOVE, wp, win::make_lparam(x, y));
    }

    fn click(hwnd: HWND, x: i32, y: i32) {
        move_to(hwnd, x, y, false);
        win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(x, y));
        win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(x, y));
        win::pump();
    }

    fn drag(hwnd: HWND, from: (i32, i32), to: (i32, i32), steps: i32) {
        move_to(hwnd, from.0, from.1, false);
        win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(from.0, from.1));
        for i in 1..=steps {
            let x = from.0 + (to.0 - from.0) * i / steps;
            let y = from.1 + (to.1 - from.1) * i / steps;
            move_to(hwnd, x, y, true);
        }
        if win::is_window(hwnd) {
            win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(to.0, to.1));
        }
        win::pump();
    }

    #[test]
    fn dragging_a_rectangle_returns_exactly_those_pixels() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let expected = picture(800, 600);
        let cmds = win::test_thread(move || {
            let hwnd = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            assert!(!win::is_visible(hwnd));
            drag(hwnd, (100, 200), (300, 350), 3);
            if win::is_window(hwnd) {
                win::destroy(hwnd);
            }
            app::drain()
        });
        assert!(matches!(cmds.last(), Some(Command::OverlayClosed)), "cmds={cmds:?}");
        let snip = cmds.into_iter().find_map(|c| match c {
            Command::SnipDone { image, screen } => Some((image, screen)),
            _ => None,
        });
        let (img, screen) = snip.expect("expected SnipDone");
        assert_eq!((img.w, img.h), (201, 151));
        assert_eq!(screen, Rect::new(100, 200, 201, 151));
        for &(x, y) in &[(0, 0), (200, 150), (57, 93)] {
            assert_eq!(img.get(x, y), expected.get(100 + x, 200 + y));
        }
    }

    #[test]
    fn a_click_without_a_drag_does_not_snip() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let cmds = win::test_thread(|| {
            let hwnd = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            click(hwnd, 400, 300);
            assert!(win::is_window(hwnd));
            win::destroy(hwnd);
            app::drain()
        });
        assert!(!cmds.iter().any(|c| matches!(c, Command::SnipDone { .. })));
        assert_eq!(cmds.iter().filter(|c| matches!(c, Command::OverlayClosed)).count(), 1);
    }

    #[test]
    fn right_click_cancels() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let cmds = win::test_thread(|| {
            let hwnd = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            win::send(hwnd, WM_RBUTTONDOWN, 2, win::make_lparam(400, 300));
            win::send(hwnd, WM_RBUTTONUP, 0, win::make_lparam(400, 300));
            win::pump();
            assert!(!win::is_window(hwnd));
            app::drain()
        });
        assert!(!cmds.iter().any(|c| matches!(c, Command::SnipDone { .. })));
        assert_eq!(cmds.iter().filter(|c| matches!(c, Command::OverlayClosed)).count(), 1);
    }

    #[test]
    fn esc_and_cancel_close_without_snipping() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let cmds = win::test_thread(|| {
            let hwnd = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            win::send(hwnd, WM_KEYDOWN, VK_ESCAPE.0 as usize, 0);
            win::pump();
            assert!(!win::is_window(hwnd));

            let hwnd2 = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            cancel(hwnd2);
            win::pump();
            assert!(!win::is_window(hwnd2));
            app::drain()
        });
        assert!(!cmds.iter().any(|c| matches!(c, Command::SnipDone { .. })));
        assert_eq!(cmds.iter().filter(|c| matches!(c, Command::OverlayClosed)).count(), 2);
    }

    #[test]
    fn full_screen_toolbar_button_snips_monitor() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let cmds = win::test_thread(|| {
            let hwnd = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            let btn = win::with::<Overlay, _>(hwnd, |ov| ov.btn[2].center()).unwrap();
            click(hwnd, btn.0, btn.1);
            if win::is_window(hwnd) {
                win::destroy(hwnd);
            }
            app::drain()
        });
        let snip = cmds.iter().find_map(|c| match c {
            Command::SnipDone { image, screen } => Some(((image.w, image.h), *screen)),
            _ => None,
        });
        assert_eq!(snip, Some(((800, 600), Rect::new(0, 0, 800, 600))));
        assert_eq!(cmds.iter().filter(|c| matches!(c, Command::OverlayClosed)).count(), 1);
    }

    #[test]
    fn window_mode_snips_the_window_under_the_cursor() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let win_rect = Rect::new(150, 160, 320, 240);
        let cmds = win::test_thread(move || {
            let hwnd = create(
                picture(800, 600),
                Rect::new(0, 0, 800, 600),
                vec![(HWND(1 as *mut _), win_rect)],
                SnipMode::Window,
                false,
            );
            click(hwnd, 300, 300);
            if win::is_window(hwnd) {
                win::destroy(hwnd);
            }
            app::drain()
        });
        let snip = cmds.into_iter().find_map(|c| match c {
            Command::SnipDone { image, screen } => Some((image, screen)),
            _ => None,
        });
        let (img, screen) = snip.expect("expected SnipDone");
        assert_eq!((img.w, img.h), (320, 240));
        assert_eq!(screen, win_rect);
    }

    #[test]
    fn screenshots_for_review() {
        let Ok(dir) = std::env::var("SNIPPRO_SHOTS") else {
            return;
        };
        if dir.is_empty() {
            return;
        }
        let dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let img = win::test_thread(|| {
            let hwnd = create(picture(800, 600), Rect::new(0, 0, 800, 600), Vec::new(), SnipMode::Rectangle, false);
            move_to(hwnd, 180, 140, false);
            win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(180, 140));
            move_to(hwnd, 580, 440, true);
            let out = gfx::render_offscreen(800, 600, |c| {
                win::with::<Overlay, _>(hwnd, |ov| ov.render(c));
            });
            win::destroy(hwnd);
            let _ = app::drain();
            out
        });
        img.save_png(&dir.join("overlay.png")).unwrap();
    }
}
