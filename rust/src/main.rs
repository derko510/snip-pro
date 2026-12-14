//! Snip Pro (Rust). Entry point and the app's snip flow.
#![windows_subsystem = "windows"]
#![allow(clippy::too_many_arguments)]

mod app;
mod autostart;
mod capture;
mod channel;
mod editor;
mod gfx;
mod hook;
mod hotkey;
mod image;
mod log;
mod mainwin;
mod output;
mod overlay;
mod settings;
mod shortcuts;
mod theme;
mod toast;
mod tray;
mod win;

use app::Command;
use gfx::Rect;
use image::Image;
use settings::SnipMode;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[cfg(debug_assertions)]
unsafe extern "system" fn dbg_veh(info: *mut windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    let rec = &*(*info).ExceptionRecord;
    if rec.ExceptionCode.0 as u32 == 0xC0000005 {
        logf!("AV at {:?}\n{}", rec.ExceptionAddress, std::backtrace::Backtrace::force_capture());
    }
    0 // EXCEPTION_CONTINUE_SEARCH
}

fn main() {
    #[cfg(debug_assertions)]
    unsafe {
        windows::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(dbg_veh));
    }
    std::panic::set_hook(Box::new(|info| logf!("panic: {info}")));
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    gfx::gdiplus_init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);

    // "SnipPro.exe --edit <image>": just the markup editor, no background app.
    if let Some(i) = args.iter().position(|a| a == "--edit") {
        if let Some(p) = args.get(i + 1) {
            let path = PathBuf::from(p);
            match Image::load(&path) {
                Ok(img) => {
                    let ed = editor::open(img, Some(std::fs::canonicalize(&path).unwrap_or(path)));
                    if win::is_window(ed) {
                        STANDALONE_EDITOR.store(true, std::sync::atomic::Ordering::Relaxed);
                        win::run_message_loop();
                    }
                }
                Err(e) => logf!("--edit {p}: {e}"),
            }
            return;
        }
    }

    let background = has("--background");
    let snip_now = has("--snip");

    if background && settings::get().exited_session.as_deref() == Some(autostart::session_marker().as_str()) {
        return; // the user chose Quit this session; stay off until next sign-in
    }

    // Single instance. A second launch shows the window (or snips with --snip) and exits.
    let mutex_name = gfx::wide(&channel::object_name("SingleInstance"));
    let snip_ev = gfx::wide(&channel::object_name("NewSnip"));
    let show_ev = gfx::wide(&channel::object_name("ShowWindow"));
    let (mutex, ev_snip, ev_show) = unsafe {
        let m = match CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) {
            Ok(m) => m,
            Err(_) => return, // an admin copy owns it
        };
        let first = GetLastError() != ERROR_ALREADY_EXISTS;
        let es = CreateEventW(None, false, false, PCWSTR(snip_ev.as_ptr())).unwrap_or_default();
        let ew = CreateEventW(None, false, false, PCWSTR(show_ev.as_ptr())).unwrap_or_default();
        if !first {
            if !background {
                let _ = AllowSetForegroundWindow(u32::MAX); // ASFW_ANY
                let _ = SetEvent(if snip_now { es } else { ew });
                return;
            }
            // Hand-off restart (admin switch): wait for the old copy to exit.
            let r = WaitForSingleObject(m, 8000);
            if r != WAIT_OBJECT_0 && r != WAIT_ABANDONED {
                return;
            }
        }
        (m, es, ew)
    };

    if !background {
        let s = settings::get();
        if s.exited_session.is_some() {
            settings::update(|s| s.exited_session = None);
        }
    }

    let first_run = !settings::get().first_run_done;
    let app = App::create(ev_snip, ev_show);
    if first_run {
        settings::update(|s| s.first_run_done = true);
        if let Err(e) = autostart::install(false) {
            logf!("autostart: {e}");
        }
    }
    std::thread::spawn(|| {
        image::com_init();
        autostart::migrate_from_run_key();
        autostart::ensure_start_menu();
        app::STARTUP_ON.store(autostart::task_exists(), std::sync::atomic::Ordering::Relaxed);
    });
    logf!("started{}", if autostart::is_elevated() { " (admin)" } else { "" });

    if snip_now {
        app::post(Command::Snip(None));
    } else if !background || first_run {
        app::post(Command::ShowMain);
    }

    win::run_message_loop();
    let _ = app;
    hook::stop();
    logf!("exit");
    unsafe {
        let _ = ReleaseMutex(mutex);
        let _ = CloseHandle(mutex);
        let _ = CloseHandle(ev_snip);
        let _ = CloseHandle(ev_show);
    }
}

static STANDALONE_EDITOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// In `--edit` mode the process ends when the editor closes. Editor calls this from WM_DESTROY.
pub fn editor_closed() {
    if STANDALONE_EDITOR.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe { PostQuitMessage(0) };
    }
}

const TIMER_WATCH_EVENTS: usize = 1;
const TIMER_SNIP_AFTER_HIDE: usize = 2;
const WM_POWERBROADCAST_: u32 = 0x0218;
const WM_WTSSESSION_CHANGE_: u32 = 0x02B1;
const WM_DISPLAYCHANGE_: u32 = 0x007E;

struct App {
    ev_snip: HANDLE,
    ev_show: HANDLE,
    overlay: HWND,
    last: Option<Image>,
    last_path: Option<PathBuf>,
    restore_main: bool,
    pending_snip: Option<Option<SnipMode>>,
    bring_to_front: HWND,
}

impl App {
    fn create(ev_snip: HANDLE, ev_show: HANDLE) -> HWND {
        let state = App {
            ev_snip,
            ev_show,
            overlay: HWND::default(),
            last: None,
            last_path: None,
            restore_main: false,
            pending_snip: None,
            bring_to_front: HWND::default(),
        };
        let hwnd = win::create(
            win::Create {
                class: "SnipPro.App",
                title: channel::NAME,
                style: WINDOW_STYLE(0),
                ex_style: WS_EX_TOOLWINDOW,
                rect: Some((0, 0, 0, 0)),
                owner: None,
            },
            Box::new(state),
        );
        app::set_app_hwnd(hwnd);
        unsafe {
            let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        }
        win::set_timer(hwnd, TIMER_WATCH_EVENTS, 100);
        apply_settings();
        hook::start();
        win::post(hwnd, win::WM_APP_CMD, 0, 0);
        hwnd
    }

    fn handle_cmd(&mut self, hwnd: HWND, cmd: Command) {
        match cmd {
            Command::Snip(mode) => self.start_snip(mode),
            Command::SnipFromWindow(mode) => {
                if win::is_window(self.overlay) {
                    return;
                }
                if mainwin::is_visible() {
                    self.restore_main = true;
                    mainwin::hide();
                    self.pending_snip = Some(mode);
                    win::set_timer(hwnd, TIMER_SNIP_AFTER_HIDE, 90); // one composed frame without the window
                } else {
                    self.start_snip(mode);
                }
            }
            Command::SnipDone { image, screen } => self.deliver(image, screen),
            Command::OverlayClosed => {
                hook::set_intercept_escape(false);
                self.overlay = HWND::default();
                self.restore_main();
            }
            Command::CancelSnip => {
                if win::is_window(self.overlay) {
                    overlay::cancel(self.overlay);
                }
            }
            Command::ShowMain => mainwin::show(),
            Command::MarkUpLast => match &self.last {
                Some(img) => {
                    editor::open(img.clone(), self.last_path.clone());
                }
                None => self.start_snip(None),
            },
            Command::OpenEditor { image, path } => {
                editor::open(image, path);
            }
            Command::OpenShortcuts => shortcuts::open(),
            Command::SettingsChanged => {
                apply_settings();
                mainwin::refresh();
            }
            Command::ToggleStartup => {
                let res = if app::startup_on() { autostart::remove() } else { autostart::install(autostart::is_elevated()) };
                if let Err(e) = res {
                    if e != "cancelled" {
                        logf!("startup toggle: {e}");
                        notify("Couldn't change startup", "Details are in the log.");
                    }
                }
                app::STARTUP_ON.store(autostart::task_exists(), std::sync::atomic::Ordering::Relaxed);
                mainwin::refresh();
            }
            Command::ToggleAdmin => {
                let want = !autostart::is_elevated();
                match autostart::install(want) {
                    Ok(()) => {
                        app::STARTUP_ON.store(true, std::sync::atomic::Ordering::Relaxed);
                        logf!("{}", if want { "switching to admin mode" } else { "switching to standard mode" });
                        autostart::relaunch_via_task_after_exit();
                        quit_now();
                    }
                    Err(e) if e == "cancelled" => {}
                    Err(e) => {
                        logf!("admin toggle: {e}");
                        notify("Couldn't switch modes", "Details are in the log.");
                    }
                }
            }
            Command::Quit => {
                let m = autostart::session_marker();
                settings::update(|s| s.exited_session = Some(m));
                quit_now();
            }
            Command::Notify { title, text } => notify(&title, &text),
        }
    }

    fn start_snip(&mut self, forced: Option<SnipMode>) {
        if win::is_window(self.overlay) {
            return; // already snipping
        }
        let (shot, bounds) = capture::capture_virtual_screen();
        let mode = forced.unwrap_or_else(|| settings::get().mode());
        if mode == SnipMode::FullScreen {
            self.deliver(shot, bounds);
            self.restore_main();
            return;
        }
        let windows = capture::visible_windows();
        let ov = overlay::show(shot, bounds, windows, mode);
        if win::is_window(ov) {
            self.overlay = ov;
            hook::set_intercept_escape(true);
        } else {
            logf!("snip failed: overlay did not open");
            notify("Snip Pro couldn't take that snip", "Try your shortcut again. Details are in the log file.");
            self.restore_main();
        }
    }

    fn deliver(&mut self, img: Image, screen: Rect) {
        let copied = output::copy_to_clipboard(&img);
        let s = settings::get();
        let mut path = None;
        if s.auto_save {
            match output::save_to(&img, std::path::Path::new(&s.save_folder)) {
                Ok(p) => path = Some(p),
                Err(e) => {
                    logf!("save failed: {e}");
                    path = output::save_to(&img, &settings::default_folder()).ok();
                }
            }
        }
        logf!("snip {}x{} copied={} saved={}", img.w, img.h, copied, path.as_ref().map(|p| p.display().to_string()).unwrap_or("no".into()));
        mainwin::add_snip(&img, path.clone());
        if s.open_markup {
            self.bring_to_front = editor::open(img.clone(), path.clone());
        } else if s.show_preview || !copied {
            toast::show(&img, copied, path.clone(), screen);
        }
        self.last = Some(img);
        self.last_path = path;
        trim_memory();
    }

    fn restore_main(&mut self) {
        if !self.restore_main {
            return;
        }
        self.restore_main = false;
        mainwin::show();
        if win::is_window(self.bring_to_front) {
            win::bring_to_front(self.bring_to_front);
        }
        self.bring_to_front = HWND::default();
    }
}

impl win::Handler for App {
    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
        match msg {
            win::WM_APP_CMD => {
                for cmd in app::drain() {
                    self.handle_cmd(hwnd, cmd);
                }
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_WATCH_EVENTS => unsafe {
                        // Other copies of the exe signal these (second launch).
                        if WaitForSingleObject(self.ev_show, 0) == WAIT_OBJECT_0 {
                            mainwin::show();
                        }
                        if WaitForSingleObject(self.ev_snip, 0) == WAIT_OBJECT_0 {
                            self.start_snip(None);
                        }
                    },
                    TIMER_SNIP_AFTER_HIDE => {
                        win::kill_timer(hwnd, TIMER_SNIP_AFTER_HIDE);
                        if let Some(mode) = self.pending_snip.take() {
                            self.start_snip(mode);
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST_ => {
                if wp.0 == 0x12 {
                    hook::reinstall(); // PBT_APMRESUMEAUTOMATIC
                }
                None
            }
            WM_WTSSESSION_CHANGE_ => {
                if matches!(wp.0, 0x8 | 0x1 | 0x3) {
                    hook::reinstall(); // unlock, console connect, remote connect
                }
                None
            }
            WM_DISPLAYCHANGE_ => {
                hook::reinstall();
                None
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                None
            }
            _ => None,
        }
    }
}

fn apply_settings() {
    let s = settings::get();
    hook::set_bindings(s.bindings());
    hook::set_print_screen(s.print_screen);
    tray::set_visible(s.show_tray_icon);
}

fn notify(title: &str, text: &str) {
    if tray::is_visible() {
        tray::balloon(title, text);
    } else {
        mainwin::show();
        mainwin::show_notice(&format!("{title}. {text}"), true);
    }
}

fn quit_now() {
    tray::set_visible(false);
    mainwin::destroy();
    hook::stop();
    win::destroy(app::app_hwnd());
}

/// Give freed memory back to Windows after a snip (screen copies are big and short-lived).
fn trim_memory() {
    unsafe {
        let _ = windows::Win32::System::ProcessStatus::K32EmptyWorkingSet(GetCurrentProcess());
    }
}
