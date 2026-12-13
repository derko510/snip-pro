//! Markup editor window: toolbar, status bar, zoom/pan canvas, selection handles,
//! in-place text editing, save/copy, and Win32 message handling.

use super::icons;
use super::model::{
    font_line_height, measure_text_line, EditorDoc, Mark, MarkKind, Tool, HIGHLIGHT_WIDTHS,
    PEN_WIDTHS, SWATCHES, TEXT_SIZES, TOOLS,
};
use crate::gfx::{self, Bitmap, Canvas, Color, Font, Interp, Rect, RectF};
use crate::image::Image;
use crate::{logf, output, settings, theme, win};
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, STATFLAG_NONAME, STATSTG};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ADD,
    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU,
    VK_NUMPAD0, VK_NUMPAD1, VK_OEM_MINUS, VK_OEM_PLUS, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_SUBTRACT, VK_UP,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileSaveDialog, IFileSaveDialog, SHCreateItemFromParsingName, IShellItem, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_FLASH: usize = 1;
const TIMER_CARET: usize = 2;
const TIMER_REFINE: usize = 3;

const WM_MOUSEHWHEEL_: u32 = 0x020E;

const ZOOM_STEPS: [f32; 16] = [
    0.1, 0.125, 0.25, 0.333, 0.5, 0.667, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0,
];
const MAX_ZOOM: f32 = 8.0;

#[derive(Clone, Debug)]
struct Btn {
    id: String,
    label: String,
    key: String,
    rect: Rect,
}

#[derive(Clone, Debug)]
pub(crate) struct TextEdit {
    pub editing_id: Option<u64>,
    pub at: (f32, f32),
    pub size: f32,
    pub color: Color,
    pub text: String,
    pub cursor: usize,
    pub anchor: usize,
    pub caret_on: bool,
    pub ignore_char: Option<u32>,
    pub pending_surrogate: Option<u16>,
}

impl TextEdit {
    fn new(at: (f32, f32), size: f32, color: Color, editing: Option<(u64, &str)>) -> Self {
        let (editing_id, text) = match editing {
            Some((id, s)) => (Some(id), s.replace("\r\n", "\n")),
            None => (None, String::new()),
        };
        let len = text.len();
        TextEdit {
            editing_id,
            at,
            size,
            color,
            text,
            cursor: len,
            anchor: len,
            caret_on: true,
            ignore_char: None,
            pending_surrogate: None,
        }
    }

    fn sel_range(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    fn has_sel(&self) -> bool {
        self.cursor != self.anchor
    }

    fn delete_sel(&mut self) -> bool {
        if !self.has_sel() {
            return false;
        }
        let (a, b) = self.sel_range();
        self.text.drain(a..b);
        self.cursor = a;
        self.anchor = a;
        true
    }

    fn insert_str(&mut self, s: &str) {
        self.delete_sel();
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.anchor = self.cursor;
    }

    fn prev_char(&self, idx: usize) -> usize {
        self.text[..idx]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char(&self, idx: usize) -> usize {
        self.text[idx..]
            .chars()
            .next()
            .map(|c| idx + c.len_utf8())
            .unwrap_or(self.text.len())
    }

    fn line_bounds(&self, idx: usize) -> (usize, usize) {
        let start = self.text[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = self.text[idx..]
            .find('\n')
            .map(|i| idx + i)
            .unwrap_or(self.text.len());
        (start, end)
    }

    fn move_to(&mut self, pos: usize, shift: bool) {
        self.cursor = pos.min(self.text.len());
        if !shift {
            self.anchor = self.cursor;
        }
    }

    fn move_vertical(&mut self, dir: i32, shift: bool) {
        let (ls, le) = self.line_bounds(self.cursor);
        let col = self.text[ls..self.cursor].chars().count();
        if dir < 0 {
            if ls == 0 {
                return;
            }
            let (ps, pe) = self.line_bounds(ls - 1);
            let target = nth_char_offset(&self.text[ps..pe], col);
            self.move_to(ps + target, shift);
        } else {
            if le >= self.text.len() {
                return;
            }
            let ns = le + 1;
            let (_, ne) = self.line_bounds(ns);
            let target = nth_char_offset(&self.text[ns..ne], col);
            self.move_to(ns + target, shift);
        }
    }
}

fn nth_char_offset(line: &str, col: usize) -> usize {
    line.char_indices()
        .nth(col)
        .map(|(i, _)| i)
        .unwrap_or(line.len())
}

pub(crate) struct EditorState {
    pub doc: EditorDoc,
    pub path: Option<PathBuf>,
    pub visible: bool,

    pub tool: Tool,
    pub color: Color,
    pub size: usize,

    // layout
    pub scale: f32,
    buttons: Vec<Btn>,
    pub toolbar: Rect,
    pub status: Rect,
    pub canvas: Rect,
    pub view: Rect,
    pub zoom: f32,
    pub fit: bool,
    pub origin: (i32, i32),

    // cached layers
    base_layer: Option<Bitmap>,
    cache: Option<Bitmap>,
    draft: bool,
    base_is_draft: bool,

    hover: Option<String>,
    flash: String,
    ui_font: Font,
    ui_strong: Font,
    tracking_mouse: bool,
    current_cursor: PCWSTR,

    // interaction
    live: Option<Mark>,
    drawing: bool,
    erased_this_drag: bool,
    down_img: (f32, f32),
    crop_drag: Option<RectF>,
    pub(crate) text_edit: Option<TextEdit>,

    // selection
    pub sel: Option<u64>,
    lifted: Option<u64>,
    edit_orig: Option<Mark>,
    edit_copy: Option<Mark>,
    handle: i32, // -1 = move
    sel_dragging: bool,
    down_screen: (i32, i32),

    // panning
    space_down: bool,
    panning: bool,
    pan_start: (i32, i32),
    pan_origin: (i32, i32),
}

impl EditorState {
    pub fn new(img: Image, path: Option<PathBuf>, visible: bool) -> Self {
        EditorState {
            doc: EditorDoc::new(img),
            path,
            visible,
            tool: Tool::Pen,
            color: SWATCHES[1],
            size: 1,
            scale: 1.0,
            buttons: Vec::new(),
            toolbar: Rect::default(),
            status: Rect::default(),
            canvas: Rect::default(),
            view: Rect::default(),
            zoom: 1.0,
            fit: true,
            origin: (0, 0),
            base_layer: None,
            cache: None,
            draft: false,
            base_is_draft: false,
            hover: None,
            flash: String::new(),
            ui_font: Font::new(false, 13.0),
            ui_strong: Font::new(true, 13.0),
            tracking_mouse: false,
            current_cursor: IDC_ARROW,
            live: None,
            drawing: false,
            erased_this_drag: false,
            down_img: (0.0, 0.0),
            crop_drag: None,
            text_edit: None,
            sel: None,
            lifted: None,
            edit_orig: None,
            edit_copy: None,
            handle: -1,
            sel_dragging: false,
            down_screen: (0, 0),
            space_down: false,
            panning: false,
            pan_start: (0, 0),
            pan_origin: (0, 0),
        }
    }

    fn r(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    fn rf(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn update_scale(&mut self, hwnd: HWND) {
        self.scale = win::scale(hwnd);
        self.ui_font = Font::new(false, 13.0 * self.scale);
        self.ui_strong = Font::new(true, 13.0 * self.scale);
    }

    // ---------------------------------------------------------------- layout

    pub fn relayout(&mut self, hwnd: HWND) {
        let (cw, ch) = win::client_size(hwnd);
        if cw <= 0 || ch <= 0 {
            return;
        }
        self.toolbar = Rect::new(0, 0, cw, self.r(56.0));
        self.status = Rect::new(0, ch - self.r(28.0), cw, self.r(28.0));
        self.canvas = Rect::from_ltrb(0, self.toolbar.bottom(), cw, self.status.y);
        self.buttons.clear();

        let b = self.r(38.0);
        let gap = self.r(2.0);
        let y = (self.toolbar.h - b) / 2;
        let mut x = self.r(12.0);
        for &(tool, id, label, key) in &TOOLS {
            if tool == Tool::Pen || tool == Tool::Crop {
                x += self.r(14.0);
            }
            self.buttons.push(Btn {
                id: id.into(),
                label: label.into(),
                key: key.into(),
                rect: Rect::new(x, y, b, b),
            });
            x += b + gap;
        }

        x += self.r(18.0);
        let sw = self.r(22.0);
        let sy = (self.toolbar.h - sw) / 2;
        for i in 0..SWATCHES.len() {
            self.buttons.push(Btn {
                id: format!("color{i}"),
                label: color_name(i).into(),
                key: (i + 1).to_string(),
                rect: Rect::new(x, sy, sw, sw),
            });
            x += sw + self.r(8.0);
        }

        x += self.r(12.0);
        let sizes = ["Thin", "Medium", "Thick"];
        for (i, label) in sizes.iter().enumerate() {
            self.buttons.push(Btn {
                id: format!("size{i}"),
                label: format!("{label} stroke"),
                key: String::new(),
                rect: Rect::new(x, y, self.r(30.0), b),
            });
            x += self.r(30.0);
        }

        let mut rx = cw - self.r(12.0);
        let actions = [
            ("save", "Save", "Ctrl+S"),
            ("copy", "Copy", "Ctrl+C"),
            ("", "", ""),
            ("redo", "Redo", "Ctrl+Y"),
            ("undo", "Undo", "Ctrl+Z"),
        ];
        for &(id, label, key) in &actions {
            if id.is_empty() {
                rx -= self.r(12.0);
                continue;
            }
            rx -= b;
            self.buttons.push(Btn {
                id: id.into(),
                label: label.into(),
                key: key.into(),
                rect: Rect::new(rx, y, b, b),
            });
            rx -= gap;
        }

        self.layout_view(hwnd);
    }

    #[cfg(test)]
    pub fn btn_center(&self, id: &str) -> Option<(i32, i32)> {
        self.buttons
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.rect.center())
    }

    // ---------------------------------------------------------------- zoom and pan

    fn fit_zoom(&self) -> f32 {
        let avail = self.canvas.inflate(-self.r(24.0), -self.r(24.0));
        if avail.w <= 0 || avail.h <= 0 || self.doc.crop.w <= 0 || self.doc.crop.h <= 0 {
            return 0.01;
        }
        let z = (avail.w as f32 / self.doc.crop.w as f32)
            .min(avail.h as f32 / self.doc.crop.h as f32)
            .min(1.0);
        if z <= 0.0 { 0.01 } else { z }
    }

    fn view_size(&self, z: f32) -> (i32, i32) {
        (
            ((self.doc.crop.w as f32 * z).round() as i32).max(1),
            ((self.doc.crop.h as f32 * z).round() as i32).max(1),
        )
    }

    fn set_zoom_value(&mut self, z: f32) {
        if (z - self.zoom).abs() > 1e-6 && (z < 1.0 || self.zoom < 1.0) {
            self.invalidate_base();
        }
        self.zoom = z;
    }

    fn layout_view(&mut self, hwnd: HWND) {
        if self.canvas.w <= 0 || self.canvas.h <= 0 {
            return;
        }
        if self.fit {
            self.set_zoom_value(self.fit_zoom());
        }
        let (vw, vh) = self.view_size(self.zoom);
        self.view = Rect::new(self.origin.0, self.origin.1, vw, vh);
        self.clamp_origin();
        win::invalidate(hwnd);
    }

    fn clamp_origin(&mut self) {
        let m = self.r(24.0);
        let mut x = self.view.x;
        let mut y = self.view.y;
        x = if self.view.w <= self.canvas.w - 2 * m {
            self.canvas.x + (self.canvas.w - self.view.w) / 2
        } else {
            x.clamp(self.canvas.right() - m - self.view.w, self.canvas.x + m)
        };
        y = if self.view.h <= self.canvas.h - 2 * m {
            self.canvas.y + (self.canvas.h - self.view.h) / 2
        } else {
            y.clamp(self.canvas.bottom() - m - self.view.h, self.canvas.y + m)
        };
        self.origin = (x, y);
        self.view.x = x;
        self.view.y = y;
    }

    fn canvas_center(&self) -> (i32, i32) {
        (
            self.canvas.x + self.canvas.w / 2,
            self.canvas.y + self.canvas.h / 2,
        )
    }

    pub fn zoom_at(&mut self, hwnd: HWND, z: f32, anchor: (i32, i32)) {
        let z = z.clamp(0.1_f32.min(self.fit_zoom()), MAX_ZOOM);
        let ip = self.to_image(anchor);
        self.fit = false;
        if z < 1.0 {
            self.draft = true;
        }
        self.set_zoom_value(z);
        let (vw, vh) = self.view_size(z);
        self.view = Rect::new(
            (anchor.0 as f32 - (ip.0 - self.doc.crop.x as f32) * z).round() as i32,
            (anchor.1 as f32 - (ip.1 - self.doc.crop.y as f32) * z).round() as i32,
            vw,
            vh,
        );
        self.clamp_origin();
        win::invalidate(hwnd);
    }

    fn zoom_step(&mut self, hwnd: HWND, dir: i32) {
        let z = self.zoom;
        let next = if dir > 0 {
            ZOOM_STEPS
                .iter()
                .copied()
                .find(|&s| s > z * 1.01)
                .unwrap_or(MAX_ZOOM)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .copied()
                .find(|&s| s < z * 0.99)
                .unwrap_or_else(|| 0.1_f32.min(self.fit_zoom()))
        };
        let center = self.canvas_center();
        self.zoom_at(hwnd, next, center);
    }

    fn fit_to_window(&mut self, hwnd: HWND) {
        self.fit = true;
        self.layout_view(hwnd);
    }

    fn toggle_zoom(&mut self, hwnd: HWND) {
        if self.fit || (self.zoom - 1.0).abs() > 1e-4 {
            let center = self.canvas_center();
            self.zoom_at(hwnd, 1.0, center);
        } else {
            self.fit_to_window(hwnd);
        }
    }

    fn scroll_by(&mut self, hwnd: HWND, dx: i32, dy: i32) {
        self.view.x += dx;
        self.view.y += dy;
        self.clamp_origin();
        win::invalidate(hwnd);
    }

    // ---------------------------------------------------------------- coordinates

    pub fn to_image(&self, p: (i32, i32)) -> (f32, f32) {
        (
            (p.0 - self.view.x) as f32 / self.zoom + self.doc.crop.x as f32,
            (p.1 - self.view.y) as f32 / self.zoom + self.doc.crop.y as f32,
        )
    }

    pub fn to_screen_f(&self, p: (f32, f32)) -> (f32, f32) {
        (
            self.view.x as f32 + (p.0 - self.doc.crop.x as f32) * self.zoom,
            self.view.y as f32 + (p.1 - self.doc.crop.y as f32) * self.zoom,
        )
    }

    fn to_screen_rectf(&self, r: RectF) -> RectF {
        RectF::new(
            self.view.x as f32 + (r.x - self.doc.crop.x as f32) * self.zoom,
            self.view.y as f32 + (r.y - self.doc.crop.y as f32) * self.zoom,
            r.w * self.zoom,
            r.h * self.zoom,
        )
    }

    fn to_screen_rect(&self, r: RectF) -> Rect {
        let rf = self.to_screen_rectf(r);
        let l = rf.x.round() as i32;
        let t = rf.y.round() as i32;
        let ri = rf.right().round() as i32;
        let b = rf.bottom().round() as i32;
        Rect::from_ltrb(l, t, ri, b)
    }

    fn stroke_width(&self) -> f32 {
        if self.tool == Tool::Highlighter {
            HIGHLIGHT_WIDTHS[self.size]
        } else {
            PEN_WIDTHS[self.size]
        }
    }

    fn text_size(&self) -> f32 {
        TEXT_SIZES[self.size]
    }

    // ---------------------------------------------------------------- caching & rendering

    fn invalidate_cache(&mut self) {
        self.cache = None;
    }

    fn invalidate_base(&mut self) {
        self.base_layer = None;
        self.invalidate_cache();
    }

    fn ensure_base_layer(&mut self, hwnd: Option<HWND>) -> &Bitmap {
        if self.base_layer.is_none() {
            let scaled = self.zoom < 1.0;
            let (w, h) = if scaled {
                self.view_size(self.zoom)
            } else {
                (self.doc.crop.w.max(1), self.doc.crop.h.max(1))
            };
            let mut bmp = Bitmap::from_image(&Image::new(w as u32, h as u32));
            let base_is_draft = scaled && self.draft;
            self.base_is_draft = base_is_draft;
            self.draft = false;
            {
                let mut c = bmp.canvas();
                c.set_copy_mode(true);
                let interp = if !scaled || base_is_draft {
                    Interp::Nearest
                } else {
                    Interp::Bicubic
                };
                c.draw_bitmap(
                    &self.doc.base_bmp,
                    RectF::new(0.0, 0.0, w as f32, h as f32),
                    Some(self.doc.crop.f()),
                    interp,
                );
            }
            if base_is_draft {
                if let Some(hw) = hwnd {
                    win::kill_timer(hw, TIMER_REFINE);
                    win::set_timer(hw, TIMER_REFINE, 180);
                }
            }
            self.base_layer = Some(bmp);
        }
        self.base_layer.as_ref().unwrap()
    }

    fn ensure_cache(&mut self, hwnd: Option<HWND>) -> &Bitmap {
        if self.cache.is_none() {
            let _ = self.ensure_base_layer(hwnd);
            let layer = self.base_layer.as_ref().unwrap();
            let lw = layer.w;
            let lh = layer.h;
            let z = if self.zoom < 1.0 { self.zoom } else { 1.0 };
            let mut bmp = Bitmap::from_image(&Image::new(lw, lh));
            {
                let mut c = bmp.canvas();
                c.set_copy_mode(true);
                c.draw_bitmap(
                    layer,
                    RectF::new(0.0, 0.0, lw as f32, lh as f32),
                    None,
                    Interp::Nearest,
                );
                c.set_copy_mode(false);
                c.scale(z, z);
                c.translate(-self.doc.crop.x as f32, -self.doc.crop.y as f32);
                for m in &self.doc.marks {
                    if self.lifted != Some(m.id) {
                        m.draw(&mut c);
                    }
                }
            }
            self.cache = Some(bmp);
        }
        self.cache.as_ref().unwrap()
    }

    fn apply_image_transform(&self, c: &mut Canvas) {
        c.translate(self.view.x as f32, self.view.y as f32);
        c.scale(self.zoom, self.zoom);
        c.translate(-self.doc.crop.x as f32, -self.doc.crop.y as f32);
    }

    pub fn render_to_canvas(&mut self, c: &mut Canvas, hwnd: Option<HWND>) {
        c.clear(theme::EDITOR_BG);

        if self.view.w > 0 && self.view.h > 0 {
            c.push_clip(self.canvas);

            let vis = self.view.intersect(&self.canvas);
            if !vis.is_empty() {
                let cs = if self.zoom < 1.0 { 1.0 } else { self.zoom };
                let view = self.view;
                let bmp = self.ensure_cache(hwnd);
                let bw = bmp.w as i32;
                let bh = bmp.h as i32;
                let x0 = (((vis.x - view.x) as f32 / cs).floor() as i32).clamp(0, bw);
                let x1 = (((vis.right() - view.x) as f32 / cs).ceil() as i32).clamp(0, bw);
                let y0 = (((vis.y - view.y) as f32 / cs).floor() as i32).clamp(0, bh);
                let y1 = (((vis.bottom() - view.y) as f32 / cs).ceil() as i32).clamp(0, bh);
                if x1 > x0 && y1 > y0 {
                    c.draw_bitmap(
                        bmp,
                        RectF::new(
                            view.x as f32 + x0 as f32 * cs,
                            view.y as f32 + y0 as f32 * cs,
                            (x1 - x0) as f32 * cs,
                            (y1 - y0) as f32 * cs,
                        ),
                        Some(RectF::new(
                            x0 as f32,
                            y0 as f32,
                            (x1 - x0) as f32,
                            (y1 - y0) as f32,
                        )),
                        Interp::Nearest,
                    );
                }
            }

            c.stroke_rect(
                RectF::new(
                    self.view.x as f32 - 0.5,
                    self.view.y as f32 - 0.5,
                    self.view.w as f32 + 1.0,
                    self.view.h as f32 + 1.0,
                ),
                theme::EDGE,
                1.0,
            );

            c.push_clip(self.view);
            self.apply_image_transform(c);
            if let Some(ref ec) = self.edit_copy {
                ec.draw(c);
            }
            if let Some(ref lv) = self.live {
                lv.draw(c);
            }
            c.pop_clip();

            if self.tool == Tool::Select && self.text_edit.is_none() {
                let selected = self
                    .edit_copy
                    .clone()
                    .or_else(|| self.sel.and_then(|id| self.doc.find_mark(id).cloned()));
                if let Some(m) = selected {
                    self.draw_selection(c, &m);
                }
            }

            if self.text_edit.is_some() {
                self.draw_text_editing(c);
            }

            if self.tool == Tool::Crop && self.drawing {
                if let Some(cd) = self.crop_drag {
                    if cd.w > 0.0 {
                        let r = self.to_screen_rect(cd);
                        let dim = Color::rgba(0, 0, 0, 150);
                        let v = self.view;
                        let ri = r.intersect(&v);
                        if ri.is_empty() {
                            c.fill_rect(v.f(), dim);
                        } else {
                            if ri.y > v.y {
                                c.fill_rect(
                                    Rect::from_ltrb(v.x, v.y, v.right(), ri.y).f(),
                                    dim,
                                );
                            }
                            if ri.bottom() < v.bottom() {
                                c.fill_rect(
                                    Rect::from_ltrb(v.x, ri.bottom(), v.right(), v.bottom()).f(),
                                    dim,
                                );
                            }
                            if ri.x > v.x {
                                c.fill_rect(
                                    Rect::from_ltrb(v.x, ri.y, ri.x, ri.bottom()).f(),
                                    dim,
                                );
                            }
                            if ri.right() < v.right() {
                                c.fill_rect(
                                    Rect::from_ltrb(ri.right(), ri.y, v.right(), ri.bottom()).f(),
                                    dim,
                                );
                            }
                        }
                        c.stroke_rect(r.f(), theme::SIGNAL, self.rf(1.5).max(1.0));
                    }
                }
            }

            c.pop_clip();
        }

        self.draw_toolbar(c);
        self.draw_status(c);
    }

    fn draw_selection(&self, c: &mut Canvas, m: &Mark) {
        let r = self.sel_rect(m);
        c.stroke_rect(r, Color::rgba(0, 0, 0, 60), self.rf(3.0).max(3.0));
        c.stroke_rect_dashed(r, theme::SIGNAL, self.rf(1.25).max(1.0), 4.0, 3.0);

        let hs = self.rf(9.0);
        let rim_w = self.rf(1.6).max(1.5);
        for (id, pt) in self.handles_for(m) {
            let hr = RectF::new(pt.0 - hs / 2.0, pt.1 - hs / 2.0, hs, hs);
            if id >= 100 {
                c.fill_ellipse(hr, theme::TEXT);
                c.stroke_ellipse(hr, theme::SIGNAL, rim_w);
            } else {
                c.fill_round(hr, self.rf(2.0), theme::TEXT);
                c.stroke_round(hr, self.rf(2.0), theme::SIGNAL, rim_w);
            }
        }
    }

    fn draw_toolbar(&self, c: &mut Canvas) {
        c.fill_rect(self.toolbar.f(), theme::SURFACE);
        c.line(
            0.0,
            self.toolbar.bottom() as f32 - 0.5,
            self.toolbar.w as f32,
            self.toolbar.bottom() as f32 - 0.5,
            theme::EDGE,
            1.0,
            crate::gfx::Cap::Flat,
        );

        for b in &self.buttons {
            let hover = self.hover.as_deref() == Some(b.id.as_str());
            if let Some(rest) = b.id.strip_prefix("color") {
                if let Ok(i) = rest.parse::<usize>() {
                    let sw = SWATCHES[i];
                    let sel = sw == self.color;
                    let rf = b.rect.f();
                    if sel || hover {
                        let pad = self.rf(3.0);
                        c.stroke_ellipse(
                            RectF::new(rf.x - pad, rf.y - pad, rf.w + 2.0 * pad, rf.h + 2.0 * pad),
                            if sel { theme::TEXT } else { theme::TEXT_DIM },
                            self.rf(1.5).max(1.5),
                        );
                    }
                    c.fill_ellipse(rf, sw);
                    if sw == Color::rgb(0, 0, 0) {
                        c.stroke_ellipse(rf, theme::EDGE, 1.0);
                    }
                    continue;
                }
            }

            if let Some(rest) = b.id.strip_prefix("size") {
                if let Ok(i) = rest.parse::<usize>() {
                    let sel = i == self.size;
                    if hover || sel {
                        c.fill_round(
                            b.rect.f(),
                            self.rf(7.0),
                            if sel {
                                theme::SURFACE_ACTIVE
                            } else {
                                theme::SURFACE_HOVER
                            },
                        );
                    }
                    let d = [4.0, 7.0, 11.0][i] * self.scale;
                    c.fill_ellipse(
                        RectF::new(
                            b.rect.x as f32 + (b.rect.w as f32 - d) / 2.0,
                            b.rect.y as f32 + (b.rect.h as f32 - d) / 2.0,
                            d,
                            d,
                        ),
                        if sel { theme::SIGNAL } else { theme::TEXT },
                    );
                    continue;
                }
            }

            let active = TOOLS.iter().any(|&(t, id, _, _)| id == b.id && t == self.tool);
            let disabled = (b.id == "undo" && self.doc.undo.is_empty())
                || (b.id == "redo" && self.doc.redo.is_empty());
            if (hover && !disabled) || active {
                c.fill_round(
                    b.rect.f(),
                    self.rf(8.0),
                    if active {
                        theme::SURFACE_ACTIVE
                    } else {
                        theme::SURFACE_HOVER
                    },
                );
            }
            if active {
                let rf = b.rect.f();
                c.fill_round(
                    RectF::new(
                        rf.x + rf.w * 0.3,
                        rf.bottom() - self.rf(3.0),
                        rf.w * 0.4,
                        self.rf(3.0),
                    ),
                    self.rf(1.5),
                    theme::SIGNAL,
                );
            }
            let ink = if disabled {
                Color::rgb(0x4A, 0x4A, 0x4E)
            } else if active {
                theme::SIGNAL
            } else {
                theme::TEXT
            };
            let swatch = if b.id == "pen" || b.id == "hl" {
                Some(self.color)
            } else {
                None
            };
            icons::draw_icon(c, &b.id, b.rect, ink, self.scale, swatch);
        }

        let rect_of = |id: &str| {
            self.buttons
                .iter()
                .find(|b| b.id == id)
                .map(|b| b.rect)
                .unwrap_or_default()
        };
        let select = rect_of("select");
        let pen = rect_of("pen");
        let eraser = rect_of("eraser");
        let crop = rect_of("crop");
        let first_color = rect_of("color0");
        let last_color = rect_of(&format!("color{}", SWATCHES.len() - 1));
        let first_size = rect_of("size0");
        let redo = rect_of("redo");
        let copy = rect_of("copy");
        let top = (self.toolbar.y + self.r(16.0)) as f32;
        let bot = (self.toolbar.bottom() - self.r(16.0)) as f32;
        for sx in [
            (select.right() + pen.x) / 2,
            (eraser.right() + crop.x) / 2,
            (crop.right() + first_color.x) / 2,
            (last_color.right() + first_size.x) / 2,
            (redo.right() + copy.x) / 2,
        ] {
            c.line(
                sx as f32 + 0.5,
                top,
                sx as f32 + 0.5,
                bot,
                theme::EDGE,
                1.0,
                crate::gfx::Cap::Flat,
            );
        }
    }

    fn zoom_text(&self) -> String {
        let pct = (self.zoom * 100.0).round() as i32;
        if self.fit {
            format!("Fit  {pct}%")
        } else {
            format!("{pct}%")
        }
    }

    fn zoom_chip_rect(&self) -> Rect {
        let zt = self.zoom_text();
        let (tw, _) = gfx::measure(&zt, &self.ui_font);
        let w = tw + self.r(16.0);
        Rect::new(
            self.status.right() - self.r(6.0) - w,
            self.status.y + self.r(4.0),
            w,
            self.status.h - self.r(7.0),
        )
    }

    fn draw_status(&self, c: &mut Canvas) {
        c.fill_rect(self.status.f(), theme::SURFACE);
        c.line(
            0.0,
            self.status.y as f32 + 0.5,
            self.status.w as f32,
            self.status.y as f32 + 0.5,
            theme::EDGE,
            1.0,
            crate::gfx::Cap::Flat,
        );

        let (left, left_color) = if !self.flash.is_empty() {
            (self.flash.clone(), theme::SIGNAL)
        } else if self.hover.as_deref() == Some("zoom") {
            let msg = if self.fit || (self.zoom - 1.0).abs() > 1e-4 {
                "Zoom to 100%   Ctrl+1"
            } else {
                "Fit to window   Ctrl+0"
            };
            (msg.to_string(), theme::TEXT)
        } else if let Some(hb) = self
            .hover
            .as_deref()
            .and_then(|id| self.buttons.iter().find(|b| b.id == id))
        {
            let msg = if !hb.key.is_empty() {
                format!("{}   {}", hb.label, hb.key)
            } else {
                hb.label.clone()
            };
            (msg, theme::TEXT)
        } else if self.space_down || self.panning {
            ("Drag to pan".to_string(), theme::TEXT_DIM)
        } else {
            let msg = match self.tool {
                Tool::Select => {
                    if self.sel.is_some() {
                        "Drag to move. Pull a handle to resize. Pick a colour or size to restyle. Delete removes it"
                    } else {
                        "Click a mark to select it. Double-click text to edit it"
                    }
                }
                Tool::Pen => "Draw freehand",
                Tool::Highlighter => "Drag over what matters",
                Tool::Arrow => "Drag to point at something",
                Tool::Box => "Drag to outline an area",
                Tool::Text => "Click where the text goes, or click existing text to edit it. Esc or click outside to finish",
                Tool::Eraser => "Click or drag over a mark to remove it",
                Tool::Crop => "Drag the area to keep",
            };
            (msg.to_string(), theme::TEXT_DIM)
        };

        let pad = self.r(12.0);
        let chip = self.zoom_chip_rect();
        c.text(
            &left,
            &self.ui_font,
            Rect::from_ltrb(pad, self.status.y, chip.x - self.r(150.0), self.status.bottom()),
            left_color,
            gfx::LEFT | gfx::VCENTER | gfx::END_ELLIPSIS,
        );

        let dims = format!("{} \u{00D7} {}", self.doc.crop.w, self.doc.crop.h);
        c.text(
            &dims,
            &self.ui_font,
            Rect::from_ltrb(
                chip.x - self.r(150.0),
                self.status.y,
                chip.x - self.r(4.0),
                self.status.bottom(),
            ),
            theme::TEXT_DIM,
            gfx::RIGHT | gfx::VCENTER,
        );

        let hover = self.hover.as_deref() == Some("zoom");
        if hover {
            c.fill_round(chip.f(), self.rf(5.0), theme::SURFACE_ACTIVE);
        }
        c.text(
            &self.zoom_text(),
            &self.ui_font,
            chip,
            if hover { theme::TEXT } else { theme::TEXT_DIM },
            gfx::CENTER | gfx::VCENTER,
        );
    }

    // ---------------------------------------------------------------- selection geometry

    fn sel_rect(&self, m: &Mark) -> RectF {
        let mut b = m.bounds();
        if !m.is_text() {
            let hw = m.width / 2.0;
            b = RectF::new(b.x - hw, b.y - hw, b.w + m.width, b.h + m.width);
        }
        let r = self.to_screen_rectf(b);
        let p = self.rf(5.0);
        RectF::new(r.x - p, r.y - p, r.w + 2.0 * p, r.h + 2.0 * p)
    }

    fn handles_for(&self, m: &Mark) -> Vec<(i32, (f32, f32))> {
        let mut list = Vec::new();
        if let MarkKind::Arrow { a, b } = m.kind {
            list.push((100, self.to_screen_f(a)));
            list.push((101, self.to_screen_f(b)));
            return list;
        }
        let r = self.sel_rect(m);
        let cx = r.x + r.w / 2.0;
        let cy = r.y + r.h / 2.0;
        let pos = [
            (r.x, r.y),
            (cx, r.y),
            (r.right(), r.y),
            (r.right(), cy),
            (r.right(), r.bottom()),
            (cx, r.bottom()),
            (r.x, r.bottom()),
            (r.x, cy),
        ];
        let ids: &[i32] = match &m.kind {
            MarkKind::Box { .. } => &[0, 1, 2, 3, 4, 5, 6, 7],
            MarkKind::Stroke { points, .. } if points.len() > 1 => &[0, 2, 4, 6],
            MarkKind::Text { .. } => &[4],
            _ => &[],
        };
        for &id in ids {
            list.push((id, pos[id as usize]));
        }
        list
    }

    fn hit_handle(&self, p: (i32, i32)) -> i32 {
        let Some(sel_id) = self.sel else {
            return -1;
        };
        let Some(m) = self.doc.find_mark(sel_id) else {
            return -1;
        };
        let tol = self.rf(7.0);
        for (id, pt) in self.handles_for(m) {
            if (pt.0 - p.0 as f32).abs() <= tol && (pt.1 - p.1 as f32).abs() <= tol {
                return id;
            }
        }
        -1
    }

    fn apply_edit(&mut self, p: (f32, f32)) {
        let Some(ref orig) = self.edit_orig else {
            return;
        };
        let dx = p.0 - self.down_img.0;
        let dy = p.1 - self.down_img.1;
        let mut m = orig.cloned_fresh();
        if self.handle < 0 {
            m.offset(dx, dy);
        } else {
            let h = self.handle;
            match (&mut m.kind, &orig.kind) {
                (MarkKind::Box { rect }, MarkKind::Box { rect: r0 }) => {
                    let mut l = r0.x;
                    let mut t = r0.y;
                    let mut r = r0.right();
                    let mut bt = r0.bottom();
                    if matches!(h, 0 | 6 | 7) {
                        l += dx;
                    }
                    if matches!(h, 2..=4) {
                        r += dx;
                    }
                    if matches!(h, 0..=2) {
                        t += dy;
                    }
                    if matches!(h, 4..=6) {
                        bt += dy;
                    }
                    *rect = RectF::new(l.min(r), t.min(bt), (l - r).abs(), (t - bt).abs());
                }
                (MarkKind::Arrow { a, b }, _) => {
                    if h == 100 {
                        a.0 += dx;
                        a.1 += dy;
                    } else {
                        b.0 += dx;
                        b.1 += dy;
                    }
                }
                (MarkKind::Text { size, .. }, MarkKind::Text { size: orig_size, .. }) => {
                    let b0 = orig.bounds();
                    let vx = b0.w.max(1.0);
                    let vy = b0.h.max(1.0);
                    let s = ((vx + dx) * vx + (vy + dy) * vy) / (vx * vx + vy * vy);
                    *size = (orig_size * s).clamp(6.0, 1000.0);
                }
                (MarkKind::Stroke { points, .. }, _) => {
                    let b0 = orig.bounds();
                    let corners = [
                        (b0.x, b0.y),
                        (0.0, 0.0),
                        (b0.right(), b0.y),
                        (0.0, 0.0),
                        (b0.right(), b0.bottom()),
                        (0.0, 0.0),
                        (b0.x, b0.bottom()),
                    ];
                    let moving = corners[h as usize];
                    let fixed = corners[((h + 4) % 8) as usize];
                    let ox = moving.0 - fixed.0;
                    let oy = moving.1 - fixed.1;
                    let mut sx = if ox.abs() < 0.5 { 1.0 } else { (ox + dx) / ox };
                    let mut sy = if oy.abs() < 0.5 { 1.0 } else { (oy + dy) / oy };
                    if win::key_down(VK_SHIFT.0) {
                        if sx.abs() >= sy.abs() {
                            sy = sx;
                        } else {
                            sx = sy;
                        }
                    }
                    let floor = |v: f32| {
                        if v.abs() < 0.02 {
                            if v < 0.0 { -0.02 } else { 0.02 }
                        } else {
                            v
                        }
                    };
                    sx = floor(sx);
                    sy = floor(sy);
                    for q in points.iter_mut() {
                        *q = (
                            fixed.0 + (q.0 - fixed.0) * sx,
                            fixed.1 + (q.1 - fixed.1) * sy,
                        );
                    }
                }
                _ => {}
            }
        }
        self.edit_copy = Some(m);
    }

    fn select_mark(&mut self, hwnd: HWND, id: Option<u64>) {
        self.sel = id;
        if let Some(mid) = id {
            if let Some(m) = self.doc.find_mark(mid) {
                self.color = m.color;
                let (table, v) = match &m.kind {
                    MarkKind::Text { size, .. } => (&TEXT_SIZES, *size),
                    MarkKind::Stroke { highlighter: true, .. } => (&HIGHLIGHT_WIDTHS, m.width),
                    _ => (&PEN_WIDTHS, m.width),
                };
                if let Some(idx) = table.iter().position(|&x| (x - v).abs() < 0.01) {
                    self.size = idx;
                }
            }
        }
        win::invalidate(hwnd);
    }

    fn change_selected(&mut self, hwnd: HWND, f: impl FnOnce(&mut Mark)) {
        let Some(sel_id) = self.sel else {
            return;
        };
        let Some(i) = self.doc.index_of(sel_id) else {
            self.sel = None;
            return;
        };
        let mut c = self.doc.marks[i].cloned_fresh();
        f(&mut c);
        let new_id = c.id;
        self.doc.checkpoint();
        self.doc.marks[i] = c;
        self.sel = Some(new_id);
        self.invalidate_cache();
        win::invalidate(hwnd);
    }

    fn recolor_selected(&mut self, hwnd: HWND, col: Color) {
        if self.tool != Tool::Select {
            return;
        }
        let same = self
            .sel
            .and_then(|id| self.doc.find_mark(id))
            .map(|m| m.color == col)
            .unwrap_or(true);
        if !same {
            self.change_selected(hwnd, |m| m.color = col);
        }
    }

    fn resize_selected(&mut self, hwnd: HWND, size_idx: usize) {
        if self.tool != Tool::Select {
            return;
        }
        let Some(sel_id) = self.sel else {
            return;
        };
        let Some(m) = self.doc.find_mark(sel_id) else {
            return;
        };
        match m.kind {
            MarkKind::Text { size, .. } => {
                let target = TEXT_SIZES[size_idx];
                if (size - target).abs() < 0.01 {
                    return;
                }
                self.change_selected(hwnd, |mk| {
                    if let MarkKind::Text { size: s, .. } = &mut mk.kind {
                        *s = target;
                    }
                });
            }
            MarkKind::Stroke { highlighter: true, .. } => {
                let target = HIGHLIGHT_WIDTHS[size_idx];
                if (m.width - target).abs() < 0.01 {
                    return;
                }
                self.change_selected(hwnd, |mk| mk.width = target);
            }
            _ => {
                let target = PEN_WIDTHS[size_idx];
                if (m.width - target).abs() < 0.01 {
                    return;
                }
                self.change_selected(hwnd, |mk| mk.width = target);
            }
        }
    }

    fn delete_selected(&mut self, hwnd: HWND) {
        let Some(sel_id) = self.sel else {
            return;
        };
        self.sel = None;
        let Some(i) = self.doc.index_of(sel_id) else {
            return;
        };
        self.doc.checkpoint();
        self.doc.marks.remove(i);
        self.invalidate_cache();
        win::invalidate(hwnd);
        self.flash(hwnd, "Deleted. Ctrl+Z to undo");
    }

    fn cancel_selection_drag(&mut self, hwnd: HWND) {
        self.sel_dragging = false;
        self.edit_orig = None;
        self.edit_copy = None;
        if self.lifted.is_some() && self.text_edit.is_none() {
            self.lifted = None;
            self.invalidate_cache();
        }
        win::invalidate(hwnd);
    }

    // ---------------------------------------------------------------- history

    pub fn undo(&mut self, hwnd: HWND) {
        self.commit_text(hwnd);
        if let Some(crop_changed) = self.doc.undo() {
            self.after_restore(hwnd, crop_changed);
        }
    }

    pub fn redo(&mut self, hwnd: HWND) {
        self.commit_text(hwnd);
        if let Some(crop_changed) = self.doc.redo() {
            self.after_restore(hwnd, crop_changed);
        }
    }

    fn after_restore(&mut self, hwnd: HWND, crop_changed: bool) {
        if self.sel_dragging {
            self.cancel_selection_drag(hwnd);
        }
        if let Some(sel_id) = self.sel {
            if self.doc.find_mark(sel_id).is_none() {
                self.sel = None;
            }
        }
        if crop_changed {
            self.invalidate_base();
            self.fit = true;
            self.layout_view(hwnd);
        } else {
            self.invalidate_cache();
            win::invalidate(hwnd);
        }
    }

    fn commit_mark(&mut self, hwnd: HWND, mark: Mark) {
        self.doc.commit(mark);
        self.invalidate_cache();
        win::invalidate(hwnd);
    }

    // ---------------------------------------------------------------- text editing

    fn start_text(&mut self, hwnd: HWND, at: (f32, f32), editing: Option<&Mark>) {
        self.cancel_text(hwnd);
        let te = match editing {
            Some(m) => {
                if let MarkKind::Text { ref text, at: eat, size: esz } = m.kind {
                    self.lifted = Some(m.id);
                    self.invalidate_cache();
                    TextEdit::new(eat, esz, m.color, Some((m.id, text)))
                } else {
                    TextEdit::new(at, self.text_size(), self.color, None)
                }
            }
            None => TextEdit::new(at, self.text_size(), self.color, None),
        };
        self.text_edit = Some(te);
        win::kill_timer(hwnd, TIMER_CARET);
        win::set_timer(hwnd, TIMER_CARET, 530);
        unsafe {
            let _ = SetFocus(Some(hwnd));
        }
        win::invalidate(hwnd);
    }

    fn text_activity(&mut self, hwnd: HWND) {
        if let Some(ref mut te) = self.text_edit {
            te.caret_on = true;
        }
        win::kill_timer(hwnd, TIMER_CARET);
        win::set_timer(hwnd, TIMER_CARET, 530);
        win::invalidate(hwnd);
    }

    fn caret_at(&self, te: &TextEdit, index: usize) -> ((f32, f32), f32) {
        let index = index.min(te.text.len());
        let before = &te.text[..index];
        let line = before.bytes().filter(|&b| b == b'\n').count();
        let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line_text = &before[line_start..];
        let lh = font_line_height(te.size);
        let w = measure_text_line(line_text, te.size);
        ((te.at.0 + w, te.at.1 + line as f32 * lh), lh)
    }

    fn draw_text_editing(&self, c: &mut Canvas) {
        let Some(ref te) = self.text_edit else {
            return;
        };
        let draft = Mark::new(
            te.color,
            0.0,
            MarkKind::Text {
                text: te.text.clone(),
                at: te.at,
                size: te.size,
            },
        );

        c.push_clip(self.view);
        self.apply_image_transform(c);
        if !te.text.is_empty() {
            draft.draw(c);
        }
        c.pop_clip();

        let (caret_top, lh) = self.caret_at(te, te.cursor);
        let mut b = if !te.text.trim().is_empty() {
            draft.bounds()
        } else {
            RectF::new(te.at.0, te.at.1, te.size * 0.6, lh)
        };
        let (end_caret, end_lh) = self.caret_at(te, te.text.len());
        b = union_rectf(
            b,
            RectF::new(te.at.0, te.at.1, 1.0, end_caret.1 + end_lh - te.at.1),
        );
        b = union_rectf(b, RectF::new(caret_top.0, caret_top.1, 1.0, lh));
        let mut r = self.to_screen_rectf(b);
        let px = self.rf(5.0);
        let py = self.rf(4.0);
        r = RectF::new(r.x - px, r.y - py, r.w + 2.0 * px, r.h + 2.0 * py);

        c.stroke_rect(r, Color::rgba(0, 0, 0, 60), self.rf(3.0).max(3.0));
        c.stroke_rect_dashed(r, theme::SIGNAL, self.rf(1.25).max(1.0), 4.0, 3.0);

        if te.has_sel() {
            let (s0, s1) = te.sel_range();
            let sel_col = theme::SIGNAL.with_alpha(90);
            let mut line_start = 0usize;
            while line_start <= te.text.len() {
                let nl = te.text[line_start..].find('\n').map(|i| line_start + i);
                let line_end = nl.unwrap_or(te.text.len());
                let a = s0.max(line_start);
                let z = s1.min(line_end);
                if a < z || (a == z && s0 < line_start && s1 > line_end) {
                    let (pa, pah) = self.caret_at(te, a);
                    let (pz, _) = self.caret_at(te, z);
                    let sa = self.to_screen_f(pa);
                    let sz = self.to_screen_f(pz);
                    c.fill_rect(
                        RectF::new(
                            sa.0,
                            sa.1,
                            (sz.0 - sa.0).max(self.rf(3.0)),
                            pah * self.zoom,
                        ),
                        sel_col,
                    );
                }
                match nl {
                    Some(n) => line_start = n + 1,
                    None => break,
                }
            }
        }

        if te.caret_on && !te.has_sel() {
            let cp = self.to_screen_f(caret_top);
            let w = self.rf(2.0).max(1.5);
            c.fill_rect(
                RectF::new(
                    cp.0 - w / 2.0,
                    cp.1 + lh * self.zoom * 0.08,
                    w,
                    lh * self.zoom * 0.84,
                ),
                theme::SIGNAL,
            );
        }
    }

    pub fn commit_text(&mut self, hwnd: HWND) {
        let Some(te) = self.text_edit.take() else {
            return;
        };
        win::kill_timer(hwnd, TIMER_CARET);
        let text = te.text.trim().to_string();
        if let Some(orig_id) = te.editing_id {
            self.lifted = None;
            self.invalidate_cache();
            if let Some(i) = self.doc.index_of(orig_id) {
                let orig_text = match &self.doc.marks[i].kind {
                    MarkKind::Text { text, .. } => text.clone(),
                    _ => String::new(),
                };
                if text != orig_text {
                    self.doc.checkpoint();
                    if text.is_empty() {
                        self.doc.marks.remove(i);
                        if self.sel == Some(orig_id) {
                            self.sel = None;
                        }
                    } else {
                        let mut c = self.doc.marks[i].cloned_fresh();
                        let new_id = c.id;
                        if let MarkKind::Text { text: ref mut t, .. } = c.kind {
                            *t = text;
                        }
                        self.doc.marks[i] = c;
                        if self.sel == Some(orig_id) {
                            self.sel = Some(new_id);
                        }
                    }
                }
            }
            win::invalidate(hwnd);
        } else if !text.is_empty() {
            let m = Mark::new(
                te.color,
                0.0,
                MarkKind::Text {
                    text,
                    at: te.at,
                    size: te.size,
                },
            );
            self.commit_mark(hwnd, m);
        } else {
            win::invalidate(hwnd);
        }
    }

    fn cancel_text(&mut self, hwnd: HWND) {
        let Some(te) = self.text_edit.take() else {
            return;
        };
        win::kill_timer(hwnd, TIMER_CARET);
        if te.editing_id.is_some() {
            self.lifted = None;
            self.invalidate_cache();
        }
        win::invalidate(hwnd);
    }

    // ---------------------------------------------------------------- commands

    fn set_tool(&mut self, hwnd: HWND, t: Tool) {
        self.commit_text(hwnd);
        if self.sel_dragging {
            self.cancel_selection_drag(hwnd);
        }
        if t != Tool::Select {
            self.sel = None;
        }
        self.tool = t;
        win::invalidate(hwnd);
    }

    fn set_color(&mut self, hwnd: HWND, i: usize) {
        self.color = SWATCHES[i];
        self.recolor_selected(hwnd, self.color);
        win::invalidate(hwnd);
    }

    fn set_size(&mut self, hwnd: HWND, i: usize) {
        self.size = i;
        self.resize_selected(hwnd, i);
        win::invalidate(hwnd);
    }

    pub fn press(&mut self, hwnd: HWND, id: &str) {
        if let Some(&(tool, _, _, _)) = TOOLS.iter().find(|&&(_, tid, _, _)| tid == id) {
            self.set_tool(hwnd, tool);
            return;
        }
        if let Some(rest) = id.strip_prefix("color") {
            if let Ok(i) = rest.parse::<usize>() {
                if i < SWATCHES.len() {
                    self.set_color(hwnd, i);
                    return;
                }
            }
        }
        if let Some(rest) = id.strip_prefix("size") {
            if let Ok(i) = rest.parse::<usize>() {
                if i < 3 {
                    self.set_size(hwnd, i);
                    return;
                }
            }
        }
        match id {
            "undo" => self.undo(hwnd),
            "redo" => self.redo(hwnd),
            "copy" => self.copy(hwnd),
            "save" => {
                self.save(hwnd, false);
            }
            _ => {}
        }
        win::invalidate(hwnd);
    }

    fn copy(&mut self, hwnd: HWND) {
        self.commit_text(hwnd);
        let img = self.doc.render();
        let ok = output::copy_to_clipboard(&img);
        self.flash(
            hwnd,
            if ok {
                "Copied to clipboard"
            } else {
                "Clipboard is busy. Try again."
            },
        );
    }

    fn save(&mut self, hwnd: HWND, save_as: bool) -> bool {
        self.commit_text(hwnd);
        let mut target = self.path.clone();
        if save_as || target.is_none() {
            match show_save_dialog(hwnd, target.as_deref()) {
                Some(p) => target = Some(p),
                None => return false,
            }
        }
        let target = target.unwrap();
        let img = self.doc.render();
        match save_image_to(&img, &target) {
            Ok(()) => {
                self.path = Some(target.clone());
                self.doc.dirty = false;
                let title = title_for(Some(&target));
                let w = gfx::wide(&title);
                unsafe {
                    let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
                }
                let name = target
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.flash(hwnd, &format!("Saved {name}"));
                true
            }
            Err(e) => {
                logf!("editor save: {e}");
                self.flash(hwnd, "Couldn't save there. Try Save as with Ctrl+Shift+S.");
                false
            }
        }
    }

    fn flash(&mut self, hwnd: HWND, msg: &str) {
        self.flash = msg.to_string();
        win::kill_timer(hwnd, TIMER_FLASH);
        win::set_timer(hwnd, TIMER_FLASH, 1800);
        win::invalidate(hwnd);
    }

    // ---------------------------------------------------------------- mouse

    fn handle_cursor(&self, id: i32) -> PCWSTR {
        match id {
            0 | 4 => IDC_SIZENWSE,
            2 | 6 => IDC_SIZENESW,
            1 | 5 => IDC_SIZENS,
            3 | 7 => IDC_SIZEWE,
            _ => IDC_SIZEALL,
        }
    }

    fn update_cursor(&mut self, p: (i32, i32)) {
        let hover = self.buttons.iter().find(|b| b.rect.contains(p.0, p.1)).map(|b| b.id.as_str());
        let cur = if self.panning
            || (self.space_down && self.canvas.contains(p.0, p.1))
            || hover.is_some()
            || self.zoom_chip_rect().contains(p.0, p.1)
        {
            IDC_HAND
        } else if self.sel_dragging {
            if self.handle < 0 {
                IDC_SIZEALL
            } else {
                self.handle_cursor(self.handle)
            }
        } else if !self.canvas.contains(p.0, p.1) {
            IDC_ARROW
        } else if self.tool == Tool::Select {
            let h = self.hit_handle(p);
            if h >= 0 {
                self.handle_cursor(h)
            } else {
                let ip = self.to_image(p);
                let tol = 6.0 / self.zoom;
                let on_sel = self
                    .sel
                    .and_then(|id| self.doc.find_mark(id))
                    .map(|m| {
                        let r = self.sel_rect(m);
                        (p.0 as f32) >= r.x
                            && (p.0 as f32) <= r.right()
                            && (p.1 as f32) >= r.y
                            && (p.1 as f32) <= r.bottom()
                    })
                    .unwrap_or(false);
                if self.doc.top_hit(ip, tol, false).is_some() || on_sel {
                    IDC_SIZEALL
                } else {
                    IDC_ARROW
                }
            }
        } else if self.tool == Tool::Text
            && self.text_edit.is_none()
            && self.doc.top_hit(self.to_image(p), 6.0 / self.zoom, true).is_some()
        {
            IDC_IBEAM
        } else if self.view.contains(p.0, p.1) {
            if self.tool == Tool::Text {
                IDC_IBEAM
            } else {
                IDC_CROSS
            }
        } else {
            IDC_ARROW
        };
        self.current_cursor = cur;
        unsafe {
            SetCursor(LoadCursorW(None, cur).ok());
        }
    }

    fn on_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        if !self.tracking_mouse {
            self.tracking_mouse = true;
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
        }

        let mut hover = self
            .buttons
            .iter()
            .find(|b| b.rect.contains(x, y))
            .map(|b| b.id.clone());
        if hover.is_none() && self.zoom_chip_rect().contains(x, y) {
            hover = Some("zoom".to_string());
        }
        if hover != self.hover {
            self.hover = hover;
            win::invalidate(hwnd);
        }
        self.update_cursor((x, y));

        if self.panning {
            self.view.x = self.pan_origin.0 + x - self.pan_start.0;
            self.view.y = self.pan_origin.1 + y - self.pan_start.1;
            self.clamp_origin();
            win::invalidate(hwnd);
            return;
        }

        if self.sel_dragging {
            if self.edit_copy.is_none()
                && (x - self.down_screen.0).abs() + (y - self.down_screen.1).abs() < self.r(3.0)
            {
                return;
            }
            if self.lifted.is_none() {
                self.lifted = self.edit_orig.as_ref().map(|m| m.id);
                self.invalidate_cache();
            }
            let ip = self.to_image((x, y));
            self.apply_edit(ip);
            win::invalidate(hwnd);
            return;
        }

        if !self.drawing {
            return;
        }
        let p = self.to_image((x, y));
        let zoom = self.zoom;
        let down = self.down_img;
        if let Some(ref mut lv) = self.live {
            match &mut lv.kind {
                MarkKind::Stroke { points, .. } => {
                    if let Some(&last) = points.last() {
                        if (last.0 - p.0).abs() + (last.1 - p.1).abs() >= 1.5 / zoom {
                            points.push(p);
                        }
                    }
                }
                MarkKind::Arrow { b, .. } => {
                    *b = p;
                }
                MarkKind::Box { rect } => {
                    *rect = RectF::new(
                        down.0.min(p.0),
                        down.1.min(p.1),
                        (down.0 - p.0).abs(),
                        (down.1 - p.1).abs(),
                    );
                }
                MarkKind::Text { .. } => {}
            }
        }
        if self.tool == Tool::Crop {
            let img_r = self.doc.crop.f();
            let drag = RectF::new(
                down.0.min(p.0),
                down.1.min(p.1),
                (down.0 - p.0).abs(),
                (down.1 - p.1).abs(),
            );
            self.crop_drag = Some(intersect_rectf(drag, img_r));
        }
        if self.tool == Tool::Eraser {
            self.erase_at(hwnd, p);
        }
        win::invalidate(hwnd);
    }

    fn on_mouse_down(&mut self, hwnd: HWND, x: i32, y: i32, left: bool, middle: bool, clicks: i32) {
        if self.drawing || self.sel_dragging || self.panning {
            return;
        }

        if (middle || (left && self.space_down)) && self.canvas.contains(x, y) {
            self.panning = true;
            self.pan_start = (x, y);
            self.pan_origin = (self.view.x, self.view.y);
            if self.visible {
                unsafe {
                    SetCapture(hwnd);
                }
            }
            self.update_cursor((x, y));
            win::invalidate(hwnd);
            return;
        }
        if !left {
            return;
        }

        if let Some(hit_id) = self
            .buttons
            .iter()
            .find(|b| b.rect.contains(x, y))
            .map(|b| b.id.clone())
        {
            self.commit_text(hwnd);
            self.press(hwnd, &hit_id);
            return;
        }
        if self.zoom_chip_rect().contains(x, y) {
            self.toggle_zoom(hwnd);
            return;
        }
        if !self.canvas.contains(x, y) {
            self.commit_text(hwnd);
            return;
        }

        let p = self.to_image((x, y));
        self.down_img = p;

        if self.tool == Tool::Select {
            self.select_down(hwnd, x, y, p, clicks);
            return;
        }

        if self.tool == Tool::Text {
            if self.text_edit.is_some() {
                self.commit_text(hwnd);
                return;
            }
            let tol = 6.0 / self.zoom;
            if let Some(m) = self.doc.top_hit(p, tol, true).cloned() {
                self.start_text(hwnd, p, Some(&m));
            } else if self.view.contains(x, y) {
                self.start_text(hwnd, p, None);
            }
            return;
        }

        if !self.view.contains(x, y) {
            self.commit_text(hwnd);
            return;
        }

        let col = self.color;
        let w = self.stroke_width();
        match self.tool {
            Tool::Pen | Tool::Highlighter => {
                self.live = Some(Mark::new(
                    col,
                    w,
                    MarkKind::Stroke {
                        points: vec![p],
                        highlighter: self.tool == Tool::Highlighter,
                    },
                ));
                self.drawing = true;
            }
            Tool::Arrow => {
                self.live = Some(Mark::new(col, w, MarkKind::Arrow { a: p, b: p }));
                self.drawing = true;
            }
            Tool::Box => {
                self.live = Some(Mark::new(
                    col,
                    w,
                    MarkKind::Box {
                        rect: RectF::new(p.0, p.1, 0.0, 0.0),
                    },
                ));
                self.drawing = true;
            }
            Tool::Eraser => {
                self.drawing = true;
                self.erased_this_drag = false;
                self.erase_at(hwnd, p);
            }
            Tool::Crop => {
                self.drawing = true;
                self.crop_drag = None;
            }
            Tool::Select | Tool::Text => {}
        }
        if self.drawing && self.visible {
            unsafe {
                SetCapture(hwnd);
            }
        }
        win::invalidate(hwnd);
    }

    fn select_down(&mut self, hwnd: HWND, x: i32, y: i32, p: (f32, f32), clicks: i32) {
        self.commit_text(hwnd);
        self.down_screen = (x, y);

        let h = self.hit_handle((x, y));
        if h < 0 {
            let tol = 6.0 / self.zoom;
            let mut target = self.doc.top_hit(p, tol, false).cloned();
            if target.is_none() {
                if let Some(sel_id) = self.sel {
                    if let Some(m) = self.doc.find_mark(sel_id) {
                        let r = self.sel_rect(m);
                        if (x as f32) >= r.x
                            && (x as f32) <= r.right()
                            && (y as f32) >= r.y
                            && (y as f32) <= r.bottom()
                        {
                            target = Some(m.clone());
                        }
                    }
                }
            }
            let Some(t) = target else {
                if self.sel.is_some() {
                    self.select_mark(hwnd, None);
                }
                return;
            };
            if clicks >= 2 && t.is_text() {
                let tid = t.id;
                self.select_mark(hwnd, Some(tid));
                self.start_text(hwnd, p, Some(&t));
                return;
            }
            if self.sel != Some(t.id) {
                self.select_mark(hwnd, Some(t.id));
            }
        }

        self.edit_orig = self.sel.and_then(|id| self.doc.find_mark(id).cloned());
        self.edit_copy = None;
        self.handle = h;
        self.sel_dragging = self.edit_orig.is_some();
        if self.sel_dragging && self.visible {
            unsafe {
                SetCapture(hwnd);
            }
        }
        win::invalidate(hwnd);
    }

    fn on_mouse_up(&mut self, hwnd: HWND, x: i32, y: i32, left: bool, middle: bool) {
        if self.panning {
            if middle || left {
                self.panning = false;
                if self.visible {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                self.update_cursor((x, y));
                win::invalidate(hwnd);
            }
            return;
        }
        if !left {
            return;
        }

        if self.sel_dragging {
            self.sel_dragging = false;
            if self.visible {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            let orig = self.edit_orig.take();
            let copy = self.edit_copy.take();
            if let (Some(orig), Some(copy)) = (orig, copy) {
                if let Some(i) = self.doc.index_of(orig.id) {
                    let new_id = copy.id;
                    self.doc.checkpoint();
                    self.doc.marks[i] = copy;
                    self.sel = Some(new_id);
                }
            }
            if self.lifted.is_some() {
                self.lifted = None;
                self.invalidate_cache();
            }
            win::invalidate(hwnd);
            self.update_cursor((x, y));
            return;
        }

        if !self.drawing {
            return;
        }
        self.drawing = false;
        if self.visible {
            unsafe {
                let _ = ReleaseCapture();
            }
        }

        if let Some(m) = self.live.take() {
            let keep = match &m.kind {
                MarkKind::Arrow { a, b } => (a.0 - b.0).abs() + (a.1 - b.1).abs() > 3.0 / self.zoom,
                MarkKind::Box { rect } => rect.w > 2.0 && rect.h > 2.0,
                _ => true,
            };
            if keep {
                self.commit_mark(hwnd, m);
            } else {
                win::invalidate(hwnd);
            }
        } else if self.tool == Tool::Crop {
            if let Some(cd) = self.crop_drag.take() {
                let r = Rect::from_ltrb(
                    cd.x.round() as i32,
                    cd.y.round() as i32,
                    cd.right().round() as i32,
                    cd.bottom().round() as i32,
                );
                if r.w >= 4 && r.h >= 4 {
                    self.doc.checkpoint();
                    self.doc.crop = r;
                    self.fit = true;
                    self.invalidate_base();
                    self.layout_view(hwnd);
                    self.flash(hwnd, "Cropped. Ctrl+Z to undo");
                }
            }
            win::invalidate(hwnd);
        }
        win::invalidate(hwnd);
    }

    fn on_mouse_wheel(&mut self, hwnd: HWND, delta: i32, x: i32, y: i32) {
        if delta == 0 {
            return;
        }
        let ctrl = win::key_down(VK_CONTROL.0);
        let shift = win::key_down(VK_SHIFT.0);
        if ctrl {
            let mut z = self.zoom * 1.2_f32.powf(delta as f32 / 120.0);
            if (self.zoom < 1.0 && z > 1.0) || (self.zoom > 1.0 && z < 1.0) {
                z = 1.0;
            }
            let anchor = if self.canvas.contains(x, y) {
                (x, y)
            } else {
                self.canvas_center()
            };
            self.zoom_at(hwnd, z, anchor);
            return;
        }
        let amount = (delta as f32 / 120.0 * self.rf(80.0)).round() as i32;
        if shift {
            self.scroll_by(hwnd, amount, 0);
        } else {
            self.scroll_by(hwnd, 0, amount);
        }
    }

    fn erase_at(&mut self, hwnd: HWND, p: (f32, f32)) {
        let tol = 6.0 / self.zoom;
        let mut erased = self.erased_this_drag;
        if let Some(removed_id) = self.doc.erase_at(p, tol, &mut erased) {
            self.erased_this_drag = erased;
            if self.sel == Some(removed_id) {
                self.sel = None;
            }
            self.invalidate_cache();
            win::invalidate(hwnd);
        }
    }

    // ---------------------------------------------------------------- keyboard

    fn on_key_down(&mut self, hwnd: HWND, vk: u16) -> bool {
        let ctrl = win::key_down(VK_CONTROL.0);
        let shift = win::key_down(VK_SHIFT.0);
        let alt = win::key_down(VK_MENU.0);

        if ctrl && !alt {
            match vk {
                0x5A /* Z */ => {
                    if shift {
                        self.redo(hwnd);
                    } else {
                        self.undo(hwnd);
                    }
                    return true;
                }
                0x59 /* Y */ if !shift => {
                    self.redo(hwnd);
                    return true;
                }
                0x43 /* C */ if !shift => {
                    let has_text_sel = self.text_edit.as_ref().map(|t| t.has_sel()).unwrap_or(false);
                    if !has_text_sel {
                        self.copy(hwnd);
                        return true;
                    }
                }
                0x53 /* S */ => {
                    self.save(hwnd, shift);
                    return true;
                }
                x if x == VK_OEM_PLUS.0 || x == VK_ADD.0 => {
                    self.zoom_step(hwnd, 1);
                    return true;
                }
                x if x == VK_OEM_MINUS.0 || x == VK_SUBTRACT.0 => {
                    self.zoom_step(hwnd, -1);
                    return true;
                }
                x if x == 0x30 /* 0 */ || x == VK_NUMPAD0.0 => {
                    self.fit_to_window(hwnd);
                    return true;
                }
                x if x == 0x31 /* 1 */ || x == VK_NUMPAD1.0 => {
                    let center = self.canvas_center();
                    self.zoom_at(hwnd, 1.0, center);
                    return true;
                }
                0x41 /* A */ if self.text_edit.is_some() => {
                    if let Some(ref mut te) = self.text_edit {
                        te.anchor = 0;
                        te.cursor = te.text.len();
                    }
                    self.text_activity(hwnd);
                    return true;
                }
                _ => {}
            }
        }

        if self.text_edit.is_some() {
            return self.on_text_key_down(hwnd, vk, ctrl, shift);
        }

        if vk == VK_ESCAPE.0 {
            if self.sel_dragging {
                self.cancel_selection_drag(hwnd);
                return true;
            }
            if self.drawing {
                self.drawing = false;
                self.live = None;
                self.crop_drag = None;
                if self.visible {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                win::invalidate(hwnd);
                return true;
            }
            if self.sel.is_some() {
                self.select_mark(hwnd, None);
                return true;
            }
            return false;
        }

        if !ctrl && !alt {
            if vk == VK_SPACE.0 {
                if !self.space_down {
                    self.space_down = true;
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                        let _ = ScreenToClient(hwnd, &mut pt);
                    }
                    self.update_cursor((pt.x, pt.y));
                    win::invalidate(hwnd);
                }
                return true;
            }
            if (vk == VK_DELETE.0 || vk == VK_BACK.0)
                && self.sel.is_some()
                && self.tool == Tool::Select
                && !self.sel_dragging
            {
                self.delete_selected(hwnd);
                return true;
            }
            if !shift {
                let tool = match vk {
                    0x56 /* V */ => Some(Tool::Select),
                    0x50 /* P */ => Some(Tool::Pen),
                    0x48 /* H */ => Some(Tool::Highlighter),
                    0x41 /* A */ => Some(Tool::Arrow),
                    0x52 /* R */ => Some(Tool::Box),
                    0x54 /* T */ => Some(Tool::Text),
                    0x45 /* E */ => Some(Tool::Eraser),
                    0x43 /* C */ => Some(Tool::Crop),
                    _ => None,
                };
                if let Some(t) = tool {
                    self.set_tool(hwnd, t);
                    return true;
                }
                if (0x31..=0x36).contains(&vk) {
                    self.set_color(hwnd, (vk - 0x31) as usize);
                    return true;
                }
            }
        }
        false
    }

    fn on_text_key_down(&mut self, hwnd: HWND, vk: u16, ctrl: bool, shift: bool) -> bool {
        if vk == VK_ESCAPE.0 {
            if let Some(ref mut te) = self.text_edit {
                te.ignore_char = Some(0x1B);
            }
            self.commit_text(hwnd);
            return true;
        }
        let mut handled = true;
        if let Some(ref mut te) = self.text_edit {
            te.ignore_char = None;
            match vk {
                x if x == VK_BACK.0 => {
                    if !te.delete_sel() && te.cursor > 0 {
                        let p = te.prev_char(te.cursor);
                        te.text.drain(p..te.cursor);
                        te.cursor = p;
                        te.anchor = p;
                    }
                    te.ignore_char = Some(0x08);
                }
                x if x == VK_DELETE.0 => {
                    if !te.delete_sel() && te.cursor < te.text.len() {
                        let n = te.next_char(te.cursor);
                        te.text.drain(te.cursor..n);
                    }
                }
                x if x == VK_LEFT.0 => {
                    if !shift && te.has_sel() {
                        let (a, _) = te.sel_range();
                        te.move_to(a, false);
                    } else {
                        let p = te.prev_char(te.cursor);
                        te.move_to(p, shift);
                    }
                }
                x if x == VK_RIGHT.0 => {
                    if !shift && te.has_sel() {
                        let (_, b) = te.sel_range();
                        te.move_to(b, false);
                    } else {
                        let n = te.next_char(te.cursor);
                        te.move_to(n, shift);
                    }
                }
                x if x == VK_HOME.0 => {
                    if ctrl {
                        te.move_to(0, shift);
                    } else {
                        let (ls, _) = te.line_bounds(te.cursor);
                        te.move_to(ls, shift);
                    }
                }
                x if x == VK_END.0 => {
                    if ctrl {
                        let len = te.text.len();
                        te.move_to(len, shift);
                    } else {
                        let (_, le) = te.line_bounds(te.cursor);
                        te.move_to(le, shift);
                    }
                }
                x if x == VK_UP.0 => te.move_vertical(-1, shift),
                x if x == VK_DOWN.0 => te.move_vertical(1, shift),
                x if x == VK_RETURN.0 => {
                    te.insert_str("\n");
                    te.ignore_char = Some(0x0D);
                }
                _ => handled = false,
            }
        }
        if handled {
            self.text_activity(hwnd);
        }
        handled
    }

    fn on_char(&mut self, hwnd: HWND, code: u32) -> bool {
        let Some(ref mut te) = self.text_edit else {
            return false;
        };
        if te.ignore_char == Some(code) {
            te.ignore_char = None;
            return true;
        }
        te.ignore_char = None;

        if code == 0x1B {
            self.commit_text(hwnd);
            return true;
        }
        if code == 0x08 {
            if !te.delete_sel() && te.cursor > 0 {
                let p = te.prev_char(te.cursor);
                te.text.drain(p..te.cursor);
                te.cursor = p;
                te.anchor = p;
            }
            self.text_activity(hwnd);
            return true;
        }
        if code == 0x0D || code == 0x0A {
            te.insert_str("\n");
            self.text_activity(hwnd);
            return true;
        }

        if (0xD800..=0xDBFF).contains(&code) {
            te.pending_surrogate = Some(code as u16);
            return true;
        }
        if (0xDC00..=0xDFFF).contains(&code) {
            if let Some(hi) = te.pending_surrogate.take() {
                let pair = [hi, code as u16];
                if let Some(Ok(ch)) = std::char::decode_utf16(pair).next() {
                    let mut buf = [0u8; 4];
                    te.insert_str(ch.encode_utf8(&mut buf));
                    self.text_activity(hwnd);
                    return true;
                }
            }
            return true;
        }
        te.pending_surrogate = None;

        if let Some(ch) = char::from_u32(code) {
            if ch >= ' ' && ch != '\x7F' {
                let mut buf = [0u8; 4];
                te.insert_str(ch.encode_utf8(&mut buf));
                self.text_activity(hwnd);
                return true;
            }
        }
        false
    }

    fn on_key_up(&mut self, hwnd: HWND, vk: u16) {
        if vk == VK_SPACE.0 && self.space_down {
            self.space_down = false;
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            self.update_cursor((pt.x, pt.y));
            win::invalidate(hwnd);
        }
    }
}

impl win::Handler for EditorState {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                self.update_scale(hwnd);
                win::dark_frame(hwnd, false);
                self.relayout(hwnd);
                None
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SIZE => {
                self.relayout(hwnd);
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                self.update_scale(hwnd);
                let r = unsafe { &*(lp.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.relayout(hwnd);
                win::invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                let s = self.scale.max(1.0);
                mmi.ptMinTrackSize.x = (860.0 * s).round() as i32;
                mmi.ptMinTrackSize.y = (420.0 * s).round() as i32;
                Some(LRESULT(0))
            }
            WM_PAINT => win::paint(hwnd, |c| self.render_to_canvas(c, Some(hwnd))),
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    unsafe {
                        SetCursor(LoadCursorW(None, self.current_cursor).ok());
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_MOUSEMOVE => {
                let (x, y) = win::mouse_pos(lp);
                self.on_mouse_move(hwnd, x, y);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_mouse = false;
                if self.hover.is_some() {
                    self.hover = None;
                    win::invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = win::mouse_pos(lp);
                self.on_mouse_down(hwnd, x, y, true, false, 1);
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = win::mouse_pos(lp);
                self.on_mouse_down(hwnd, x, y, true, false, 2);
                Some(LRESULT(0))
            }
            WM_MBUTTONDOWN => {
                let (x, y) = win::mouse_pos(lp);
                self.on_mouse_down(hwnd, x, y, false, true, 1);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = win::mouse_pos(lp);
                self.on_mouse_up(hwnd, x, y, true, false);
                Some(LRESULT(0))
            }
            WM_MBUTTONUP => {
                let (x, y) = win::mouse_pos(lp);
                self.on_mouse_up(hwnd, x, y, false, true);
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                if lp.0 != hwnd.0 as isize {
                    self.panning = false;
                    self.drawing = false;
                    self.sel_dragging = false;
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                let (sx, sy) = win::mouse_pos(lp);
                let mut pt = POINT { x: sx, y: sy };
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                self.on_mouse_wheel(hwnd, delta, pt.x, pt.y);
                Some(LRESULT(0))
            }
            WM_MOUSEHWHEEL_ => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                let amount = -((delta as f32 / 120.0 * self.rf(80.0)).round() as i32);
                self.scroll_by(hwnd, amount, 0);
                Some(LRESULT(1))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if self.on_key_down(hwnd, wp.0 as u16) {
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_CHAR => {
                if self.on_char(hwnd, wp.0 as u32) {
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_KEYUP | WM_SYSKEYUP => {
                self.on_key_up(hwnd, wp.0 as u16);
                None
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) == 0 && self.space_down {
                    self.space_down = false;
                    win::invalidate(hwnd);
                }
                None
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_FLASH => {
                        self.flash.clear();
                        win::kill_timer(hwnd, TIMER_FLASH);
                        win::invalidate(hwnd);
                    }
                    TIMER_CARET => {
                        if let Some(ref mut te) = self.text_edit {
                            te.caret_on = !te.caret_on;
                            win::invalidate(hwnd);
                        }
                    }
                    TIMER_REFINE => {
                        win::kill_timer(hwnd, TIMER_REFINE);
                        if self.base_is_draft {
                            self.invalidate_base();
                            win::invalidate(hwnd);
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.commit_text(hwnd);
                if self.visible && self.doc.dirty {
                    let img = self.doc.render();
                    output::copy_to_clipboard(&img);
                    if let Some(ref p) = self.path {
                        if let Err(e) = save_image_to(&img, p) {
                            logf!("editor close save: {e}");
                        }
                    }
                }
                None
            }
            WM_DESTROY => {
                win::kill_timer(hwnd, TIMER_FLASH);
                win::kill_timer(hwnd, TIMER_CARET);
                win::kill_timer(hwnd, TIMER_REFINE);
                self.cache = None;
                self.base_layer = None;
                crate::editor_closed();
                None
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------- creation & helpers

pub(crate) fn create_window(img: Image, path: Option<PathBuf>, visible: bool) -> HWND {
    let title = title_for(path.as_deref());
    let state = EditorState::new(img, path, visible);
    let mut style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
    if visible {
        style |= WS_VISIBLE;
    }
    let hwnd = win::create(
        win::Create {
            class: "SnipPro.Editor",
            title: &title,
            style,
            ex_style: WS_EX_APPWINDOW,
            rect: None,
            owner: None,
        },
        Box::new(state),
    );
    if !win::is_window(hwnd) {
        return hwnd;
    }

    // Size the window to the snip, within 85% of the working area.
    let s = win::scale(hwnd);
    let r = |v: f32| (v * s).round() as i32;
    let (img_w, img_h) = win::with::<EditorState, _>(hwnd, |st| {
        (st.doc.base.w as i32, st.doc.base.h as i32)
    })
    .unwrap_or((800, 600));

    let area = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    };
    let area_w = area.right - area.left;
    let area_h = area.bottom - area.top;

    let wr = win::window_rect(hwnd);
    let (_cw, ch) = win::client_size(hwnd);
    let frame_h = (wr.bottom - wr.top) - ch;
    let chrome_h = r(56.0) + r(28.0) + r(48.0) + frame_h;
    let min_w = r(880.0);
    let min_h = r(520.0);
    let w = (img_w + r(64.0))
        .max(min_w)
        .min(min_w.max((area_w as f32 * 0.85) as i32));
    let h = (img_h + chrome_h)
        .max(min_h)
        .min(min_h.max((area_h as f32 * 0.85) as i32));
    let x = area.left + (area_w - w) / 2;
    let y = area.top + (area_h - h) / 2;

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    win::dark_frame(hwnd, false);

    if visible {
        win::bring_to_front(hwnd);
    }
    hwnd
}

fn title_for(path: Option<&Path>) -> String {
    match path {
        Some(p) => {
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("Snip Pro markup  {name}")
        }
        None => "Snip Pro markup".to_string(),
    }
}

fn color_name(i: usize) -> &'static str {
    match i {
        0 => "Blue",
        1 => "Red",
        2 => "Yellow",
        3 => "Green",
        4 => "White",
        _ => "Black",
    }
}

fn union_rectf(a: RectF, b: RectF) -> RectF {
    let l = a.x.min(b.x);
    let t = a.y.min(b.y);
    let r = a.right().max(b.right());
    let bt = a.bottom().max(b.bottom());
    RectF::new(l, t, r - l, bt - t)
}

fn intersect_rectf(a: RectF, b: RectF) -> RectF {
    let l = a.x.max(b.x);
    let t = a.y.max(b.y);
    let r = a.right().min(b.right());
    let bt = a.bottom().min(b.bottom());
    if r <= l || bt <= t {
        RectF::default()
    } else {
        RectF::new(l, t, r - l, bt - t)
    }
}

fn save_image_to(img: &Image, path: &Path) -> windows::core::Result<()> {
    let is_jpg = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
        .unwrap_or(false);
    if !is_jpg {
        return img.save_png(path);
    }
    unsafe {
        crate::image::com_init();
        let f: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = CreateStreamOnHGlobal(Default::default(), true)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.unwrap();
        frame.Initialize(None)?;
        frame.SetSize(img.w, img.h)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt)?;
        let stride = ((img.w * 3 + 3) & !3) as usize;
        let mut buf = vec![0u8; stride * img.h as usize];
        for y in 0..img.h as usize {
            for x in 0..img.w as usize {
                let s = (y * img.w as usize + x) * 4;
                let d = y * stride + x * 3;
                buf[d..d + 3].copy_from_slice(&img.px[s..s + 3]);
            }
        }
        frame.WritePixels(img.h, stride as u32, &buf)?;
        frame.Commit()?;
        enc.Commit()?;

        let hg = GetHGlobalFromStream(&stream)?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let len = stat.cbSize as usize;
        let p = GlobalLock(hg) as *const u8;
        let out = std::slice::from_raw_parts(p, len).to_vec();
        let _ = GlobalUnlock(hg);
        std::fs::write(path, out).map_err(|e| windows::core::Error::new(E_FAIL, e.to_string()))
    }
}

fn show_save_dialog(hwnd: HWND, current: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        crate::image::com_init();
        let dlg: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let n1 = gfx::wide("PNG image");
        let s1 = gfx::wide("*.png");
        let n2 = gfx::wide("JPEG image");
        let s2 = gfx::wide("*.jpg");
        let specs = [
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n1.as_ptr()),
                pszSpec: PCWSTR(s1.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n2.as_ptr()),
                pszSpec: PCWSTR(s2.as_ptr()),
            },
        ];
        let _ = dlg.SetFileTypes(&specs);
        let ext = gfx::wide("png");
        let _ = dlg.SetDefaultExtension(PCWSTR(ext.as_ptr()));

        let default_name = match current.and_then(|p| p.file_name()) {
            Some(n) => n.to_string_lossy().into_owned(),
            None => {
                let t = GetLocalTime();
                format!(
                    "Snip Pro {:04}-{:02}-{:02} {:02}{:02}{:02}.png",
                    t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
                )
            }
        };
        let fname = gfx::wide(&default_name);
        let _ = dlg.SetFileName(PCWSTR(fname.as_ptr()));

        let init_dir = current
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .unwrap_or_else(settings::default_folder);
        let dir_w = gfx::wide(&init_dir.to_string_lossy());
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(dir_w.as_ptr()), None)
        {
            let _ = dlg.SetFolder(&item);
        }

        if dlg.Show(Some(hwnd)).is_err() {
            return None;
        }
        let item = dlg.GetResult().ok()?;
        let pstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pstr.to_string().ok()?;
        windows::Win32::System::Com::CoTaskMemFree(Some(pstr.0 as *const _));
        Some(PathBuf::from(path_str))
    }
}
