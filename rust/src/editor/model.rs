//! Pure markup editor document model: marks, hit testing, undo/redo snapshots, and image rendering.
//! Kept independent of Win32 windows so all mark/undo/crop/render logic is unit-testable headlessly.

use crate::gfx::{self, Bitmap, Canvas, Cap, Color, Rect, RectF, Interp};
use crate::image::Image;
use crate::theme;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Graphics::GdiPlus::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Pen,
    Highlighter,
    Arrow,
    Box,
    Text,
    Eraser,
    Crop,
}

pub const SWATCHES: [Color; 6] = [
    Color::rgb(0x2E, 0x8B, 0xFF), // accent blue
    Color::rgb(0xFF, 0x3B, 0x30), // red
    Color::rgb(0xFF, 0xD6, 0x0A), // yellow
    Color::rgb(0x30, 0xD1, 0x58), // green
    Color::rgb(0xFF, 0xFF, 0xFF), // white
    Color::rgb(0x00, 0x00, 0x00), // black
];

pub const PEN_WIDTHS: [f32; 3] = [3.0, 6.0, 10.0];
pub const HIGHLIGHT_WIDTHS: [f32; 3] = [14.0, 24.0, 38.0];
pub const TEXT_SIZES: [f32; 3] = [20.0, 30.0, 46.0];

pub const TOOLS: [(Tool, &str, &str, &str); 8] = [
    (Tool::Select, "select", "Select", "V"),
    (Tool::Pen, "pen", "Pen", "P"),
    (Tool::Highlighter, "hl", "Highlighter", "H"),
    (Tool::Arrow, "arrow", "Arrow", "A"),
    (Tool::Box, "box", "Rectangle", "R"),
    (Tool::Text, "text", "Text", "T"),
    (Tool::Eraser, "eraser", "Eraser", "E"),
    (Tool::Crop, "crop", "Crop", "C"),
];

static NEXT_MARK_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_MARK_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarkKind {
    Stroke {
        points: Vec<(f32, f32)>,
        highlighter: bool,
    },
    Arrow {
        a: (f32, f32),
        b: (f32, f32),
    },
    Box {
        rect: RectF,
    },
    Text {
        text: String,
        at: (f32, f32),
        size: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub id: u64,
    pub color: Color,
    pub width: f32,
    pub kind: MarkKind,
}

impl Mark {
    pub fn new(color: Color, width: f32, kind: MarkKind) -> Mark {
        Mark {
            id: next_id(),
            color,
            width,
            kind,
        }
    }

    /// Returns a modified copy with a fresh id (mirrors C#'s Clone() creating a new instance).
    pub fn cloned_fresh(&self) -> Mark {
        let mut m = self.clone();
        m.id = next_id();
        m
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, MarkKind::Text { .. })
    }

    pub fn draw(&self, c: &mut Canvas) {
        match &self.kind {
            MarkKind::Stroke { points, highlighter } => {
                let col = if *highlighter {
                    self.color.with_alpha(110)
                } else {
                    self.color
                };
                let cap = if *highlighter { Cap::Flat } else { Cap::Round };
                c.polyline(points, col, self.width, cap);
            }
            MarkKind::Arrow { a, b } => {
                let dx = b.0 - a.0;
                let dy = b.1 - a.1;
                let len = (dx * dx + dy * dy).sqrt();
                if len < 1.0 {
                    return;
                }
                let ux = dx / len;
                let uy = dy / len;
                let head = len.min((self.width * 4.2).max(12.0));
                let half = head * 0.42;
                let base_p = (b.0 - ux * head * 0.85, b.1 - uy * head * 0.85);
                c.line(a.0, a.1, base_p.0, base_p.1, self.color, self.width, Cap::Round);
                let tip_base = (b.0 - ux * head, b.1 - uy * head);
                c.fill_polygon(
                    &[
                        *b,
                        (tip_base.0 - uy * half, tip_base.1 + ux * half),
                        (tip_base.0 + uy * half, tip_base.1 - ux * half),
                    ],
                    self.color,
                );
            }
            MarkKind::Box { rect } => {
                c.stroke_rect(*rect, self.color, self.width);
            }
            MarkKind::Text { text, at, size } => {
                if text.is_empty() {
                    return;
                }
                c.text_aa(
                    text,
                    theme::FONT_STRONG,
                    *size,
                    RectF::new(at.0, at.1, 100_000.0, 100_000.0),
                    self.color,
                    gfx::LEFT,
                );
            }
        }
    }

    pub fn hit(&self, p: (f32, f32), tol: f32) -> bool {
        match &self.kind {
            MarkKind::Stroke { points, .. } => {
                if points.is_empty() {
                    return false;
                }
                if points.len() == 1 {
                    return seg_dist(p, points[0], points[0]) <= tol + self.width / 2.0;
                }
                for w in points.windows(2) {
                    if seg_dist(p, w[0], w[1]) <= tol + self.width / 2.0 {
                        return true;
                    }
                }
                false
            }
            MarkKind::Arrow { a, b } => seg_dist(p, *a, *b) <= tol + self.width,
            MarkKind::Box { rect } => {
                let corners = [
                    (rect.x, rect.y),
                    (rect.right(), rect.y),
                    (rect.right(), rect.bottom()),
                    (rect.x, rect.bottom()),
                ];
                for i in 0..4 {
                    if seg_dist(p, corners[i], corners[(i + 1) % 4]) <= tol + self.width / 2.0 {
                        return true;
                    }
                }
                false
            }
            MarkKind::Text { .. } => {
                let b = self.bounds();
                p.0 >= b.x - tol
                    && p.1 >= b.y - tol
                    && p.0 <= b.right() + tol
                    && p.1 <= b.bottom() + tol
            }
        }
    }

    /// Geometric extent in image coordinates (stroke width not included).
    pub fn bounds(&self) -> RectF {
        match &self.kind {
            MarkKind::Stroke { points, .. } => {
                if points.is_empty() {
                    return RectF::default();
                }
                let mut l = f32::MAX;
                let mut t = f32::MAX;
                let mut r = f32::MIN;
                let mut b = f32::MIN;
                for &(x, y) in points {
                    l = l.min(x);
                    t = t.min(y);
                    r = r.max(x);
                    b = b.max(y);
                }
                RectF::new(l, t, r - l, b - t)
            }
            MarkKind::Arrow { a, b } => {
                let l = a.0.min(b.0);
                let t = a.1.min(b.1);
                let r = a.0.max(b.0);
                let bt = a.1.max(b.1);
                RectF::new(l, t, r - l, bt - t)
            }
            MarkKind::Box { rect } => *rect,
            MarkKind::Text { text, at, size } => measure_text_bounds(text, *at, *size),
        }
    }

    pub fn offset(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            MarkKind::Stroke { points, .. } => {
                for pt in points.iter_mut() {
                    pt.0 += dx;
                    pt.1 += dy;
                }
            }
            MarkKind::Arrow { a, b } => {
                a.0 += dx;
                a.1 += dy;
                b.0 += dx;
                b.1 += dy;
            }
            MarkKind::Box { rect } => {
                rect.x += dx;
                rect.y += dy;
            }
            MarkKind::Text { at, .. } => {
                at.0 += dx;
                at.1 += dy;
            }
        }
    }
}

pub fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len = dx * dx + dy * dy;
    let t = if len == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0)
    };
    let x = a.0 + t * dx - p.0;
    let y = a.1 + t * dy - p.1;
    (x * x + y * y).sqrt()
}

// ------------------------------------------------------------------ GDI+ text measurement (matches Canvas::text_aa)

fn create_gdip_font_family() -> *mut GpFontFamily {
    unsafe {
        let fam_w = gfx::wide(theme::FONT_STRONG);
        let mut fam: *mut GpFontFamily = std::ptr::null_mut();
        if GdipCreateFontFamilyFromName(PCWSTR(fam_w.as_ptr()), std::ptr::null_mut(), &mut fam) != Status(0) {
            let fb = gfx::wide(theme::FONT_FALLBACK);
            GdipCreateFontFamilyFromName(PCWSTR(fb.as_ptr()), std::ptr::null_mut(), &mut fam);
        }
        fam
    }
}

pub fn font_line_height(px: f32) -> f32 {
    gfx::gdiplus_init();
    unsafe {
        let fam = create_gdip_font_family();
        let mut ls = 0u16;
        let mut em = 0u16;
        let _ = GdipGetLineSpacing(fam, 0, &mut ls);
        let _ = GdipGetEmHeight(fam, 0, &mut em);
        GdipDeleteFontFamily(fam);
        if em == 0 {
            px * 1.2
        } else {
            px * (ls as f32) / (em as f32)
        }
    }
}

/// Measure width of a single line (with trailing spaces) in the same GDI+ font/format as `Canvas::text_aa`.
pub fn measure_text_line(line: &str, px: f32) -> f32 {
    if line.is_empty() {
        return 0.0;
    }
    gfx::gdiplus_init();
    let bmp = Bitmap::from_image(&Image::new(1, 1));
    unsafe {
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        GdipGetImageGraphicsContext(bmp.raw() as *mut GpImage, &mut g);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);

        let fam = create_gdip_font_family();
        let mut font: *mut GpFont = std::ptr::null_mut();
        GdipCreateFont(fam, px, 0, UnitPixel, &mut font);

        let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
        GdipCreateStringFormat(0, 0, &mut fmt);
        // NoWrap (0x1000) | MeasureTrailingSpaces (0x0800)
        GdipSetStringFormatFlags(fmt, 0x1000 | 0x0800);

        // Terminated so an empty line still passes a real pointer.
        let wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
        let wide = &wide[..wide.len() - 1];
        let layout = windows::Win32::Graphics::GdiPlus::RectF {
            X: 0.0,
            Y: 0.0,
            Width: 100_000.0,
            Height: 100_000.0,
        };
        let mut bound = windows::Win32::Graphics::GdiPlus::RectF::default();
        GdipMeasureString(
            g,
            PCWSTR(wide.as_ptr()),
            wide.len() as i32,
            font,
            &layout,
            fmt,
            &mut bound,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );

        GdipDeleteStringFormat(fmt);
        GdipDeleteFont(font);
        GdipDeleteFontFamily(fam);
        GdipDeleteGraphics(g);
        bound.Width
    }
}

pub fn measure_text_bounds(text: &str, at: (f32, f32), px: f32) -> RectF {
    let lh = font_line_height(px);
    if text.is_empty() {
        return RectF::new(at.0, at.1, px * 0.5, lh);
    }
    let mut max_w = 0.0f32;
    let mut lines = 0usize;
    for line in text.split('\n') {
        lines += 1;
        max_w = max_w.max(measure_text_line(line, px));
    }
    let w = if max_w <= 0.0 { px * 0.5 } else { max_w };
    let h = (lines.max(1) as f32) * lh;
    RectF::new(at.0, at.1, w, h)
}

// ------------------------------------------------------------------ Document & Undo History

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub marks: Vec<Mark>,
    pub crop: Rect,
}

pub struct EditorDoc {
    pub base: Image,
    pub base_bmp: Bitmap,
    pub marks: Vec<Mark>,
    pub crop: Rect,
    pub undo: Vec<Snapshot>,
    pub redo: Vec<Snapshot>,
    pub dirty: bool,
}

impl EditorDoc {
    pub fn new(img: Image) -> EditorDoc {
        let crop = Rect::new(0, 0, img.w as i32, img.h as i32);
        let base_bmp = Bitmap::from_image(&img);
        EditorDoc {
            base: img,
            base_bmp,
            marks: Vec::new(),
            crop,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
        }
    }

    pub fn checkpoint(&mut self) {
        self.undo.push(Snapshot {
            marks: self.marks.clone(),
            crop: self.crop,
        });
        self.redo.clear();
        self.dirty = true;
    }

    /// Undo one step. Returns `Some(crop_changed)` if an undo step was applied.
    pub fn undo(&mut self) -> Option<bool> {
        let s = self.undo.pop()?;
        self.redo.push(Snapshot {
            marks: self.marks.clone(),
            crop: self.crop,
        });
        let crop_changed = s.crop != self.crop;
        self.marks = s.marks;
        self.crop = s.crop;
        self.dirty = true;
        Some(crop_changed)
    }

    /// Redo one step. Returns `Some(crop_changed)` if a redo step was applied.
    pub fn redo(&mut self) -> Option<bool> {
        let s = self.redo.pop()?;
        self.undo.push(Snapshot {
            marks: self.marks.clone(),
            crop: self.crop,
        });
        let crop_changed = s.crop != self.crop;
        self.marks = s.marks;
        self.crop = s.crop;
        self.dirty = true;
        Some(crop_changed)
    }

    pub fn commit(&mut self, mark: Mark) -> u64 {
        let id = mark.id;
        self.checkpoint();
        self.marks.push(mark);
        id
    }

    pub fn find_mark(&self, id: u64) -> Option<&Mark> {
        self.marks.iter().find(|m| m.id == id)
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.marks.iter().position(|m| m.id == id)
    }

    pub fn top_hit(&self, p: (f32, f32), tol: f32, only_text: bool) -> Option<&Mark> {
        self.marks
            .iter()
            .rev()
            .find(|m| (!only_text || m.is_text()) && m.hit(p, tol))
    }

    pub fn erase_at(&mut self, p: (f32, f32), tol: f32, erased_this_drag: &mut bool) -> Option<u64> {
        if let Some(idx) = self.marks.iter().rposition(|m| m.hit(p, tol)) {
            if !*erased_this_drag {
                self.checkpoint();
                *erased_this_drag = true;
            }
            let removed = self.marks.remove(idx);
            return Some(removed.id);
        }
        None
    }

    /// The finished image: cropped, with every mark burned in.
    pub fn render(&self) -> Image {
        let cw = self.crop.w.max(1) as u32;
        let ch = self.crop.h.max(1) as u32;
        let mut dst = Bitmap::from_image(&Image::new(cw, ch));
        {
            let mut c = dst.canvas();
            c.set_copy_mode(true);
            c.draw_bitmap(
                &self.base_bmp,
                RectF::new(0.0, 0.0, cw as f32, ch as f32),
                Some(self.crop.f()),
                Interp::Nearest,
            );
            c.set_copy_mode(false);
            c.translate(-self.crop.x as f32, -self.crop.y as f32);
            for m in &self.marks {
                m.draw(&mut c);
            }
        }
        let mut out = dst.to_image();
        if !self.base.has_transparency() {
            out.make_opaque();
        }
        out
    }
}
