//! Port of ../ToastForm.cs.
//! Small corner card after a snip: thumbnail, "Copied" (or "Clipboard busy"), Mark up / Show in folder.
//! Auto-closes after a few seconds unless hovered. "Mark up" posts Command::OpenEditor.

use crate::app::{self, Command};
use crate::gfx::{self, Bitmap, Canvas, Cap, Font, Interp, Rect, RectF};
use crate::image::Image;
use crate::settings;
use crate::theme;
use crate::win;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileSaveDialog, IFileSaveDialog, SHCreateItemFromParsingName, IShellItem, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_LIFE: usize = 1;
const TIMER_FADE: usize = 2;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

struct Toast {
    full: Image,
    copied: bool,
    path: Option<PathBuf>,
    near: Rect,
    visible: bool,

    s: f32,
    w: i32,
    h: i32,
    title_font: Font,
    body_font: Font,
    link_font: Font,
    title_h: i32,
    body_h: i32,

    thumb_bmp: Bitmap,
    thumb_rect: Rect,
    close_rect: Rect,
    open_link: Rect,
    folder_link: Rect,

    hover: i32, // -1 none, 0 open, 1 folder, 2 close, 3 body
    alpha: u8,
    saving: bool,
}

impl Toast {
    fn new(img: &Image, copied: bool, path: Option<PathBuf>, near: Rect, visible: bool) -> Self {
        let s = 1.0;
        let title_font = Font::new(true, 16.0 * s);
        let body_font = Font::new(false, 13.0 * s);
        let link_font = Font::new(true, 13.0 * s);
        let thumb_bmp = Bitmap::from_image(&Image::new(1, 1));

        let mut t = Toast {
            full: img.clone(),
            copied,
            path,
            near,
            visible,
            s,
            w: 372,
            h: 100,
            title_font,
            body_font,
            link_font,
            title_h: 16,
            body_h: 13,
            thumb_bmp,
            thumb_rect: Rect::default(),
            close_rect: Rect::default(),
            open_link: Rect::default(),
            folder_link: Rect::default(),
            hover: -1,
            alpha: if visible { 0 } else { 255 },
            saving: false,
        };
        t.rebuild_layout(1.0);
        t
    }

    fn r(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    fn folder_text(&self) -> &'static str {
        if self.path.is_some() {
            "Show in folder"
        } else {
            "Save as\u{2026}"
        }
    }

    fn rebuild_layout(&mut self, scale: f32) {
        self.s = scale;
        self.title_font = Font::new(true, 16.0 * scale);
        self.body_font = Font::new(false, 13.0 * scale);
        self.link_font = Font::new(true, 13.0 * scale);
        self.title_h = gfx::measure("Ag", &self.title_font).1;
        self.body_h = gfx::measure("Ag", &self.body_font).1;

        self.w = self.r(372.0);
        self.h = self.r(100.0);
        self.thumb_rect = Rect::new(self.r(12.0), self.r(12.0), self.r(108.0), self.h - self.r(24.0));
        self.thumb_bmp = make_thumb(&self.full, self.thumb_rect.w, self.thumb_rect.h);
        self.close_rect = Rect::new(self.w - self.r(34.0), self.r(8.0), self.r(26.0), self.r(26.0));

        let tx = self.thumb_rect.right() + self.r(14.0);
        let (open_w, open_h) = gfx::measure("Mark up", &self.link_font);
        self.open_link = Rect::new(tx, self.h - self.r(14.0) - open_h, open_w, open_h);
        let (fw, fh) = gfx::measure(self.folder_text(), &self.link_font);
        self.folder_link = Rect::new(self.open_link.right() + self.r(14.0), self.open_link.y, fw, fh);
    }

    fn init_window(&mut self, hwnd: HWND) {
        unsafe {
            // Kept out of screenshots so it never lands in the next snip. SNIPPRO_DEMO=1 leaves it
            // visible to screen recorders (used to record the demo video).
            if std::env::var_os("SNIPPRO_DEMO").is_none() {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            let pref: u32 = DWMWCP_ROUND.0 as u32;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        }
        let s = win::scale(hwnd);
        if (s - self.s).abs() > f32::EPSILON {
            self.rebuild_layout(s);
            let area = working_area(self.near.center());
            let x = area.right() - self.w - self.r(16.0);
            let y = area.bottom() - self.h - self.r(16.0);
            unsafe {
                let _ = SetWindowPos(hwnd, None, x, y, self.w, self.h, SWP_NOACTIVATE | SWP_NOZORDER);
            }
        }
        if self.visible {
            unsafe {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
            }
            win::set_timer(hwnd, TIMER_FADE, 15);
            win::set_timer(hwnd, TIMER_LIFE, 5000);
        }
    }

    fn hit(&self, x: i32, y: i32) -> i32 {
        let pad = self.r(4.0);
        if self.open_link.inflate(pad, pad).contains(x, y) {
            return 0;
        }
        if self.folder_link.inflate(pad, pad).contains(x, y) {
            return 1;
        }
        if self.close_rect.contains(x, y) {
            return 2;
        }
        3
    }

    fn save_as(&mut self, hwnd: HWND) {
        self.saving = true;
        win::kill_timer(hwnd, TIMER_LIFE);
        if let Some(dest) = prompt_save_path(hwnd) {
            if let Err(e) = save_image(&self.full, &dest) {
                crate::logf!("toast save as failed: {e}");
            }
        }
        self.saving = false;
    }

    // ---------- painting ----------

    fn render(&self, c: &mut Canvas) {
        c.clear(theme::SURFACE);
        c.set_antialias(false);
        c.stroke_rect(
            RectF::new(0.5, 0.5, (self.w - 1) as f32, (self.h - 1) as f32),
            theme::EDGE,
            1.0,
        );

        c.draw_bitmap(&self.thumb_bmp, self.thumb_rect.f(), None, Interp::Nearest);
        c.stroke_rect(self.thumb_rect.f(), theme::SIGNAL, (1.5 * self.s).max(1.5));

        let tx = self.thumb_rect.right() + self.r(14.0);
        let title = if self.copied { "Copied" } else { "Clipboard busy" };
        c.text(
            title,
            &self.title_font,
            Rect::new(tx, self.r(14.0), self.close_rect.x - tx, self.title_h + self.r(4.0)),
            theme::TEXT,
            gfx::LEFT,
        );

        let sub = match &self.path {
            Some(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string(),
            None if self.copied => "Not saved to disk".to_string(),
            None => "Another app has it locked. Snip again.".to_string(),
        };
        let sub_rect = Rect::new(
            tx,
            self.r(14.0) + self.title_h + self.r(3.0),
            self.close_rect.x - tx + self.r(20.0),
            self.body_h + 2,
        );
        c.text(&sub, &self.body_font, sub_rect, theme::TEXT_DIM, gfx::LEFT | gfx::END_ELLIPSIS);

        self.draw_link(c, "Mark up", self.open_link, self.hover == 0);
        self.draw_link(c, self.folder_text(), self.folder_link, self.hover == 1);

        c.set_antialias(true);
        if self.hover == 2 {
            c.fill_round(self.close_rect.f(), self.r(6.0) as f32, theme::SURFACE_HOVER);
        }
        let cx = self.close_rect.x as f32 + self.close_rect.w as f32 / 2.0;
        let cy = self.close_rect.y as f32 + self.close_rect.h as f32 / 2.0;
        let a = 4.5 * self.s;
        let x_col = if self.hover == 2 { theme::TEXT } else { theme::TEXT_DIM };
        c.line(cx - a, cy - a, cx + a, cy + a, x_col, 1.5 * self.s, Cap::Flat);
        c.line(cx + a, cy - a, cx - a, cy + a, x_col, 1.5 * self.s, Cap::Flat);
        c.set_antialias(false);
    }

    fn draw_link(&self, c: &mut Canvas, text: &str, r: Rect, hover: bool) {
        c.text(text, &self.link_font, r, theme::SIGNAL, gfx::LEFT);
        if hover {
            c.line(
                r.x as f32,
                r.bottom() as f32,
                r.right() as f32,
                r.bottom() as f32,
                theme::SIGNAL,
                1.0,
                Cap::Flat,
            );
        }
    }
}

impl win::Handler for Toast {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                self.init_window(hwnd);
                Some(LRESULT(0))
            }
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_DPICHANGED => Some(LRESULT(0)),
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => win::paint(hwnd, |c| self.render(c)),
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    win::set_cursor_hand(matches!(self.hover, 0 | 1 | 2));
                    Some(LRESULT(1))
                } else {
                    None
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = win::mouse_pos(lp);
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    win::invalidate(hwnd);
                }
                if self.visible {
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE_MSG => {
                if self.hover != -1 {
                    self.hover = -1;
                    win::invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = win::mouse_pos(lp);
                match self.hit(x, y) {
                    0 | 3 => {
                        app::post(Command::OpenEditor {
                            image: self.full.clone(),
                            path: self.path.clone(),
                        });
                    }
                    1 => {
                        if let Some(ref p) = self.path {
                            crate::output::reveal(p);
                        } else {
                            self.save_as(hwnd);
                        }
                    }
                    _ => {}
                }
                win::post_close(hwnd);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_LIFE => {
                        if !self.saving {
                            let mut pt = POINT::default();
                            unsafe {
                                let _ = GetCursorPos(&mut pt);
                            }
                            let bounds = Rect::from_win(&win::window_rect(hwnd));
                            if !bounds.contains(pt.x, pt.y) {
                                win::post_close(hwnd);
                            }
                        }
                    }
                    TIMER_FADE => {
                        self.alpha = self.alpha.saturating_add(51);
                        unsafe {
                            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), self.alpha, LWA_ALPHA);
                        }
                        if self.alpha == 255 {
                            win::kill_timer(hwnd, TIMER_FADE);
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                win::destroy(hwnd);
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                win::kill_timer(hwnd, TIMER_LIFE);
                win::kill_timer(hwnd, TIMER_FADE);
                None
            }
            _ => None,
        }
    }
}

fn make_thumb(src: &Image, box_w: i32, box_h: i32) -> Bitmap {
    let bw = box_w.max(1);
    let bh = box_h.max(1);
    let mut dst = Bitmap::from_image(&Image::filled(bw as u32, bh as u32, [0x19, 0x15, 0x14, 255]));
    if src.w == 0 || src.h == 0 {
        return dst;
    }
    let src_bmp = Bitmap::from_image(src);
    let k = ((bw as f32 / src.w as f32).min(bh as f32 / src.h as f32)).min(1.0);
    let w = src.w as f32 * k;
    let h = src.h as f32 * k;
    let x = (bw as f32 - w) / 2.0;
    let y = (bh as f32 - h) / 2.0;
    {
        let mut c = dst.canvas();
        c.draw_bitmap(&src_bmp, RectF::new(x, y, w, h), None, Interp::Bicubic);
    }
    dst
}

fn working_area(pt: (i32, i32)) -> Rect {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: pt.0, y: pt.1 }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            Rect::from_win(&mi.rcWork)
        } else {
            Rect::new(0, 0, 1920, 1080)
        }
    }
}

fn prompt_save_path(owner: HWND) -> Option<PathBuf> {
    crate::image::com_init();
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let png_name = gfx::wide("PNG image");
        let png_spec = gfx::wide("*.png");
        let jpg_name = gfx::wide("JPEG image");
        let jpg_spec = gfx::wide("*.jpg");
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(png_name.as_ptr()),
                pszSpec: PCWSTR(png_spec.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(jpg_name.as_ptr()),
                pszSpec: PCWSTR(jpg_spec.as_ptr()),
            },
        ];
        let _ = dlg.SetFileTypes(&filters);
        let _ = dlg.SetDefaultExtension(PCWSTR(gfx::wide("png").as_ptr()));
        let t = GetLocalTime();
        let default_name = format!(
            "Snip Pro {:04}-{:02}-{:02} {:02}{:02}{:02}.png",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
        let _ = dlg.SetFileName(PCWSTR(gfx::wide(&default_name).as_ptr()));
        let folder = settings::default_folder();
        let folder_w = gfx::wide(&folder.to_string_lossy());
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(folder_w.as_ptr()), None) {
            let _ = dlg.SetFolder(&item);
        }
        if dlg.Show(Some(owner)).is_ok() {
            if let Ok(res) = dlg.GetResult() {
                if let Ok(pw) = res.GetDisplayName(SIGDN_FILESYSPATH) {
                    let s = pw.to_string().ok();
                    CoTaskMemFree(Some(pw.0 as *const _));
                    return s.map(PathBuf::from);
                }
            }
        }
    }
    None
}

fn save_image(img: &Image, path: &Path) -> windows::core::Result<()> {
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
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let path_w = gfx::wide(&path.to_string_lossy());
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(PCWSTR(path_w.as_ptr()), 0x40000000 /* GENERIC_WRITE */)?;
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
        frame.WritePixels(img.h, stride as u32, &mut buf)?;
        frame.Commit()?;
        enc.Commit()?;
        Ok(())
    }
}

pub(crate) fn create(img: &Image, copied: bool, path: Option<PathBuf>, near: Rect, visible: bool) -> HWND {
    let state = Toast::new(img, copied, path, near, visible);
    let area = working_area(near.center());
    let x = area.right() - state.w - state.r(16.0);
    let y = area.bottom() - state.h - state.r(16.0);
    let (w, h) = (state.w, state.h);

    let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
    if visible {
        ex_style |= WS_EX_LAYERED;
    }

    let hwnd = win::create(
        win::Create {
            class: "SnipPro.Toast",
            title: "Snip Pro",
            style: WS_POPUP,
            ex_style,
            rect: Some((x, y, w, h)),
            owner: None,
        },
        Box::new(state),
    );
    if win::is_window(hwnd) && visible {
        win::show(hwnd, SW_SHOWNOACTIVATE);
    }
    hwnd
}

pub fn show(img: &Image, copied: bool, path: Option<PathBuf>, near: Rect) -> HWND {
    create(img, copied, path, near, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::tests::QUEUE_LOCK;

    fn sample_image(w: u32, h: u32) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let grid = if x % 32 == 0 || y % 32 == 0 { 40 } else { 0 };
                img.set(
                    x,
                    y,
                    [
                        ((x * 2 + grid) % 256) as u8,
                        ((y * 2 + grid) % 256) as u8,
                        (((x + y) + grid) % 256) as u8,
                        255,
                    ],
                );
            }
        }
        img
    }

    #[test]
    fn mark_up_posts_open_editor() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let img = sample_image(240, 160);
        let path = PathBuf::from(r"C:\Temp\Snip Pro 2026-01-01 120000.png");
        let cmds = win::test_thread(move || {
            let hwnd = create(&img, true, Some(path.clone()), Rect::new(100, 100, 240, 160), false);
            assert!(!win::is_visible(hwnd));
            let click_pt = win::with::<Toast, _>(hwnd, |t| t.open_link.center()).unwrap();
            win::send(hwnd, WM_MOUSEMOVE, 0, win::make_lparam(click_pt.0, click_pt.1));
            win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(click_pt.0, click_pt.1));
            win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(click_pt.0, click_pt.1));
            win::pump();
            assert!(!win::is_window(hwnd));
            app::drain()
        });
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            Command::OpenEditor { image, path: p } => {
                assert_eq!((image.w, image.h), (240, 160));
                assert_eq!(p.as_deref(), Some(Path::new(r"C:\Temp\Snip Pro 2026-01-01 120000.png")));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn close_button_dismisses_without_opening_editor() {
        let _g = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app::drain();
        let img = sample_image(120, 80);
        let cmds = win::test_thread(move || {
            let hwnd = create(&img, false, None, Rect::new(0, 0, 120, 80), false);
            let close_pt = win::with::<Toast, _>(hwnd, |t| t.close_rect.center()).unwrap();
            win::send(hwnd, WM_MOUSEMOVE, 0, win::make_lparam(close_pt.0, close_pt.1));
            assert_eq!(win::with::<Toast, _>(hwnd, |t| t.hover), Some(2));
            win::send(hwnd, WM_MOUSELEAVE_MSG, 0, 0);
            assert_eq!(win::with::<Toast, _>(hwnd, |t| t.hover), Some(-1));
            win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(close_pt.0, close_pt.1));
            win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(close_pt.0, close_pt.1));
            win::pump();
            assert!(!win::is_window(hwnd));
            app::drain()
        });
        assert!(cmds.is_empty());
    }

    #[test]
    fn screenshots_for_review() {
        let Ok(dir) = std::env::var("SNIPPRO_SHOTS") else {
            return;
        };
        if dir.is_empty() {
            return;
        }
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let img = sample_image(320, 200);
        win::test_thread(move || {
            let hwnd = create(
                &img,
                true,
                Some(PathBuf::from(r"C:\Users\Demo\Pictures\Screenshots\Snip Pro 2026-12-13 053724.png")),
                Rect::new(100, 100, 320, 200),
                false,
            );
            let (w, h) = win::with::<Toast, _>(hwnd, |t| (t.w, t.h)).unwrap();
            let shot = gfx::render_offscreen(w, h, |c| {
                win::with::<Toast, _>(hwnd, |t| t.render(c));
            });
            shot.save_png(&dir.join("toast.png")).unwrap();

            // Also render the clipboard-busy + hovered state for review.
            win::with::<Toast, _>(hwnd, |t| {
                t.copied = false;
                t.path = None;
                t.rebuild_layout(t.s);
                t.hover = 0;
            });
            let shot_busy = gfx::render_offscreen(w, h, |c| {
                win::with::<Toast, _>(hwnd, |t| t.render(c));
            });
            shot_busy.save_png(&dir.join("toast-busy.png")).unwrap();

            win::destroy(hwnd);
        });
    }
}
