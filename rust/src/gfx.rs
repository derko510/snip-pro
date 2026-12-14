//! Drawing. GDI+ (flat API) for anti-aliased shapes and images, GDI DrawTextW for ClearType text,
//! drawn into an off-screen DIB and blitted (no flicker). The same `Canvas` draws to a window or
//! to an in-memory image, so every window can be screenshotted in tests without being shown.

use crate::image::Image;
use std::sync::Once;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;

// ------------------------------------------------------------------ basic types

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }
    pub const fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }
    pub fn argb(self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }
    pub fn colorref(self) -> COLORREF {
        COLORREF(self.r as u32 | ((self.g as u32) << 8) | ((self.b as u32) << 16))
    }
}

/// Integer rectangle (x, y, width, height).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Rect {
        Rect { x: l, y: t, w: r - l, h: b - t }
    }
    /// Normalised rectangle spanning two points (either order).
    pub fn from_points(a: (i32, i32), b: (i32, i32)) -> Rect {
        Rect::from_ltrb(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
    pub fn inflate(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x - dx, self.y - dy, self.w + 2 * dx, self.h + 2 * dy)
    }
    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let l = self.x.max(o.x);
        let t = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        if r <= l || b <= t { Rect::default() } else { Rect::from_ltrb(l, t, r, b) }
    }
    pub fn to_win(&self) -> RECT {
        RECT { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
    pub fn from_win(r: &RECT) -> Rect {
        Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
    }
    pub fn f(&self) -> RectF {
        RectF { x: self.x as f32, y: self.y as f32, w: self.w as f32, h: self.h as f32 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> RectF {
        RectF { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cap {
    Flat,
    Square,
    Round,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Interp {
    /// Pixel-exact (zoomed-in editor, overlay at 100%).
    Nearest,
    Bilinear,
    /// Best quality downscaling (thumbnails).
    Bicubic,
}

/// GDI+ PixelFormat32bppARGB (not exported by the windows crate).
const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;

// ------------------------------------------------------------------ GDI+ startup

static GDIP: Once = Once::new();

pub fn gdiplus_init() {
    GDIP.call_once(|| unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let _ = GdiplusStartup(&mut token, &input, std::ptr::null_mut());
        // Never shut down: lives for the process.
    });
}

// ------------------------------------------------------------------ fonts (GDI, ClearType)

/// A GDI font sized in pixels. Create per window and recreate on DPI change.
pub struct Font {
    pub hfont: HFONT,
    pub px: f32,
    pub family: String,
}

impl Font {
    /// `strong`: SemiBold face. `px`: em height in device pixels (already DPI-scaled).
    pub fn new(strong: bool, px: f32) -> Font {
        let (fam, fallback) = if strong {
            (crate::theme::FONT_STRONG, crate::theme::FONT_STRONG_FALLBACK)
        } else {
            (crate::theme::FONT, crate::theme::FONT_FALLBACK)
        };
        let family = if font_exists(fam) { fam } else { fallback };
        Font::with_family(family, px, 400)
    }

    pub fn with_family(family: &str, px: f32, weight: i32) -> Font {
        let name = wide(family);
        let mut lf = LOGFONTW {
            lfHeight: -(px.round() as i32),
            lfWeight: weight,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        for (i, c) in name.iter().take(31).enumerate() {
            lf.lfFaceName[i] = *c;
        }
        let hfont = unsafe { CreateFontIndirectW(&lf) };
        Font { hfont, px, family: family.to_string() }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.hfont.into());
        }
    }
}

fn font_exists(family: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<String, bool>>> = Mutex::new(None);
    let mut g = CACHE.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(&v) = map.get(family) {
        return v;
    }
    unsafe extern "system" fn found(_: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, lp: LPARAM) -> i32 {
        *(lp.0 as *mut bool) = true;
        0
    }
    let mut exists = false;
    unsafe {
        let dc = GetDC(None);
        let mut lf = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        for (i, c) in wide(family).iter().take(31).enumerate() {
            lf.lfFaceName[i] = *c;
        }
        EnumFontFamiliesExW(dc, &lf, Some(found), LPARAM(&mut exists as *mut bool as isize), 0);
        ReleaseDC(None, dc);
    }
    map.insert(family.to_string(), exists);
    exists
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// Text flags (DrawTextW). Single line + no prefix are always on unless WRAP is given.
pub const LEFT: u32 = 0;
pub const CENTER: u32 = 0x1; // DT_CENTER
pub const RIGHT: u32 = 0x2; // DT_RIGHT
pub const VCENTER: u32 = 0x4; // DT_VCENTER
pub const BOTTOM: u32 = 0x8; // DT_BOTTOM
pub const WRAP: u32 = 0x10; // DT_WORDBREAK (multi-line)
pub const END_ELLIPSIS: u32 = 0x8000; // DT_END_ELLIPSIS
pub const PATH_ELLIPSIS: u32 = 0x4000; // DT_PATH_ELLIPSIS

/// Width and height of a single line of text in pixels.
pub fn measure(text: &str, font: &Font) -> (i32, i32) {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, font.hfont.into());
        // Keep a terminator so even "" passes a real pointer (an empty Vec's pointer is dangling).
        let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &w[..w.len() - 1], &mut sz);
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        (sz.cx, sz.cy)
    }
}

// ------------------------------------------------------------------ bitmaps

/// A GDI+ bitmap holding its own copy of the pixels.
pub struct Bitmap {
    ptr: *mut GpBitmap,
    pub w: u32,
    pub h: u32,
}

impl Bitmap {
    pub fn from_image(img: &Image) -> Bitmap {
        gdiplus_init();
        unsafe {
            let mut ptr: *mut GpBitmap = std::ptr::null_mut();
            GdipCreateBitmapFromScan0(img.w as i32, img.h as i32, 0, PIXEL_FORMAT_32BPP_ARGB, None, &mut ptr);
            let rect = windows::Win32::Graphics::GdiPlus::Rect { X: 0, Y: 0, Width: img.w as i32, Height: img.h as i32 };
            let mut data = BitmapData::default();
            if GdipBitmapLockBits(ptr, &rect, ImageLockModeWrite.0 as u32, PIXEL_FORMAT_32BPP_ARGB, &mut data) == Status(0) {
                for y in 0..img.h as usize {
                    let dst = (data.Scan0 as *mut u8).offset(y as isize * data.Stride as isize);
                    let src = img.px.as_ptr().add(y * img.w as usize * 4);
                    std::ptr::copy_nonoverlapping(src, dst, img.w as usize * 4);
                }
                GdipBitmapUnlockBits(ptr, &mut data);
            }
            Bitmap { ptr, w: img.w, h: img.h }
        }
    }

    pub fn to_image(&self) -> Image {
        let mut img = Image::new(self.w, self.h);
        unsafe {
            let rect = windows::Win32::Graphics::GdiPlus::Rect { X: 0, Y: 0, Width: self.w as i32, Height: self.h as i32 };
            let mut data = BitmapData::default();
            if GdipBitmapLockBits(self.ptr, &rect, ImageLockModeRead.0 as u32, PIXEL_FORMAT_32BPP_ARGB, &mut data) == Status(0) {
                for y in 0..self.h as usize {
                    let src = (data.Scan0 as *const u8).offset(y as isize * data.Stride as isize);
                    let dst = img.px.as_mut_ptr().add(y * self.w as usize * 4);
                    std::ptr::copy_nonoverlapping(src, dst, self.w as usize * 4);
                }
                GdipBitmapUnlockBits(self.ptr, &mut data);
            }
        }
        img
    }

    /// Draw onto this bitmap (e.g. burning marks into an image). Text drawn this way uses GDI+ text.
    pub fn canvas(&mut self) -> Canvas {
        unsafe {
            let mut g: *mut GpGraphics = std::ptr::null_mut();
            GdipGetImageGraphicsContext(self.ptr as *mut GpImage, &mut g);
            Canvas::from_graphics(g, HDC::default(), self.w as i32, self.h as i32)
        }
    }

    pub fn raw(&self) -> *mut GpBitmap {
        self.ptr
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            GdipDisposeImage(self.ptr as *mut GpImage);
        }
    }
}

/// High-quality resize.
pub fn scale_image(img: &Image, w: u32, h: u32) -> Image {
    let src = Bitmap::from_image(img);
    let mut dst = Bitmap::from_image(&Image::new(w, h));
    {
        let mut c = dst.canvas();
        c.set_copy_mode(true);
        c.draw_bitmap(&src, RectF::new(0.0, 0.0, w as f32, h as f32), None, Interp::Bicubic);
    }
    dst.to_image()
}

// ------------------------------------------------------------------ canvas

/// Something to draw on. Shapes are anti-aliased GDI+; `text` is GDI ClearType on the same surface
/// (only when drawing to a DC; on a Bitmap canvas use `text_aa`).
pub struct Canvas {
    g: *mut GpGraphics,
    hdc: HDC,
    pub w: i32,
    pub h: i32,
    states: Vec<u32>,
}

impl Canvas {
    pub fn from_hdc(hdc: HDC, w: i32, h: i32) -> Canvas {
        gdiplus_init();
        unsafe {
            let mut g: *mut GpGraphics = std::ptr::null_mut();
            GdipCreateFromHDC(hdc, &mut g);
            Canvas::from_graphics(g, hdc, w, h)
        }
    }

    fn from_graphics(g: *mut GpGraphics, hdc: HDC, w: i32, h: i32) -> Canvas {
        unsafe {
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
        }
        Canvas { g, hdc, w, h, states: Vec::new() }
    }

    pub fn graphics(&self) -> *mut GpGraphics {
        self.g
    }

    pub fn clear(&mut self, c: Color) {
        unsafe {
            GdipGraphicsClear(self.g, c.argb());
        }
    }

    /// true: draws replace pixels (including alpha) instead of blending.
    pub fn set_copy_mode(&mut self, copy: bool) {
        unsafe {
            GdipSetCompositingMode(self.g, if copy { CompositingModeSourceCopy } else { CompositingModeSourceOver });
        }
    }

    pub fn set_antialias(&mut self, on: bool) {
        unsafe {
            GdipSetSmoothingMode(self.g, if on { SmoothingModeAntiAlias } else { SmoothingModeNone });
        }
    }

    fn brush(c: Color) -> *mut GpSolidFill {
        let mut b: *mut GpSolidFill = std::ptr::null_mut();
        unsafe {
            GdipCreateSolidFill(c.argb(), &mut b);
        }
        b
    }

    fn pen(c: Color, width: f32, cap: Cap) -> *mut GpPen {
        let mut p: *mut GpPen = std::ptr::null_mut();
        unsafe {
            GdipCreatePen1(c.argb(), width, UnitPixel, &mut p);
            let lc = match cap {
                Cap::Flat => LineCapFlat,
                Cap::Square => LineCapSquare,
                Cap::Round => LineCapRound,
            };
            GdipSetPenLineCap197819(p, lc, lc, DashCapFlat);
            GdipSetPenLineJoin(p, if cap == Cap::Round { LineJoinRound } else { LineJoinMiter });
        }
        p
    }

    fn round_path(r: RectF, radius: f32) -> *mut GpPath {
        let mut p: *mut GpPath = std::ptr::null_mut();
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut p);
            let d = (radius * 2.0).min(r.w).min(r.h);
            if d <= 0.5 {
                GdipAddPathRectangle(p, r.x, r.y, r.w, r.h);
            } else {
                GdipAddPathArc(p, r.x, r.y, d, d, 180.0, 90.0);
                GdipAddPathArc(p, r.right() - d, r.y, d, d, 270.0, 90.0);
                GdipAddPathArc(p, r.right() - d, r.bottom() - d, d, d, 0.0, 90.0);
                GdipAddPathArc(p, r.x, r.bottom() - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(p);
            }
        }
        p
    }

    pub fn fill_rect(&mut self, r: RectF, c: Color) {
        unsafe {
            let b = Self::brush(c);
            GdipFillRectangle(self.g, b as *mut GpBrush, r.x, r.y, r.w, r.h);
            GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn stroke_rect(&mut self, r: RectF, c: Color, width: f32) {
        unsafe {
            let p = Self::pen(c, width, Cap::Flat);
            GdipDrawRectangle(self.g, p, r.x, r.y, r.w, r.h);
            GdipDeletePen(p);
        }
    }

    /// Dashed outline (`dash`/`gap` in multiples of the pen width).
    pub fn stroke_rect_dashed(&mut self, r: RectF, c: Color, width: f32, dash: f32, gap: f32) {
        unsafe {
            let p = Self::pen(c, width, Cap::Flat);
            GdipSetPenDashArray(p, [dash, gap].as_ptr(), 2);
            GdipDrawRectangle(self.g, p, r.x, r.y, r.w, r.h);
            GdipDeletePen(p);
        }
    }

    pub fn fill_round(&mut self, r: RectF, radius: f32, c: Color) {
        unsafe {
            let path = Self::round_path(r, radius);
            let b = Self::brush(c);
            GdipFillPath(self.g, b as *mut GpBrush, path);
            GdipDeleteBrush(b as *mut GpBrush);
            GdipDeletePath(path);
        }
    }

    /// Outline drawn inside `r` (pixel-aligned for 1px lines).
    pub fn stroke_round(&mut self, r: RectF, radius: f32, c: Color, width: f32) {
        let h = width / 2.0;
        let inner = RectF::new(r.x + h, r.y + h, r.w - width, r.h - width);
        unsafe {
            let path = Self::round_path(inner, radius);
            let p = Self::pen(c, width, Cap::Flat);
            GdipDrawPath(self.g, p, path);
            GdipDeletePen(p);
            GdipDeletePath(path);
        }
    }

    pub fn fill_ellipse(&mut self, r: RectF, c: Color) {
        unsafe {
            let b = Self::brush(c);
            GdipFillEllipse(self.g, b as *mut GpBrush, r.x, r.y, r.w, r.h);
            GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    pub fn stroke_ellipse(&mut self, r: RectF, c: Color, width: f32) {
        unsafe {
            let p = Self::pen(c, width, Cap::Flat);
            GdipDrawEllipse(self.g, p, r.x, r.y, r.w, r.h);
            GdipDeletePen(p);
        }
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, c: Color, width: f32, cap: Cap) {
        unsafe {
            let p = Self::pen(c, width, cap);
            GdipDrawLine(self.g, p, x1, y1, x2, y2);
            GdipDeletePen(p);
        }
    }

    /// Connected line segments (pen strokes, corner brackets, chevrons).
    pub fn polyline(&mut self, pts: &[(f32, f32)], c: Color, width: f32, cap: Cap) {
        if pts.len() < 2 {
            if let Some(&(x, y)) = pts.first() {
                self.fill_ellipse(RectF::new(x - width / 2.0, y - width / 2.0, width, width), c);
            }
            return;
        }
        let v: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
        unsafe {
            let p = Self::pen(c, width, cap);
            GdipDrawLines(self.g, p, v.as_ptr(), v.len() as i32);
            GdipDeletePen(p);
        }
    }

    pub fn fill_polygon(&mut self, pts: &[(f32, f32)], c: Color) {
        let v: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
        unsafe {
            let b = Self::brush(c);
            GdipFillPolygon2(self.g, b as *mut GpBrush, v.as_ptr(), v.len() as i32);
            GdipDeleteBrush(b as *mut GpBrush);
        }
    }

    /// Draw `src` (or a part of it) into `dst`.
    pub fn draw_bitmap(&mut self, bmp: &Bitmap, dst: RectF, src: Option<RectF>, interp: Interp) {
        unsafe {
            GdipSetInterpolationMode(
                self.g,
                match interp {
                    Interp::Nearest => InterpolationModeNearestNeighbor,
                    Interp::Bilinear => InterpolationModeHighQualityBilinear,
                    Interp::Bicubic => InterpolationModeHighQualityBicubic,
                },
            );
            let s = src.unwrap_or(RectF::new(0.0, 0.0, bmp.w as f32, bmp.h as f32));
            let attrs = if interp == Interp::Nearest { std::ptr::null_mut() } else { clamp_attrs() };
            GdipDrawImageRectRect(
                self.g,
                bmp.ptr as *mut GpImage,
                dst.x, dst.y, dst.w, dst.h,
                s.x, s.y, s.w, s.h,
                UnitPixel,
                attrs,
                0,
                std::ptr::null_mut(),
            );
        }
    }

    pub fn push_clip(&mut self, r: Rect) {
        self.save();
        unsafe {
            GdipSetClipRectI(self.g, r.x, r.y, r.w, r.h, CombineModeIntersect);
        }
        if !self.hdc.is_invalid() {
            unsafe {
                SaveDC(self.hdc);
                IntersectClipRect(self.hdc, r.x, r.y, r.right(), r.bottom());
            }
        }
    }

    pub fn pop_clip(&mut self) {
        if !self.hdc.is_invalid() {
            unsafe {
                let _ = RestoreDC(self.hdc, -1);
            }
        }
        self.restore();
    }

    /// Save transform + clip (GDI+ only).
    pub fn save(&mut self) {
        let mut s = 0u32;
        unsafe {
            GdipSaveGraphics(self.g, &mut s);
        }
        self.states.push(s);
    }

    pub fn restore(&mut self) {
        if let Some(s) = self.states.pop() {
            unsafe {
                GdipRestoreGraphics(self.g, s);
            }
        }
    }

    /// World transform for shapes and images (not for `text`). Used by the zoomable editor.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        unsafe {
            GdipTranslateWorldTransform(self.g, dx, dy, MatrixOrderPrepend);
        }
    }

    pub fn scale(&mut self, sx: f32, sy: f32) {
        unsafe {
            GdipScaleWorldTransform(self.g, sx, sy, MatrixOrderPrepend);
        }
    }

    /// ClearType text through GDI (window/off-screen DC canvases). Flags: LEFT/CENTER/RIGHT, VCENTER,
    /// END_ELLIPSIS, PATH_ELLIPSIS, WRAP. Ignores the world transform.
    pub fn text(&mut self, s: &str, font: &Font, r: Rect, c: Color, flags: u32) {
        // Nothing to draw, and DrawTextW crashes on the dangling pointer of an empty buffer.
        if s.is_empty() {
            return;
        }
        if self.hdc.is_invalid() {
            self.text_aa(s, &font.family, font.px, r.f(), c, flags);
            return;
        }
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            let old = SelectObject(self.hdc, font.hfont.into());
            SetBkMode(self.hdc, TRANSPARENT);
            SetTextColor(self.hdc, c.colorref());
            let mut w: Vec<u16> = s.encode_utf16().collect();
            let mut rc = r.to_win();
            let mut f = flags | 0x800 /*DT_NOPREFIX*/;
            if flags & WRAP == 0 {
                f |= 0x20 /*DT_SINGLELINE*/;
            }
            DrawTextW(self.hdc, &mut w, &mut rc, DRAW_TEXT_FORMAT(f));
            SelectObject(self.hdc, old);
        }
    }

    /// Anti-aliased GDI+ text that follows the world transform and draws on Bitmap canvases
    /// (editor text marks). `px` is the em size in canvas units.
    pub fn text_aa(&mut self, s: &str, family: &str, px: f32, r: RectF, c: Color, flags: u32) {
        if s.is_empty() {
            return;
        }
        unsafe {
            let fam_w = wide(family);
            let mut fam: *mut GpFontFamily = std::ptr::null_mut();
            if GdipCreateFontFamilyFromName(PCWSTR(fam_w.as_ptr()), std::ptr::null_mut(), &mut fam) != Status(0) {
                let fb = wide(crate::theme::FONT_FALLBACK);
                GdipCreateFontFamilyFromName(PCWSTR(fb.as_ptr()), std::ptr::null_mut(), &mut fam);
            }
            let mut font: *mut GpFont = std::ptr::null_mut();
            GdipCreateFont(fam, px, 0, UnitPixel, &mut font);
            let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
            GdipCreateStringFormat(0, 0, &mut fmt);
            GdipSetStringFormatAlign(fmt, if flags & CENTER != 0 { StringAlignmentCenter } else if flags & RIGHT != 0 { StringAlignmentFar } else { StringAlignmentNear });
            GdipSetStringFormatLineAlign(fmt, if flags & VCENTER != 0 { StringAlignmentCenter } else { StringAlignmentNear });
            if flags & WRAP == 0 {
                GdipSetStringFormatFlags(fmt, 0x1000 /*NoWrap*/);
            }
            let b = Self::brush(c);
            let text: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
            let text = &text[..text.len() - 1];
            let layout = windows::Win32::Graphics::GdiPlus::RectF { X: r.x, Y: r.y, Width: r.w, Height: r.h };
            GdipDrawString(self.g, PCWSTR(text.as_ptr()), text.len() as i32, font, &layout, fmt, b as *mut GpBrush);
            GdipDeleteBrush(b as *mut GpBrush);
            GdipDeleteStringFormat(fmt);
            GdipDeleteFont(font);
            GdipDeleteFontFamily(fam);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteGraphics(self.g);
        }
    }
}

/// Image attributes that clamp edges, so scaled images don't get a faint border.
fn clamp_attrs() -> *mut GpImageAttributes {
    use std::sync::OnceLock;
    struct P(*mut GpImageAttributes);
    unsafe impl Send for P {}
    unsafe impl Sync for P {}
    static A: OnceLock<P> = OnceLock::new();
    A.get_or_init(|| unsafe {
        let mut a: *mut GpImageAttributes = std::ptr::null_mut();
        GdipCreateImageAttributes(&mut a);
        GdipSetImageAttributesWrapMode(a, WrapModeTileFlipXY, 0, false.into());
        P(a)
    })
    .0
}

// ------------------------------------------------------------------ off-screen rendering

/// A 32-bit top-down DIB section with a memory DC: the back buffer for windows and for screenshots.
pub struct Surface {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Surface {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
            let old = SelectObject(dc, bmp.into());
            Surface { dc, bmp, old, bits: bits as *mut u8, w, h }
        }
    }

    pub fn canvas(&self) -> Canvas {
        Canvas::from_hdc(self.dc, self.w, self.h)
    }

    /// Pixels as an opaque Image (GDI text leaves alpha at 0, so alpha is forced to 255).
    pub fn to_image(&self) -> Image {
        let len = (self.w * self.h * 4) as usize;
        let mut img = Image { w: self.w as u32, h: self.h as u32, px: unsafe { std::slice::from_raw_parts(self.bits, len).to_vec() } };
        img.make_opaque();
        img
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Render with `f` into an in-memory image (tests, screenshots, thumbnails of UI).
pub fn render_offscreen(w: i32, h: i32, f: impl FnOnce(&mut Canvas)) -> Image {
    let s = Surface::new(w, h);
    {
        let mut c = s.canvas();
        f(&mut c);
    }
    s.to_image()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_shapes_text_and_images_offscreen() {
        let img = render_offscreen(200, 80, |c| {
            c.clear(crate::theme::SURFACE);
            c.fill_round(RectF::new(10.0, 10.0, 60.0, 30.0), 6.0, crate::theme::SIGNAL);
            let f = Font::new(true, 20.0);
            c.text("Snip", &f, Rect::new(90, 10, 100, 30), crate::theme::TEXT, VCENTER);
            let bmp = Bitmap::from_image(&Image::filled(10, 10, [0, 0, 255, 255]));
            c.draw_bitmap(&bmp, RectF::new(10.0, 50.0, 20.0, 20.0), None, Interp::Nearest);
        });
        assert_eq!(img.get(40, 25), [0xFF, 0x8B, 0x2E, 255]); // blue fill (BGRA)
        assert_eq!(img.get(20, 60), [0, 0, 255, 255]); // red image
        let lit = (90..190).flat_map(|x| (10..40).map(move |y| (x, y))).filter(|&(x, y)| img.get(x, y)[1] > 128).count();
        assert!(lit > 50, "text pixels: {lit}");
    }

    #[test]
    fn empty_text_is_safe() {
        // Regression: an empty label (e.g. a thumbnail's size before it loads) crashed DrawTextW.
        let f = Font::new(false, 12.0);
        let _ = measure("", &f);
        render_offscreen(100, 40, |c| {
            for flags in [0, VCENTER | RIGHT, VCENTER | END_ELLIPSIS, WRAP] {
                c.text("", &f, Rect::new(0, 0, 100, 20), Color::rgb(255, 255, 255), flags);
            }
            c.text_aa("", "Segoe UI", 12.0, RectF::new(0.0, 0.0, 100.0, 20.0), Color::rgb(255, 255, 255), 0);
        });
    }

    #[test]
    fn scaling_keeps_colour() {
        let small = Image::filled(100, 50, [10, 200, 30, 255]).scaled_to_fit(20, 20);
        assert_eq!((small.w, small.h), (20, 10));
        let p = small.get(10, 5);
        assert!((p[1] as i32 - 200).abs() < 3, "{p:?}");
    }
}
