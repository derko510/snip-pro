//! The Snip Pro main window. Port of ../MainForm.cs.

use crate::app::{self, Command};
use crate::autostart;
use crate::gfx::{self, Cap, Canvas, Color, Font, Interp, Rect, RectF};
use crate::hotkey::HotkeyAction;
use crate::image::Image;
use crate::log;
use crate::output;
use crate::settings::{self, SnipMode};
use crate::theme;
use crate::win;
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const MAX_RECENT: usize = 60;
const MAX_UNSAVED: usize = 12;
const TIMER_NOTICE: usize = 1;
const WM_BG_MSG: u32 = WM_APP + 101;

const STYLE: WINDOW_STYLE = WS_OVERLAPPEDWINDOW;
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(0);

#[cfg(test)]
pub(crate) static APP_TEST_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static MAIN_HWND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Home,
    Settings,
}

#[derive(Clone)]
enum HitAction {
    ToSettings,
    ToHome,
    Snip,
    SetMode(SnipMode),
    OpenFolder,
    DismissNotice,
    MarkUp(usize),
    Copy(usize),
    Reveal(usize),
    ToggleAutoSave,
    ChooseFolder,
    ToggleOpenMarkup,
    ToggleShowPreview,
    OpenShortcuts,
    TogglePrintScreen,
    ToggleStartup,
    ToggleAdmin,
    ToggleTray,
    OpenLog,
    Quit,
}

struct HitRegion {
    r: Rect,
    id: String,
    action: HitAction,
}

pub(crate) struct RecentSnip {
    pub(crate) path: Option<PathBuf>,
    pub(crate) when: SystemTime,
    pub(crate) size: (u32, u32),
    pub(crate) thumb: Option<Rc<gfx::Bitmap>>,
    pub(crate) full: Option<Image>,
    pub(crate) thumb_failed: bool,
}

struct CacheEntry {
    when: SystemTime,
    size: (u32, u32),
    thumb: Option<Rc<gfx::Bitmap>>,
    thumb_failed: bool,
}

enum BgMsg {
    FileList { gen: u64, files: Vec<(PathBuf, SystemTime)> },
    Thumb { gen: u64, path: PathBuf, result: Option<(Image, u32, u32)> },
}

struct Fonts {
    brand: Font,
    hero: Font,
    head: Font,
    body: Font,
    small: Font,
    key: Font,
}

impl Fonts {
    fn new(s: f32) -> Self {
        Self {
            brand: Font::new(true, 16.0 * s),
            hero: Font::new(true, 30.0 * s),
            head: Font::new(true, 15.0 * s),
            body: Font::new(false, 14.0 * s),
            small: Font::new(false, 12.5 * s),
            key: Font::new(true, 13.0 * s),
        }
    }
}

pub(crate) struct MainWin {
    s: f32,
    fonts: Fonts,
    pub(crate) page: Page,
    pub(crate) recent: Vec<RecentSnip>,
    cache: HashMap<String, CacheEntry>,
    load_gen: Arc<AtomicU64>,
    load_done: Arc<AtomicBool>,
    bg_queue: Arc<Mutex<VecDeque<BgMsg>>>,
    hits: Vec<HitRegion>,
    hover: String,
    scroll: i32,
    max_scroll: i32,
    viewport: Rect,
    pub(crate) notice: String,
    allow_close: bool,
    tracking_leave: bool,
}

impl MainWin {
    fn new() -> Self {
        Self {
            s: 1.0,
            fonts: Fonts::new(1.0),
            page: Page::Home,
            recent: Vec::new(),
            cache: HashMap::new(),
            load_gen: Arc::new(AtomicU64::new(0)),
            load_done: Arc::new(AtomicBool::new(true)),
            bg_queue: Arc::new(Mutex::new(VecDeque::new())),
            hits: Vec::new(),
            hover: String::new(),
            scroll: 0,
            max_scroll: 0,
            viewport: Rect::default(),
            notice: String::new(),
            allow_close: false,
            tracking_leave: false,
        }
    }

    fn r(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    fn rescale(&mut self, hwnd: HWND, first: bool, client_override: Option<(i32, i32)>) {
        self.s = win::scale(hwnd);
        self.fonts = Fonts::new(self.s);
        if first {
            let (cw, ch) = client_override.unwrap_or((self.r(820.0), self.r(680.0)));
            let (ow, oh) = outer_size_for_client(hwnd, cw, ch);
            unsafe {
                let mut wa = RECT::default();
                let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
                let x = wa.left + ((wa.right - wa.left) - ow) / 2;
                let y = wa.top + ((wa.bottom - wa.top) - oh) / 2;
                let _ = SetWindowPos(hwnd, None, x, y, ow, oh, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        self.relayout(hwnd);
    }

    fn relayout(&mut self, hwnd: HWND) {
        let (w, h) = win::client_size(hwnd);
        if w > 0 && h > 0 {
            self.render(None, w, h);
        }
        win::invalidate(hwnd);
    }

    pub(crate) fn to_home(&mut self, hwnd: HWND) {
        self.page = Page::Home;
        self.scroll = 0;
        self.relayout(hwnd);
    }

    pub(crate) fn to_settings(&mut self, hwnd: HWND) {
        self.page = Page::Settings;
        self.scroll = 0;
        self.relayout(hwnd);
    }

    pub(crate) fn add_snip_item(&mut self, hwnd: HWND, img: &Image, path: Option<PathBuf>) {
        let thumb_img = img.scaled_to_fit(480, 300);
        let thumb = Rc::new(gfx::Bitmap::from_image(&thumb_img));
        let when = SystemTime::now();
        let size = (img.w, img.h);
        if let Some(ref p) = path {
            let key = path_key(p);
            self.recent.retain(|r| r.path.as_ref().map(|rp| path_key(rp) != key).unwrap_or(true));
            self.cache.insert(
                key,
                CacheEntry {
                    when,
                    size,
                    thumb: Some(Rc::clone(&thumb)),
                    thumb_failed: false,
                },
            );
        }
        self.recent.insert(
            0,
            RecentSnip {
                path: path.clone(),
                when,
                size,
                thumb: Some(thumb),
                full: if path.is_none() { Some(img.clone()) } else { None },
                thumb_failed: false,
            },
        );

        let mut unsaved_seen = 0usize;
        self.recent.retain(|r| {
            if r.path.is_none() {
                unsaved_seen += 1;
                unsaved_seen <= MAX_UNSAVED
            } else {
                true
            }
        });
        self.relayout(hwnd);
    }

    pub(crate) fn set_notice(&mut self, hwnd: HWND, text: &str, sticky: bool) {
        self.notice = text.to_string();
        win::kill_timer(hwnd, TIMER_NOTICE);
        if !sticky && !text.is_empty() {
            win::set_timer(hwnd, TIMER_NOTICE, 3500);
        }
        self.relayout(hwnd);
    }

    pub(crate) fn reload_recent(&mut self, hwnd: HWND) {
        let gen = self.load_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let done = Arc::new(AtomicBool::new(false));
        self.load_done = Arc::clone(&done);
        let load_gen_ref = Arc::clone(&self.load_gen);
        let queue = Arc::clone(&self.bg_queue);
        let folder = settings::get().save_folder;

        let cached: HashMap<String, SystemTime> = self
            .cache
            .iter()
            .filter(|(_, e)| e.thumb.is_some() || e.thumb_failed)
            .map(|(k, e)| (k.clone(), e.when))
            .collect();

        let hwnd_raw = hwnd.0 as isize;
        std::thread::spawn(move || {
            crate::image::com_init();
            let target_hwnd = HWND(hwnd_raw as *mut _);
            let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&folder) {
                for entry in rd.flatten() {
                    let path = entry.path();
                    if !is_image_path(&path) {
                        continue;
                    }
                    if let Ok(meta) = entry.metadata() {
                        if meta.is_file() {
                            if let Ok(modified) = meta.modified() {
                                files.push((path, modified));
                            }
                        }
                    }
                }
            }
            files.sort_by(|a, b| b.1.cmp(&a.1));
            files.truncate(MAX_RECENT);

            if load_gen_ref.load(Ordering::Relaxed) != gen {
                done.store(true, Ordering::Release);
                return;
            }
            {
                let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                q.push_back(BgMsg::FileList { gen, files: files.clone() });
            }
            win::post(target_hwnd, WM_BG_MSG, 0, 0);

            for (path, when) in files {
                if load_gen_ref.load(Ordering::Relaxed) != gen {
                    break;
                }
                if cached.get(&path_key(&path)) == Some(&when) {
                    continue;
                }
                let result = match Image::load(&path) {
                    Ok(img) => {
                        let (w, h) = (img.w, img.h);
                        let thumb = img.scaled_to_fit(480, 300);
                        Some((thumb, w, h))
                    }
                    Err(e) => {
                        crate::logf!("thumb {}: {e}", path.display());
                        None
                    }
                };
                if load_gen_ref.load(Ordering::Relaxed) != gen {
                    break;
                }
                {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    q.push_back(BgMsg::Thumb { gen, path, result });
                }
                win::post(target_hwnd, WM_BG_MSG, 0, 0);
            }
            done.store(true, Ordering::Release);
        });
    }

    fn process_bg_msgs(&mut self, hwnd: HWND) {
        let msgs: Vec<BgMsg> = {
            let mut q = self.bg_queue.lock().unwrap_or_else(|e| e.into_inner());
            q.drain(..).collect()
        };
        if msgs.is_empty() {
            return;
        }
        let cur_gen = self.load_gen.load(Ordering::Relaxed);
        let mut need_relayout = false;
        let mut need_invalidate = false;

        for msg in msgs {
            match msg {
                BgMsg::FileList { gen, files } => {
                    if gen != cur_gen {
                        continue;
                    }
                    self.apply_file_list(files);
                    need_relayout = true;
                }
                BgMsg::Thumb { gen, path, result } => {
                    if gen != cur_gen {
                        continue;
                    }
                    let key = path_key(&path);
                    match result {
                        Some((img, w, h)) => {
                            let bmp = Rc::new(gfx::Bitmap::from_image(&img));
                            if let Some(entry) = self.cache.get_mut(&key) {
                                if entry.thumb.is_none() {
                                    entry.thumb = Some(Rc::clone(&bmp));
                                    entry.size = (w, h);
                                }
                            }
                            for item in &mut self.recent {
                                if item.path.as_ref().map(|p| path_key(p) == key).unwrap_or(false) && item.thumb.is_none() {
                                    item.thumb = Some(Rc::clone(&bmp));
                                    item.size = (w, h);
                                }
                            }
                        }
                        None => {
                            if let Some(entry) = self.cache.get_mut(&key) {
                                entry.thumb_failed = true;
                            }
                            for item in &mut self.recent {
                                if item.path.as_ref().map(|p| path_key(p) == key).unwrap_or(false) {
                                    item.thumb_failed = true;
                                }
                            }
                        }
                    }
                    need_invalidate = true;
                }
            }
        }
        if need_relayout {
            self.relayout(hwnd);
        } else if need_invalidate {
            win::invalidate(hwnd);
        }
    }

    fn apply_file_list(&mut self, files: Vec<(PathBuf, SystemTime)>) {
        let unsaved: Vec<RecentSnip> = self.recent.drain(..).filter(|r| r.path.is_none()).collect();
        let mut list: Vec<RecentSnip> = Vec::with_capacity(files.len() + unsaved.len());

        for (path, when) in files {
            let key = path_key(&path);
            let entry = self.cache.entry(key).or_insert_with(|| CacheEntry {
                when,
                size: (0, 0),
                thumb: None,
                thumb_failed: false,
            });
            if entry.when != when && entry.thumb.is_none() && !entry.thumb_failed {
                entry.when = when;
            } else {
                entry.when = when;
            }
            list.push(RecentSnip {
                path: Some(path),
                when,
                size: entry.size,
                thumb: entry.thumb.clone(),
                full: None,
                thumb_failed: entry.thumb_failed,
            });
        }
        list.extend(unsaved);
        list.sort_by(|a, b| b.when.cmp(&a.when));
        self.recent = list;
    }

    fn load_full(item: &RecentSnip) -> Option<Image> {
        if let Some(ref full) = item.full {
            return Some(full.clone());
        }
        if let Some(ref p) = item.path {
            match Image::load(p) {
                Ok(img) => return Some(img),
                Err(e) => crate::logf!("open recent {}: {e}", p.display()),
            }
        }
        None
    }

    fn markup_item(&mut self, hwnd: HWND, idx: usize) {
        let Some(item) = self.recent.get(idx) else {
            return;
        };
        let path = item.path.clone();
        match Self::load_full(item) {
            Some(img) => app::post(Command::OpenEditor { image: img, path }),
            None => {
                self.set_notice(hwnd, "That snip isn't in the folder anymore.", false);
                self.reload_recent(hwnd);
            }
        }
    }

    fn copy_item(&mut self, hwnd: HWND, idx: usize) {
        let Some(item) = self.recent.get(idx) else {
            return;
        };
        match Self::load_full(item) {
            Some(img) => {
                // Tests must never overwrite the real clipboard.
                #[cfg(not(test))]
                let ok = output::copy_to_clipboard(&img);
                #[cfg(test)]
                let ok = { let _ = &img; true };
                self.set_notice(
                    hwnd,
                    if ok {
                        "Copied to the clipboard."
                    } else {
                        "Couldn't copy. Another app is holding the clipboard; try again."
                    },
                    false,
                );
            }
            None => {
                self.set_notice(hwnd, "That snip isn't in the folder anymore.", false);
                self.reload_recent(hwnd);
            }
        }
    }

    fn reveal_item(&self, idx: usize) {
        if let Some(item) = self.recent.get(idx) {
            if let Some(ref p) = item.path {
                output::reveal(p);
            }
        }
    }

    fn choose_folder(&mut self, hwnd: HWND) {
        let cur = settings::get().save_folder;
        if let Some(picked) = pick_folder(hwnd, &cur) {
            settings::update(|s| s.save_folder = picked);
            app::post(Command::SettingsChanged);
            self.reload_recent(hwnd);
            self.relayout(hwnd);
        }
    }

    pub(crate) fn scroll_by(&mut self, hwnd: HWND, dy: i32) {
        let next = (self.scroll + dy).clamp(0, self.max_scroll);
        if next != self.scroll {
            self.scroll = next;
            self.relayout(hwnd);
        }
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<&HitRegion> {
        for h in self.hits.iter().rev() {
            if !h.r.contains(x, y) {
                continue;
            }
            if !h.id.starts_with("hdr") && h.r.intersects(&self.viewport) && !self.viewport.contains(x, y) {
                continue;
            }
            return Some(h);
        }
        None
    }

    fn run_action(&mut self, hwnd: HWND, act: HitAction) {
        match act {
            HitAction::ToSettings => self.to_settings(hwnd),
            HitAction::ToHome => self.to_home(hwnd),
            HitAction::Snip => app::post(Command::SnipFromWindow(None)),
            HitAction::SetMode(m) => {
                settings::update(|s| s.set_mode(m));
                app::post(Command::SettingsChanged);
                self.relayout(hwnd);
            }
            HitAction::OpenFolder => {
                let folder = settings::get().save_folder;
                let _ = std::fs::create_dir_all(&folder);
                output::open(Path::new(&folder));
            }
            HitAction::DismissNotice => {
                self.notice.clear();
                win::kill_timer(hwnd, TIMER_NOTICE);
                self.relayout(hwnd);
            }
            HitAction::MarkUp(i) => self.markup_item(hwnd, i),
            HitAction::Copy(i) => self.copy_item(hwnd, i),
            HitAction::Reveal(i) => self.reveal_item(i),
            HitAction::ToggleAutoSave => {
                settings::update(|s| s.auto_save = !s.auto_save);
                app::post(Command::SettingsChanged);
                self.relayout(hwnd);
            }
            HitAction::ChooseFolder => self.choose_folder(hwnd),
            HitAction::ToggleOpenMarkup => {
                settings::update(|s| s.open_markup = !s.open_markup);
                app::post(Command::SettingsChanged);
                self.relayout(hwnd);
            }
            HitAction::ToggleShowPreview => {
                settings::update(|s| s.show_preview = !s.show_preview);
                app::post(Command::SettingsChanged);
                self.relayout(hwnd);
            }
            HitAction::OpenShortcuts => app::post(Command::OpenShortcuts),
            HitAction::TogglePrintScreen => {
                settings::update(|s| s.print_screen = !s.print_screen);
                app::post(Command::SettingsChanged);
                self.relayout(hwnd);
            }
            HitAction::ToggleStartup => {
                app::post(Command::ToggleStartup);
                self.relayout(hwnd);
            }
            HitAction::ToggleAdmin => app::post(Command::ToggleAdmin),
            HitAction::ToggleTray => {
                settings::update(|s| s.show_tray_icon = !s.show_tray_icon);
                app::post(Command::SettingsChanged);
                self.relayout(hwnd);
            }
            HitAction::OpenLog => output::open(&log::path()),
            HitAction::Quit => app::post(Command::Quit),
        }
    }

    fn hit(&mut self, r: Rect, id: impl Into<String>, action: HitAction) {
        self.hits.push(HitRegion { r, id: id.into(), action });
    }

    #[cfg(test)]
    pub(crate) fn hit_rect(&self, id: &str) -> Option<Rect> {
        self.hits.iter().find(|h| h.id == id).map(|h| h.r)
    }

    #[cfg(test)]
    pub(crate) fn has_hit(&self, id: &str) -> bool {
        self.hits.iter().any(|h| h.id == id)
    }

    // ---------------------------------------------------------------- layout + paint (single pass)

    pub(crate) fn render(&mut self, mut c: Option<&mut Canvas>, w: i32, h: i32) {
        self.hits.clear();
        let pad = self.r(28.0);
        if let Some(ref mut g) = c {
            g.clear(theme::SURFACE);
        }

        let hy = self.r(18.0);
        if self.page == Page::Home {
            if let Some(ref mut g) = c {
                self.draw_mark(g, Rect::new(pad, hy + self.r(4.0), self.r(22.0), self.r(22.0)));
                g.text(
                    "Snip Pro",
                    &self.fonts.brand,
                    Rect::new(pad + self.r(32.0), hy, self.r(200.0), self.r(30.0)),
                    theme::TEXT,
                    gfx::VCENTER,
                );
            }
            let gear = Rect::new(w - pad - self.r(104.0), hy, self.r(104.0), self.r(30.0));
            self.hit(gear, "hdr.settings", HitAction::ToSettings);
            if let Some(ref mut g) = c {
                self.ghost_button(g, gear, "Settings", "hdr.settings", false);
            }
        } else {
            let back = Rect::new(pad - self.r(10.0), hy, self.r(96.0), self.r(30.0));
            self.hit(back, "hdr.back", HitAction::ToHome);
            if let Some(ref mut g) = c {
                if self.hover == "hdr.back" {
                    g.fill_round(back.f(), self.r(6.0) as f32, theme::SURFACE_HOVER);
                }
                let col = if self.hover == "hdr.back" { theme::TEXT } else { theme::TEXT_DIM };
                let cx = back.x as f32 + self.r(16.0) as f32;
                let cy = back.y as f32 + back.h as f32 / 2.0;
                let a = self.r(5.0) as f32;
                g.polyline(
                    &[(cx + a / 2.0, cy - a), (cx - a / 2.0, cy), (cx + a / 2.0, cy + a)],
                    col,
                    1.8 * self.s,
                    Cap::Round,
                );
                g.text(
                    "Back",
                    &self.fonts.body,
                    Rect::new(back.x + self.r(30.0), back.y, self.r(60.0), back.h),
                    theme::TEXT,
                    gfx::VCENTER,
                );
                g.text(
                    "Settings",
                    &self.fonts.brand,
                    Rect::new(back.right() + self.r(8.0), hy, self.r(200.0), self.r(30.0)),
                    theme::TEXT,
                    gfx::VCENTER,
                );
            }
        }

        let top = hy + self.r(50.0);
        if self.page == Page::Home {
            self.render_home(c, w, h, pad, top);
        } else {
            self.render_settings(c, w, h, pad, top);
        }
    }

    fn render_home(&mut self, mut c: Option<&mut Canvas>, w: i32, h: i32, pad: i32, top: i32) {
        let st = settings::get();

        // New snip target.
        let target = Rect::new(pad, top, w - pad * 2, self.r(132.0));
        self.hit(target, "snip", HitAction::Snip);
        if let Some(ref mut g) = c {
            let hot = self.hover == "snip";
            if hot {
                g.fill_round(target.f(), self.r(4.0) as f32, theme::SIGNAL_WASH);
                g.stroke_rect_dashed(
                    RectF::new(target.x as f32, target.y as f32, (target.w - 1) as f32, (target.h - 1) as f32),
                    theme::SIGNAL.with_alpha(150),
                    self.s.max(1.0),
                    4.0,
                    4.0,
                );
            }
            draw_corners(g, target, if hot { self.r(26.0) } else { self.r(22.0) }, (2.5 * self.s).max(2.5));

            let tx = target.x + self.r(36.0);
            g.text(
                "New snip",
                &self.fonts.hero,
                Rect::new(tx, target.y + self.r(30.0), self.r(360.0), self.r(40.0)),
                theme::TEXT,
                gfx::LEFT,
            );
            g.text(
                "Drag across anything on screen. It's on your clipboard when you let go.",
                &self.fonts.body,
                Rect::new(tx, target.y + self.r(78.0), target.w - self.r(72.0), self.r(22.0)),
                theme::TEXT_DIM,
                gfx::END_ELLIPSIS,
            );

            let keys: Vec<String> = st
                .hotkey(HotkeyAction::Snip)
                .map(|hk| hk.parts())
                .unwrap_or_else(|| vec!["Ctrl".into(), "N".into()]);
            let mut kx = target.right() - self.r(32.0);
            for key in keys.iter().rev() {
                let (mw, _) = gfx::measure(key, &self.fonts.key);
                let kw = mw + self.r(20.0);
                kx -= kw;
                let kr = Rect::new(kx, target.y + self.r(34.0), kw, self.r(30.0));
                g.fill_round(kr.f(), self.r(6.0) as f32, theme::SURFACE_ACTIVE);
                g.stroke_round(kr.f(), self.r(6.0) as f32, theme::EDGE, 1.0);
                g.text(key, &self.fonts.key, kr, theme::TEXT, gfx::CENTER | gfx::VCENTER);
                kx -= self.r(6.0);
            }
        }

        // Mode segmented control + Open folder.
        let my = target.bottom() + self.r(18.0);
        let seg_w = self.r(112.0);
        let seg_h = self.r(34.0);
        let seg = Rect::new(pad, my, seg_w * SnipMode::ALL.len() as i32, seg_h);
        if let Some(ref mut g) = c {
            g.fill_round(seg.f(), self.r(8.0) as f32, theme::SURFACE);
            g.stroke_round(seg.f(), self.r(8.0) as f32, theme::EDGE, 1.0);
        }
        for (i, &mode) in SnipMode::ALL.iter().enumerate() {
            let r = Rect::new(seg.x + i as i32 * seg_w, my, seg_w, seg_h);
            let id = mode_hit_id(mode);
            self.hit(r, id, HitAction::SetMode(mode));
            if let Some(ref mut g) = c {
                let on = st.mode() == mode;
                let inner = r.inflate(-self.r(3.0), -self.r(3.0));
                if on {
                    g.fill_round(inner.f(), self.r(6.0) as f32, theme::SURFACE_ACTIVE);
                } else if self.hover == id {
                    g.fill_round(inner.f(), self.r(6.0) as f32, theme::SURFACE_HOVER);
                }
                g.text(
                    mode.label(),
                    &self.fonts.body,
                    r,
                    if on { theme::TEXT } else { theme::TEXT_DIM },
                    gfx::CENTER | gfx::VCENTER,
                );
                if on {
                    g.fill_rect(
                        RectF::new(
                            (inner.x + inner.w / 2 - self.r(10.0)) as f32,
                            (inner.bottom() - self.r(3.0)) as f32,
                            self.r(20.0) as f32,
                            self.r(2.0).max(2) as f32,
                        ),
                        theme::SIGNAL,
                    );
                }
            }
        }
        let folder_btn = Rect::new(w - pad - self.r(124.0), my, self.r(124.0), seg_h);
        self.hit(folder_btn, "folder", HitAction::OpenFolder);
        if let Some(ref mut g) = c {
            self.ghost_button(g, folder_btn, "Open folder", "folder", false);
        }

        // Notice line.
        let mut ry = seg.bottom() + self.r(30.0);
        if !self.notice.is_empty() {
            let nr = Rect::new(pad, seg.bottom() + self.r(14.0), w - pad * 2, self.r(34.0));
            self.hit(nr, "notice", HitAction::DismissNotice);
            if let Some(ref mut g) = c {
                g.fill_round(nr.f(), self.r(6.0) as f32, theme::SIGNAL_WASH);
                g.fill_rect(
                    RectF::new(nr.x as f32, (nr.y + self.r(8.0)) as f32, self.r(3.0).max(2) as f32, (nr.h - self.r(16.0)) as f32),
                    theme::SIGNAL,
                );
                g.text(
                    &self.notice,
                    &self.fonts.body,
                    Rect::new(nr.x + self.r(16.0), nr.y, nr.w - self.r(32.0), nr.h),
                    theme::TEXT,
                    gfx::VCENTER | gfx::END_ELLIPSIS,
                );
            }
            ry = nr.bottom() + self.r(22.0);
        }

        // Recent snips header + footer.
        if let Some(ref mut g) = c {
            g.text(
                "Recent snips",
                &self.fonts.head,
                Rect::new(pad, ry, self.r(300.0), self.r(22.0)),
                theme::TEXT,
                gfx::VCENTER,
            );
            if !st.auto_save {
                g.text(
                    "Saving is off, so only this session's snips show here.",
                    &self.fonts.small,
                    Rect::new(pad + self.r(120.0), ry, w - pad * 2 - self.r(120.0), self.r(22.0)),
                    theme::TEXT_DIM,
                    gfx::VCENTER | gfx::RIGHT | gfx::END_ELLIPSIS,
                );
            }
        }

        let foot_h = self.r(40.0);
        self.viewport = Rect::new(0, ry + self.r(34.0), w, (h - (ry + self.r(34.0)) - foot_h).max(0));
        if let Some(ref mut g) = c {
            let key = st.snip_key_text();
            g.text(
                &format!("Closing this window keeps {key} ready. Quit from Settings."),
                &self.fonts.small,
                Rect::new(pad, h - foot_h, w - pad * 2, foot_h - self.r(8.0)),
                theme::TEXT_DIM,
                gfx::VCENTER | gfx::END_ELLIPSIS,
            );
        }

        if self.recent.is_empty() {
            self.max_scroll = 0;
            self.scroll = 0;
            if let Some(ref mut g) = c {
                let key = st.hotkey(HotkeyAction::Snip).map(|hk| hk.to_string()).unwrap_or_else(|| "Ctrl+N".to_string());
                g.text(
                    &format!("No snips yet. Press {key} or click New snip, and they'll show up here."),
                    &self.fonts.body,
                    Rect::new(pad, self.viewport.y + self.r(8.0), w - pad * 2, self.r(24.0)),
                    theme::TEXT_DIM,
                    gfx::END_ELLIPSIS,
                );
            }
            return;
        }

        let gap = self.r(16.0);
        let min_tile = self.r(176.0);
        let avail = w - pad * 2;
        let cols = ((avail + gap) / (min_tile + gap)).max(2);
        let tile_w = (avail - gap * (cols - 1)) / cols;
        let img_h = (tile_w as f32 * 0.62) as i32;
        let cap_h = self.r(30.0);
        let tile_h = img_h + cap_h;
        let rows = (self.recent.len() as i32 + cols - 1) / cols;
        let content_h = rows * tile_h + (rows - 1) * gap + self.r(8.0);
        self.max_scroll = (content_h - self.viewport.h).max(0);
        self.scroll = self.scroll.clamp(0, self.max_scroll);

        if let Some(ref mut g) = c {
            g.push_clip(self.viewport);
        }
        let today = local_today();
        let count = self.recent.len();
        for i in 0..count {
            let col = i as i32 % cols;
            let row = i as i32 / cols;
            let tile = Rect::new(
                pad + col * (tile_w + gap),
                self.viewport.y + row * (tile_h + gap) - self.scroll,
                tile_w,
                tile_h,
            );
            if tile.bottom() < self.viewport.y || tile.y > self.viewport.bottom() {
                continue;
            }
            let img_r = Rect::new(tile.x, tile.y, tile_w, img_h);
            let id = format!("tile.{i}");
            self.hit(img_r, id.clone(), HitAction::MarkUp(i));
            let hot = self.hover == id || self.hover.starts_with(&format!("{id}."));

            let copy_w = gfx::measure("Copy", &self.fonts.small).0 + self.r(28.0);
            let copy_r = Rect::new(img_r.right() - self.r(8.0) - copy_w, img_r.bottom() - self.r(8.0) - self.r(28.0), copy_w, self.r(28.0));
            let mut show_text = "Show in folder";
            let mut show_w = gfx::measure(show_text, &self.fonts.small).0 + self.r(28.0);
            if copy_w + show_w + self.r(22.0) > img_r.w {
                show_text = "Folder";
                show_w = gfx::measure(show_text, &self.fonts.small).0 + self.r(28.0);
            }
            let has_path = self.recent[i].path.is_some();
            let show_r = if has_path {
                Some(Rect::new(copy_r.x - self.r(6.0) - show_w, copy_r.y, show_w, self.r(28.0)))
            } else {
                None
            };
            if hot {
                self.hit(copy_r, format!("{id}.copy"), HitAction::Copy(i));
                if let Some(sr) = show_r {
                    self.hit(sr, format!("{id}.show"), HitAction::Reveal(i));
                }
            }

            if let Some(ref mut g) = c {
                g.fill_round(img_r.f(), self.r(8.0) as f32, theme::SURFACE_HOVER);
                let item = &self.recent[i];
                if let Some(ref bmp) = item.thumb {
                    let inner = img_r.inflate(-self.r(6.0), -self.r(6.0));
                    let k = (inner.w as f32 / bmp.w as f32).min(inner.h as f32 / bmp.h as f32);
                    let dw = bmp.w as f32 * k;
                    let dh = bmp.h as f32 * k;
                    let dst = RectF::new(
                        inner.x as f32 + (inner.w as f32 - dw) / 2.0,
                        inner.y as f32 + (inner.h as f32 - dh) / 2.0,
                        dw,
                        dh,
                    );
                    g.draw_bitmap(bmp, dst, None, Interp::Bilinear);
                } else if item.thumb_failed {
                    g.text("Can't preview", &self.fonts.small, img_r, theme::TEXT_DIM, gfx::CENTER | gfx::VCENTER);
                }
                if hot {
                    g.stroke_round(img_r.f(), self.r(8.0) as f32, theme::SIGNAL, (1.5 * self.s).max(1.5));
                    self.pill_button(g, copy_r, "Copy", &format!("{id}.copy"));
                    if let Some(sr) = show_r {
                        self.pill_button(g, sr, show_text, &format!("{id}.show"));
                    }
                }
                let cap = Rect::new(tile.x + self.r(2.0), img_r.bottom() + self.r(6.0), tile_w - self.r(4.0), self.r(20.0));
                g.text(&format_when(item.when, today), &self.fonts.small, cap, theme::TEXT, gfx::VCENTER | gfx::END_ELLIPSIS);
                let right = if item.path.is_none() {
                    "Not saved".to_string()
                } else if item.size.0 == 0 || item.size.1 == 0 {
                    String::new()
                } else {
                    format!("{} \u{00D7} {}", item.size.0, item.size.1)
                };
                g.text(&right, &self.fonts.small, cap, theme::TEXT_DIM, gfx::VCENTER | gfx::RIGHT);
            }
        }
        if let Some(ref mut g) = c {
            g.pop_clip();
            self.draw_scrollbar(g, w, content_h);
        }
    }

    fn render_settings(&mut self, mut c: Option<&mut Canvas>, w: i32, h: i32, pad: i32, top: i32) {
        let st = settings::get();
        let snip_key = st.snip_key_text();

        struct Row {
            group: Option<&'static str>,
            id: &'static str,
            label: &'static str,
            sub: String,
            on: Option<bool>,
            button: Option<&'static str>,
            act: HitAction,
        }

        let rows = [
            Row {
                group: Some("After you snip"),
                id: "set.autosave",
                label: "Save snips automatically",
                sub: "Every snip is also saved as a PNG.".into(),
                on: Some(st.auto_save),
                button: None,
                act: HitAction::ToggleAutoSave,
            },
            Row {
                group: None,
                id: "set.folder",
                label: "Save to",
                sub: st.save_folder.clone(),
                on: None,
                button: Some("Change"),
                act: HitAction::ChooseFolder,
            },
            Row {
                group: None,
                id: "set.markup",
                label: "Open markup after each snip",
                sub: "Go straight to the pen, arrows and crop.".into(),
                on: Some(st.open_markup),
                button: None,
                act: HitAction::ToggleOpenMarkup,
            },
            Row {
                group: None,
                id: "set.preview",
                label: "Show a preview in the corner",
                sub: "A small card after each snip, with Mark up and Show in folder.".into(),
                on: Some(st.show_preview),
                button: None,
                act: HitAction::ToggleShowPreview,
            },
            Row {
                group: Some("Keys"),
                id: "set.shortcuts",
                label: "Keyboard shortcuts",
                sub: format!("New snip: {snip_key}"),
                on: None,
                button: Some("Change"),
                act: HitAction::OpenShortcuts,
            },
            Row {
                group: None,
                id: "set.prtsc",
                label: "Print Screen key also snips",
                sub: "Takes over the Print Screen key too.".into(),
                on: Some(st.print_screen),
                button: None,
                act: HitAction::TogglePrintScreen,
            },
            Row {
                group: Some("Snip Pro"),
                id: "set.startup",
                label: "Start with Windows",
                sub: format!("Keeps {snip_key} working after you restart."),
                on: Some(app::startup_on()),
                button: None,
                act: HitAction::ToggleStartup,
            },
            Row {
                group: None,
                id: "set.admin",
                label: "Work over admin windows",
                sub: "Restarts Snip Pro with admin rights so it can snip over elevated apps.".into(),
                on: Some(autostart::is_elevated()),
                button: None,
                act: HitAction::ToggleAdmin,
            },
            Row {
                group: None,
                id: "set.tray",
                label: "Show icon in the notification area",
                sub: "A small icon by the clock, for quick access.".into(),
                on: Some(st.show_tray_icon),
                button: None,
                act: HitAction::ToggleTray,
            },
            Row {
                group: None,
                id: "set.log",
                label: "Log file",
                sub: "What Snip Pro did, for when something goes wrong.".into(),
                on: None,
                button: Some("Open"),
                act: HitAction::OpenLog,
            },
            Row {
                group: None,
                id: "set.quit",
                label: "Quit Snip Pro",
                sub: format!("{snip_key} goes back to Windows until you open Snip Pro again."),
                on: None,
                button: Some("Quit"),
                act: HitAction::Quit,
            },
        ];

        self.viewport = Rect::new(0, top, w, (h - top).max(0));
        let mut y = top + self.r(4.0) - self.scroll;
        let row_h = self.r(62.0);
        let x0 = pad;
        let x1 = w - pad;

        if let Some(ref mut g) = c {
            g.push_clip(self.viewport);
        }
        let mut first_in_group = true;
        for row in rows {
            if let Some(group) = row.group {
                if y > top + self.r(10.0) {
                    y += self.r(18.0);
                }
                if let Some(ref mut g) = c {
                    g.text(group, &self.fonts.head, Rect::new(x0, y, self.r(300.0), self.r(24.0)), theme::SIGNAL, gfx::VCENTER);
                }
                y += self.r(32.0);
                first_in_group = true;
            }

            let r_rect = Rect::new(x0, y, x1 - x0, row_h);
            if !first_in_group {
                if let Some(ref mut g) = c {
                    g.line(x0 as f32, y as f32, x1 as f32, y as f32, theme::EDGE, 1.0, Cap::Flat);
                }
            }
            first_in_group = false;

            let control = if let Some(on) = row.on {
                let ctrl = Rect::new(x1 - self.r(46.0), r_rect.y + (row_h - self.r(24.0)) / 2, self.r(46.0), self.r(24.0));
                self.hit(r_rect, row.id, row.act);
                if let Some(ref mut g) = c {
                    if self.hover == row.id {
                        g.fill_round(
                            RectF::new(
                                (r_rect.x - self.r(10.0)) as f32,
                                (r_rect.y + self.r(3.0)) as f32,
                                (r_rect.w + self.r(20.0)) as f32,
                                (r_rect.h - self.r(6.0)) as f32,
                            ),
                            self.r(8.0) as f32,
                            theme::SURFACE_HOVER,
                        );
                    }
                    self.draw_switch(g, ctrl, on);
                }
                ctrl
            } else {
                let btn_label = row.button.unwrap_or("");
                let bw = gfx::measure(btn_label, &self.fonts.body).0 + self.r(40.0);
                let ctrl = Rect::new(x1 - bw, r_rect.y + (row_h - self.r(32.0)) / 2, bw, self.r(32.0));
                self.hit(ctrl, row.id, row.act);
                if let Some(ref mut g) = c {
                    self.ghost_button(g, ctrl, btn_label, row.id, true);
                }
                ctrl
            };

            if let Some(ref mut g) = c {
                let tw = control.x - x0 - self.r(20.0);
                g.text(row.label, &self.fonts.body, Rect::new(x0, r_rect.y + self.r(11.0), tw, self.r(20.0)), theme::TEXT, gfx::END_ELLIPSIS);
                let sub_flags = if row.id == "set.folder" { gfx::PATH_ELLIPSIS } else { gfx::END_ELLIPSIS };
                g.text(&row.sub, &self.fonts.small, Rect::new(x0, r_rect.y + self.r(33.0), tw, self.r(18.0)), theme::TEXT_DIM, sub_flags);
            }

            y += row_h;
        }
        y += self.r(24.0);
        let content_h = y + self.scroll - top;
        self.max_scroll = (content_h - self.viewport.h).max(0);
        if self.scroll > self.max_scroll {
            self.scroll = self.max_scroll;
        }
        if let Some(ref mut g) = c {
            g.pop_clip();
            self.draw_scrollbar(g, w, content_h);
        }
    }

    // ---------------------------------------------------------------- drawing helpers

    fn ghost_button(&self, g: &mut Canvas, r: Rect, text: &str, id: &str, outlined: bool) {
        let hot = self.hover == id;
        if hot {
            g.fill_round(r.f(), self.r(6.0) as f32, theme::SURFACE_ACTIVE);
        }
        if outlined {
            let edge = if hot { Color::rgb(0x44, 0x44, 0x4A) } else { theme::EDGE };
            g.stroke_round(r.f(), self.r(6.0) as f32, edge, 1.0);
        }
        let tc = if hot || outlined { theme::TEXT } else { theme::TEXT_DIM };
        g.text(text, &self.fonts.body, r, tc, gfx::CENTER | gfx::VCENTER);
    }

    fn pill_button(&self, g: &mut Canvas, r: Rect, text: &str, id: &str) {
        let hot = self.hover == id;
        let bg = if hot { theme::SIGNAL } else { Color::rgba(0x10, 0x10, 0x12, 230) };
        g.fill_round(r.f(), self.r(6.0) as f32, bg);
        g.text(text, &self.fonts.small, r, if hot { theme::SIGNAL_INK } else { theme::TEXT }, gfx::CENTER | gfx::VCENTER);
    }

    fn draw_switch(&self, g: &mut Canvas, r: Rect, on: bool) {
        let radius = r.h as f32 / 2.0;
        g.fill_round(r.f(), radius, if on { theme::SIGNAL } else { theme::SURFACE_ACTIVE });
        if !on {
            g.stroke_round(r.f(), radius, theme::EDGE_STRONG, 1.0);
        }
        let d = (r.h - self.r(8.0)) as f32;
        let pad = self.r(4.0) as f32;
        let kx = if on { r.right() as f32 - pad - d } else { r.x as f32 + pad };
        let ky = r.y as f32 + pad;
        g.fill_ellipse(RectF::new(kx, ky, d, d), if on { theme::SIGNAL_INK } else { theme::TEXT_DIM });
    }

    fn draw_scrollbar(&self, g: &mut Canvas, w: i32, content_h: i32) {
        if self.max_scroll <= 0 || self.viewport.h <= 0 {
            return;
        }
        let track_h = self.viewport.h - self.r(8.0);
        let thumb_h = (track_h * self.viewport.h / content_h.max(1)).max(self.r(30.0));
        let y = self.viewport.y + self.r(4.0) + (track_h - thumb_h) * self.scroll / self.max_scroll;
        g.fill_round(
            RectF::new((w - self.r(9.0)) as f32, y as f32, self.r(4.0) as f32, thumb_h as f32),
            self.r(2.0) as f32,
            theme::EDGE_STRONG,
        );
    }

    fn draw_mark(&self, g: &mut Canvas, r: Rect) {
        draw_corners(g, r, r.w / 3, (2.0 * self.s).max(2.0));
        let d = r.w as f32 * 0.24;
        g.fill_ellipse(
            RectF::new(r.x as f32 + (r.w as f32 - d) / 2.0, r.y as f32 + (r.h as f32 - d) / 2.0, d, d),
            theme::TEXT,
        );
    }
}

impl win::Handler for MainWin {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => win::paint(hwnd, |c| {
                let (w, h) = (c.w, c.h);
                self.render(Some(c), w, h);
            }),
            WM_SIZE => {
                if wp.0 != SIZE_MINIMIZED as usize {
                    self.relayout(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                let suggested = unsafe { &*(lp.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.rescale(hwnd, false, None);
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                let (mw, mh) = outer_size_for_client(hwnd, self.r(560.0), self.r(520.0));
                mmi.ptMinTrackSize = POINT { x: mw, y: mh };
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    win::set_cursor_hand(!self.hover.is_empty());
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
                let id = self.hit_at(x, y).map(|h| h.id.clone()).unwrap_or_default();
                if id != self.hover {
                    self.hover = id;
                    win::set_cursor_hand(!self.hover.is_empty());
                    self.relayout(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                if !self.hover.is_empty() {
                    self.hover.clear();
                    self.relayout(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = win::mouse_pos(lp);
                if let Some(act) = self.hit_at(x, y).map(|h| h.action.clone()) {
                    self.run_action(hwnd, act);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                self.scroll_by(hwnd, -delta * self.r(70.0) / 120);
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                let vk = wp.0 as u16;
                if vk == b'N' as u16 && win::key_down(VK_CONTROL.0) {
                    app::post(Command::SnipFromWindow(None));
                    return Some(LRESULT(0));
                }
                if vk == VK_ESCAPE.0 && self.page == Page::Settings {
                    self.to_home(hwnd);
                    return Some(LRESULT(0));
                }
                if vk == VK_NEXT.0 {
                    self.scroll_by(hwnd, self.viewport.h * 3 / 4);
                    return Some(LRESULT(0));
                }
                if vk == VK_PRIOR.0 {
                    self.scroll_by(hwnd, -self.viewport.h * 3 / 4);
                    return Some(LRESULT(0));
                }
                if vk == VK_HOME.0 {
                    self.scroll_by(hwnd, -self.scroll);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_TIMER => {
                if wp.0 == TIMER_NOTICE {
                    win::kill_timer(hwnd, TIMER_NOTICE);
                    self.notice.clear();
                    self.relayout(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_BG_MSG => {
                self.process_bg_msgs(hwnd);
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                if !self.allow_close {
                    win::show(hwnd, SW_HIDE);
                    self.to_home(hwnd);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_DESTROY => {
                self.load_gen.fetch_add(1, Ordering::Relaxed);
                MAIN_HWND.with(|c| {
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

fn draw_corners(g: &mut Canvas, r: Rect, arm: i32, w: f32) {
    let h = w / 2.0;
    let a = r.x as f32 + h;
    let b = r.right() as f32 - h;
    let t = r.y as f32 + h;
    let u = r.bottom() as f32 - h;
    let arm = arm as f32;
    g.polyline(&[(a, t + arm), (a, t), (a + arm, t)], theme::SIGNAL, w, Cap::Square);
    g.polyline(&[(b - arm, t), (b, t), (b, t + arm)], theme::SIGNAL, w, Cap::Square);
    g.polyline(&[(b, u - arm), (b, u), (b - arm, u)], theme::SIGNAL, w, Cap::Square);
    g.polyline(&[(a + arm, u), (a, u), (a, u - arm)], theme::SIGNAL, w, Cap::Square);
}

fn mode_hit_id(m: SnipMode) -> &'static str {
    match m {
        SnipMode::Rectangle => "mode.Rectangle",
        SnipMode::Window => "mode.Window",
        SnipMode::FullScreen => "mode.FullScreen",
    }
}

fn is_image_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    ext.eq_ignore_ascii_case("png") || ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg")
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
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

fn pick_folder(hwnd: HWND, current: &str) -> Option<String> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let title = gfx::wide("Save snips to");
        dlg.SetTitle(PCWSTR(title.as_ptr())).ok()?;
        if !current.is_empty() {
            let cur_w = gfx::wide(current);
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(cur_w.as_ptr()), None) {
                let _ = dlg.SetFolder(&item);
            }
        }
        if dlg.Show(Some(hwnd)).is_err() {
            return None;
        }
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        if s.is_empty() { None } else { Some(s) }
    }
}

fn local_today() -> (u16, u16, u16) {
    let st = unsafe { GetLocalTime() };
    (st.wYear, st.wMonth, st.wDay)
}

fn system_time_to_local(t: SystemTime) -> SYSTEMTIME {
    let dur = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let ticks = dur.as_secs().saturating_mul(10_000_000) + (dur.subsec_nanos() as u64 / 100) + 116_444_736_000_000_000;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return utc;
        }
    }
    local
}

/// Days since 0000-03-01 (Howard Hinnant's civil-from-days inverse) for exact day difference.
fn days_from_civil(y: i32, m: u16, d: u16) -> i32 {
    let m = m as i32;
    let d = d as i32;
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe
}

fn format_when(t: SystemTime, today: (u16, u16, u16)) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let local = system_time_to_local(t);
    let h12 = match local.wHour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if local.wHour < 12 { "AM" } else { "PM" };
    let time = format!("{h12}:{:02} {ampm}", local.wMinute);

    let d_item = days_from_civil(local.wYear as i32, local.wMonth, local.wDay);
    let d_today = days_from_civil(today.0 as i32, today.1, today.2);
    if d_item == d_today {
        format!("Today, {time}")
    } else if d_item + 1 == d_today {
        format!("Yesterday, {time}")
    } else {
        let mon = MONTHS.get((local.wMonth as usize).saturating_sub(1)).copied().unwrap_or("Jan");
        if local.wYear == today.0 {
            format!("{mon} {}, {time}", local.wDay)
        } else {
            format!("{mon} {}, {}, {time}", local.wDay, local.wYear)
        }
    }
}

#[cfg(test)]
pub(crate) fn create_hidden(client_w: i32, client_h: i32) -> HWND {
    let hwnd = win::create(
        win::Create {
            class: "SnipPro.Main",
            title: "Snip Pro",
            style: STYLE,
            ex_style: EX_STYLE,
            rect: Some((0, 0, client_w, client_h)),
            owner: None,
        },
        Box::new(MainWin::new()),
    );
    if !hwnd.is_invalid() {
        win::dark_frame(hwnd, true);
        win::with::<MainWin, _>(hwnd, |w| w.rescale(hwnd, true, Some((client_w, client_h))));
    }
    hwnd
}

/// Show (creating if needed) and bring to front.
pub fn show() {
    let existing = MAIN_HWND.with(|c| c.get());
    if win::is_window(existing) {
        if !win::is_visible(existing) {
            win::with::<MainWin, _>(existing, |w| w.reload_recent(existing));
        }
        win::bring_to_front(existing);
        return;
    }
    let hwnd = win::create(
        win::Create {
            class: "SnipPro.Main",
            title: "Snip Pro",
            style: STYLE,
            ex_style: EX_STYLE,
            rect: Some((0, 0, 820, 680)),
            owner: None,
        },
        Box::new(MainWin::new()),
    );
    if !hwnd.is_invalid() {
        MAIN_HWND.with(|c| c.set(hwnd));
        win::dark_frame(hwnd, true);
        win::with::<MainWin, _>(hwnd, |w| {
            w.rescale(hwnd, true, None);
            w.reload_recent(hwnd);
        });
        win::bring_to_front(hwnd);
    }
}

/// Hide (before a snip started from the window).
pub fn hide() {
    let h = MAIN_HWND.with(|c| c.get());
    if win::is_window(h) {
        win::show(h, SW_HIDE);
    }
}

pub fn is_visible() -> bool {
    let h = MAIN_HWND.with(|c| c.get());
    win::is_visible(h)
}

/// A snip finished: put it first in Recent snips.
pub fn add_snip(img: &Image, path: Option<PathBuf>) {
    let h = MAIN_HWND.with(|c| c.get());
    if win::is_window(h) {
        win::with::<MainWin, _>(h, |w| w.add_snip_item(h, img, path));
    }
}

/// A line under the snip target ("Copied to the clipboard.", errors). Sticky stays until clicked.
pub fn show_notice(text: &str, sticky: bool) {
    let h = MAIN_HWND.with(|c| c.get());
    if win::is_window(h) {
        win::with::<MainWin, _>(h, |w| w.set_notice(h, text, sticky));
    }
}

/// Repaint (settings changed elsewhere).
pub fn refresh() {
    let h = MAIN_HWND.with(|c| c.get());
    if win::is_window(h) {
        win::with::<MainWin, _>(h, |w| w.relayout(h));
    }
}

/// Destroy for real (app exit).
pub fn destroy() {
    let h = MAIN_HWND.with(|c| c.get());
    if win::is_window(h) {
        win::with::<MainWin, _>(h, |w| w.allow_close = true);
        win::destroy(h);
        MAIN_HWND.with(|c| c.set(HWND::default()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::time::Duration;

    fn open_test(dir: &Path, w: i32, h: i32) -> HWND {
        let mut s = Settings::default();
        s.hotkey_snip = "Win+Shift+S".into();
        s.save_folder = dir.to_string_lossy().into_owned();
        settings::set_for_test(s);
        let hwnd = create_hidden(w, h);
        win::pump();
        hwnd
    }

    fn center_of(hwnd: HWND, id: &str) -> (i32, i32) {
        let r = win::with::<MainWin, _>(hwnd, |w| w.hit_rect(id)).flatten();
        let r = r.unwrap_or_else(|| panic!("missing hit id '{id}'"));
        r.center()
    }

    fn move_to(hwnd: HWND, pt: (i32, i32)) {
        win::send(hwnd, WM_MOUSEMOVE, 0, win::make_lparam(pt.0, pt.1));
    }

    fn click(hwnd: HWND, pt: (i32, i32)) {
        win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(pt.0, pt.1));
    }

    fn load_recent(hwnd: HWND) {
        let done = win::with::<MainWin, _>(hwnd, |w| {
            w.reload_recent(hwnd);
            Arc::clone(&w.load_done)
        })
        .unwrap();
        let start = std::time::Instant::now();
        while !done.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(15) {
            win::pump();
            std::thread::sleep(Duration::from_millis(10));
        }
        win::pump();
    }

    fn render_offscreen(hwnd: HWND) -> Image {
        let (w, h) = win::client_size(hwnd);
        gfx::render_offscreen(w, h, |c| {
            win::with::<MainWin, _>(hwnd, |mw| mw.render(Some(c), w, h));
        })
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("snippro-test-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::create_dir_all(&p);
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn clicking_new_snip_starts_a_snip() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("click-snip");
        let _ = app::drain();
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            let pt = center_of(hwnd, "snip");
            click(hwnd, pt);
            let cmds = app::drain();
            assert!(matches!(cmds.as_slice(), [Command::SnipFromWindow(None)]));
            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn ctrl_n_starts_a_snip() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("ctrl-n");
        let _ = app::drain();
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            // Send WM_KEYDOWN for 'N' with state check via key_down? Note GetKeyState reads thread keyboard state.
            // Use SetKeyboardState on this test thread to hold VK_CONTROL without calling SendInput!
            unsafe {
                let mut state = [0u8; 256];
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardState(&mut state);
                state[VK_CONTROL.0 as usize] = 0x80;
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&state);
            }
            win::send(hwnd, WM_KEYDOWN, b'N' as usize, 0);
            unsafe {
                let mut state = [0u8; 256];
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardState(&mut state);
                state[VK_CONTROL.0 as usize] = 0;
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&state);
            }
            let cmds = app::drain();
            assert!(matches!(cmds.as_slice(), [Command::SnipFromWindow(None)]));
            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn mode_switch_changes_the_saved_mode() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("mode-switch");
        let _ = app::drain();
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            let pw = center_of(hwnd, "mode.Window");
            click(hwnd, pw);
            assert_eq!(settings::get().mode(), SnipMode::Window);
            let pf = center_of(hwnd, "mode.FullScreen");
            click(hwnd, pf);
            assert_eq!(settings::get().mode(), SnipMode::FullScreen);
            let cmds = app::drain();
            assert_eq!(cmds.iter().filter(|c| matches!(c, Command::SettingsChanged)).count(), 2);
            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn closing_the_window_only_hides_it() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("close-hides");
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            win::send(hwnd, WM_CLOSE, 0, 0);
            win::pump();
            assert!(win::is_window(hwnd));
            assert!(!win::is_visible(hwnd));
            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
            assert!(!win::is_window(hwnd));
        });
    }

    #[test]
    fn recent_snips_come_from_the_save_folder_newest_first() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("recent-folder");
        for i in 0..3u32 {
            let pic = Image::filled(64 + i, 40, [10, 80, 200, 255]);
            let p = dir.0.join(format!("shot{i}.png"));
            pic.save_png(&p).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            let t = SystemTime::now() - Duration::from_secs((10 - i as u64) * 60);
            f.set_modified(t).unwrap();
        }
        std::fs::write(dir.0.join("notes.txt"), "not a picture").unwrap();

        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            load_recent(hwnd);

            let (names, all_have_thumbs, first_size) = win::with::<MainWin, _>(hwnd, |w| {
                let names: Vec<String> = w
                    .recent
                    .iter()
                    .map(|r| r.path.as_ref().unwrap().file_name().unwrap().to_string_lossy().into_owned())
                    .collect();
                let thumbs = w.recent.iter().all(|r| r.thumb.is_some());
                let sz = w.recent.first().map(|r| r.size).unwrap_or((0, 0));
                (names, thumbs, sz)
            })
            .unwrap();

            assert_eq!(names, vec!["shot2.png", "shot1.png", "shot0.png"]);
            assert!(all_have_thumbs);
            assert_eq!(first_size, (66, 40));

            // File is never held open: deleting works while shown.
            std::fs::remove_file(dir.0.join("shot2.png")).unwrap();

            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn a_new_snip_appears_first_and_unsaved_ones_are_capped() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("unsaved-cap");
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            let pic = Image::filled(50, 30, [20, 120, 250, 255]);
            win::with::<MainWin, _>(hwnd, |w| {
                for _ in 0..15 {
                    w.add_snip_item(hwnd, &pic, None);
                }
                assert_eq!(w.recent.len(), 12);
                assert!(w.recent.iter().all(|r| r.path.is_none()));
                assert!(w.recent[0].full.is_some());
            })
            .unwrap();
            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn tile_buttons_show_on_hover_and_copy_works() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("tile-hover");
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            let pic = Image::filled(50, 30, [40, 160, 240, 255]);
            win::with::<MainWin, _>(hwnd, |w| w.add_snip_item(hwnd, &pic, None)).unwrap();

            assert!(!win::with::<MainWin, _>(hwnd, |w| w.has_hit("tile.0.copy")).unwrap());
            let t0 = center_of(hwnd, "tile.0");
            move_to(hwnd, t0);
            assert!(win::with::<MainWin, _>(hwnd, |w| w.has_hit("tile.0.copy")).unwrap());
            assert!(!win::with::<MainWin, _>(hwnd, |w| w.has_hit("tile.0.show")).unwrap());

            let copy_pt = center_of(hwnd, "tile.0.copy");
            click(hwnd, copy_pt);
            let notice = win::with::<MainWin, _>(hwnd, |w| w.notice.clone()).unwrap();
            assert!(
                notice == "Copied to the clipboard." || notice == "Couldn't copy. Another app is holding the clipboard; try again.",
                "unexpected notice: {notice}"
            );

            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn settings_page_toggles_and_goes_back() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("settings-toggles");
        let _ = app::drain();
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 820, 680);
            let ps = center_of(hwnd, "hdr.settings");
            click(hwnd, ps);
            assert_eq!(win::with::<MainWin, _>(hwnd, |w| w.page).unwrap(), Page::Settings);

            let before = settings::get().auto_save;
            click(hwnd, center_of(hwnd, "set.autosave"));
            assert_eq!(settings::get().auto_save, !before);

            click(hwnd, center_of(hwnd, "set.tray"));
            assert!(settings::get().show_tray_icon);

            click(hwnd, center_of(hwnd, "set.startup"));
            click(hwnd, center_of(hwnd, "set.shortcuts"));
            let cmds = app::drain();
            assert!(cmds.iter().any(|c| matches!(c, Command::ToggleStartup)));
            assert!(cmds.iter().any(|c| matches!(c, Command::OpenShortcuts)));

            click(hwnd, center_of(hwnd, "hdr.back"));
            assert_eq!(win::with::<MainWin, _>(hwnd, |w| w.page).unwrap(), Page::Home);

            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn quit_is_reachable_even_in_a_small_window() {
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("small-quit");
        let _ = app::drain();
        win::test_thread(move || {
            let hwnd = open_test(&dir.0, 560, 520);
            win::with::<MainWin, _>(hwnd, |w| w.to_settings(hwnd)).unwrap();
            for _ in 0..20 {
                let (cw, ch) = win::client_size(hwnd);
                let pt = center_of(hwnd, "set.quit");
                if pt.0 >= 0 && pt.0 < cw && pt.1 >= 0 && pt.1 < ch {
                    break;
                }
                win::with::<MainWin, _>(hwnd, |w| w.scroll_by(hwnd, 60)).unwrap();
            }
            let qp = center_of(hwnd, "set.quit");
            click(hwnd, qp);
            let cmds = app::drain();
            assert!(cmds.iter().any(|c| matches!(c, Command::Quit)));

            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);
        });
    }

    #[test]
    fn screenshots() {
        let Ok(out_dir) = std::env::var("SNIPPRO_SHOTS") else {
            return;
        };
        if out_dir.is_empty() {
            return;
        }
        let _g = APP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let out = PathBuf::from(&out_dir);
        let _ = std::fs::create_dir_all(&out);
        let samples_dir = PathBuf::from("C:/Users/derri/AppData/Local/Temp/claude/3f748cd2c92fbbe3/6a04a40f-e660-44ee-a03a-bdefb5e56a8c/scratchpad/shots/samples");
        let temp = TempDir::new("shots");

        win::test_thread(move || {
            let hwnd = open_test(&temp.0, 820, 680);
            render_offscreen(hwnd).save_png(&out.join("home-empty.png")).unwrap();

            if let Ok(rd) = std::fs::read_dir(&samples_dir) {
                let mut paths: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("png")).unwrap_or(false))
                    .collect();
                paths.sort();
                for p in paths {
                    if let Ok(img) = Image::load(&p) {
                        win::with::<MainWin, _>(hwnd, |w| w.add_snip_item(hwnd, &img, Some(p))).unwrap();
                    }
                }
            }

            if win::with::<MainWin, _>(hwnd, |w| w.has_hit("tile.1")).unwrap_or(false) {
                let p = center_of(hwnd, "tile.1");
                move_to(hwnd, p);
            }
            render_offscreen(hwnd).save_png(&out.join("home.png")).unwrap();

            let sp = center_of(hwnd, "snip");
            move_to(hwnd, sp);
            render_offscreen(hwnd).save_png(&out.join("home-hover.png")).unwrap();

            win::with::<MainWin, _>(hwnd, |w| w.to_settings(hwnd)).unwrap();
            let mp = center_of(hwnd, "set.markup");
            move_to(hwnd, mp);
            render_offscreen(hwnd).save_png(&out.join("settings.png")).unwrap();

            win::with::<MainWin, _>(hwnd, |w| w.allow_close = true);
            win::destroy(hwnd);

            let sh = crate::shortcuts::create_hidden();
            crate::shortcuts::render_offscreen(sh).save_png(&out.join("shortcuts.png")).unwrap();
            win::destroy(sh);
        });
    }
}
