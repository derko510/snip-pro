//! Port of ../KeyboardHook.cs + Hotkeys handling.
//! Low-level keyboard hook (WH_KEYBOARD_LL) on its own dedicated thread with its own message pump.
//! Swallows bound hotkeys (and injects VK 0xE8 when Win/Alt is involved so the Start menu / menu
//! bar doesn't open), re-installs itself every 10 s and on `reinstall()`, and posts `app::Command`
//! — never does work inside the callback.

use crate::app::{self, Command};
use crate::hotkey::{is_modifier_vk, Hotkey, HotkeyAction};
use crate::settings::SnipMode;
use crate::win;
use std::collections::HashSet;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

const MSG_REINSTALL: u32 = WM_APP + 1;
const WATCHDOG_MS: u32 = 10_000;

const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_ESCAPE: u32 = 0x1B;
const VK_SNAPSHOT: u32 = 0x2C;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
/// Unassigned virtual key, injected to stop the Start menu / menu bar opening when Win/Alt is released.
const VK_MASK: u32 = 0xE8;

#[derive(Default)]
pub(crate) struct HookState {
    pub bindings: Vec<(Hotkey, HotkeyAction)>,
    pub print_screen: bool,
    pub intercept_escape: bool,
    pub recorder: Option<isize>,
    pub swallowed: HashSet<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Effect {
    Action { action: HotkeyAction, mask: bool },
    CancelSnip,
    Recorded { target: isize, hotkey: Hotkey, mask: bool },
}

static STATE: OnceLock<Mutex<HookState>> = OnceLock::new();

fn state() -> &'static Mutex<HookState> {
    STATE.get_or_init(|| Mutex::new(HookState::default()))
}

struct HookThread {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

static THREAD: Mutex<Option<HookThread>> = Mutex::new(None);
static CURRENT_HOOK: AtomicIsize = AtomicIsize::new(0);

/// Pure decision logic for one key event. Returns `(swallow, optional_effect)`.
pub(crate) fn process_key(
    state: &mut HookState,
    vk: u32,
    down: bool,
    up: bool,
    key_is_down: &dyn Fn(u32) -> bool,
) -> (bool, Option<Effect>) {
    if vk == VK_MASK || is_modifier_vk(vk) {
        return (false, None);
    }

    if up {
        return (state.swallowed.remove(&vk), None);
    }

    if down {
        let repeat = state.swallowed.contains(&vk);
        let pressed = Hotkey {
            win: key_is_down(VK_LWIN) || key_is_down(VK_RWIN),
            ctrl: key_is_down(VK_CONTROL),
            alt: key_is_down(VK_MENU),
            shift: key_is_down(VK_SHIFT),
            vk,
        };

        if let Some(target) = state.recorder {
            let eff = if !repeat {
                state.recorder = None;
                Some(Effect::Recorded {
                    target,
                    hotkey: pressed,
                    mask: pressed.win || pressed.alt,
                })
            } else {
                None
            };
            state.swallowed.insert(vk);
            return (true, eff);
        }

        if vk == VK_ESCAPE && state.intercept_escape && !pressed.has_modifier() {
            let eff = if !repeat { Some(Effect::CancelSnip) } else { None };
            state.swallowed.insert(vk);
            return (true, eff);
        }

        if let Some(&(_, action)) = state.bindings.iter().find(|(k, _)| *k == pressed) {
            let eff = if !repeat {
                Some(Effect::Action {
                    action,
                    mask: pressed.win || pressed.alt,
                })
            } else {
                None
            };
            state.swallowed.insert(vk);
            return (true, eff);
        }

        if vk == VK_SNAPSHOT && state.print_screen && !pressed.has_modifier() {
            let eff = if !repeat {
                Some(Effect::Action {
                    action: HotkeyAction::Snip,
                    mask: false,
                })
            } else {
                None
            };
            state.swallowed.insert(vk);
            return (true, eff);
        }

        state.swallowed.remove(&vk);
    }

    (false, None)
}

/// Start the hook thread (idempotent).
pub fn start() {
    let mut guard = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        return;
    }

    let (tx, rx) = mpsc::sync_channel::<u32>(1);
    let builder = std::thread::Builder::new().name("Snip Pro keyboard hook".into());
    match builder.spawn(move || run_hook_thread(tx)) {
        Ok(join) => {
            let thread_id = rx.recv_timeout(Duration::from_secs(5)).unwrap_or(0);
            *guard = Some(HookThread { thread_id, join: Some(join) });
        }
        Err(e) => crate::logf!("keyboard hook thread spawn failed: {e}"),
    }
}

/// Stop the hook thread (on exit).
pub fn stop() {
    let mut ht = {
        let mut guard = THREAD.lock().unwrap_or_else(|e| e.into_inner());
        match guard.take() {
            Some(ht) => ht,
            None => return,
        }
    };
    if ht.thread_id != 0 {
        unsafe {
            let _ = PostThreadMessageW(ht.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    if let Some(join) = ht.join.take() {
        let _ = join.join();
    }
}

/// Re-install the hook (after resume / unlock / display change).
pub fn reinstall() {
    let guard = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ht) = guard.as_ref() {
        if ht.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(ht.thread_id, MSG_REINSTALL, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub fn set_bindings(b: Vec<(Hotkey, HotkeyAction)>) {
    state().lock().unwrap_or_else(|e| e.into_inner()).bindings = b;
}

pub fn set_print_screen(on: bool) {
    state().lock().unwrap_or_else(|e| e.into_inner()).print_screen = on;
}

/// While snipping, Esc is swallowed and posts Command::CancelSnip.
pub fn set_intercept_escape(on: bool) {
    state().lock().unwrap_or_else(|e| e.into_inner()).intercept_escape = on;
}

/// Recording mode for the shortcuts window: the next key combo (with or without modifiers) is
/// swallowed and sent to `target` as WM_APP_RECORDED with wparam = pack(hotkey). None = off.
pub fn set_recorder(target: Option<HWND>) {
    state().lock().unwrap_or_else(|e| e.into_inner()).recorder = target.map(|h| h.0 as isize);
}

pub fn pack(h: Hotkey) -> usize {
    (h.vk as usize)
        | (h.win as usize) << 16
        | (h.ctrl as usize) << 17
        | (h.alt as usize) << 18
        | (h.shift as usize) << 19
}

pub fn unpack(v: usize) -> Hotkey {
    Hotkey {
        vk: (v & 0xFFFF) as u32,
        win: v >> 16 & 1 == 1,
        ctrl: v >> 17 & 1 == 1,
        alt: v >> 18 & 1 == 1,
        shift: v >> 19 & 1 == 1,
    }
}

fn run_hook_thread(ready: mpsc::SyncSender<u32>) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let tid = GetCurrentThreadId();
        install_hook();
        SetTimer(None, 0, WATCHDOG_MS, None);
        let _ = ready.send(tid);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER || msg.message == MSG_REINSTALL {
                install_hook();
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let old = CURRENT_HOOK.swap(0, Ordering::SeqCst);
        if old != 0 {
            let _ = UnhookWindowsHookEx(HHOOK(old as *mut _));
        }
    }
}

/// Install a fresh hook, then remove the old one so there is no gap.
fn install_hook() {
    unsafe {
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(win::hinstance()), 0) {
            Ok(fresh) => {
                let old = CURRENT_HOOK.swap(fresh.0 as isize, Ordering::SeqCst);
                if old != 0 {
                    let _ = UnhookWindowsHookEx(HHOOK(old as *mut _));
                }
            }
            Err(e) => {
                crate::logf!("SetWindowsHookEx failed: {e}");
            }
        }
    }
}

unsafe extern "system" fn hook_proc(ncode: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if ncode >= 0 {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let m = wp.0 as u32;
            let down = m == WM_KEYDOWN || m == WM_SYSKEYDOWN;
            let up = m == WM_KEYUP || m == WM_SYSKEYUP;
            let (swallow, effect) = {
                let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
                process_key(&mut st, k.vkCode, down, up, &async_key_down)
            };
            if let Some(eff) = effect {
                dispatch_effect(eff);
            }
            swallow
        }));
        if let Ok(true) = res {
            return LRESULT(1);
        }
    }
    let cur = HHOOK(CURRENT_HOOK.load(Ordering::Relaxed) as *mut _);
    CallNextHookEx(Some(cur), ncode, wp, lp)
}

fn async_key_down(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

fn dispatch_effect(effect: Effect) {
    match effect {
        Effect::Action { action, mask } => {
            if mask {
                send_mask_key();
            }
            let cmd = match action {
                HotkeyAction::Snip => Command::Snip(None),
                HotkeyAction::SnipWindow => Command::Snip(Some(SnipMode::Window)),
                HotkeyAction::SnipFullScreen => Command::Snip(Some(SnipMode::FullScreen)),
                HotkeyAction::MarkUpLast => Command::MarkUpLast,
            };
            app::post(cmd);
        }
        Effect::CancelSnip => {
            app::post(Command::CancelSnip);
        }
        Effect::Recorded { target, hotkey, mask } => {
            if mask {
                send_mask_key();
            }
            win::post(HWND(target as *mut _), win::WM_APP_RECORDED, pack(hotkey), 0);
        }
    }
}

/// Windows opens the Start menu when Win is pressed and released with no other key in between.
/// Because we swallow the bound key, inject a harmless unassigned key so Start / menu stays closed.
fn send_mask_key() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_MASK as u16),
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_MASK as u16),
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u32 = VK_LWIN;
    const SHIFT: u32 = VK_SHIFT;
    const CTRL: u32 = VK_CONTROL;
    const ALT: u32 = VK_MENU;
    const S: u32 = 0x53;
    const X: u32 = 0x58;
    const ESC: u32 = VK_ESCAPE;
    const PRTSC: u32 = VK_SNAPSHOT;

    struct Harness {
        state: HookState,
        held: HashSet<u32>,
        effects: Vec<Effect>,
    }

    impl Harness {
        fn new() -> Self {
            let mut state = HookState::default();
            state.bindings = vec![(Hotkey::parse("Win+Shift+S").unwrap(), HotkeyAction::Snip)];
            Self {
                state,
                held: HashSet::new(),
                effects: Vec::new(),
            }
        }

        fn down(&mut self, vk: u32) -> bool {
            if is_modifier_vk(vk) {
                self.held.insert(vk);
            }
            let held = &self.held;
            let (swallow, eff) = process_key(&mut self.state, vk, true, false, &|k| held.contains(&k));
            if let Some(e) = eff {
                self.effects.push(e);
            }
            swallow
        }

        fn up(&mut self, vk: u32) -> bool {
            self.held.remove(&vk);
            let held = &self.held;
            let (swallow, eff) = process_key(&mut self.state, vk, false, true, &|k| held.contains(&k));
            if let Some(e) = eff {
                self.effects.push(e);
            }
            swallow
        }

        fn actions(&self) -> Vec<HotkeyAction> {
            self.effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Action { action, .. } => Some(*action),
                    _ => None,
                })
                .collect()
        }

        fn mask_count(&self) -> usize {
            self.effects
                .iter()
                .filter(|e| matches!(e, Effect::Action { mask: true, .. } | Effect::Recorded { mask: true, .. }))
                .count()
        }
    }

    #[test]
    fn win_shift_s_is_swallowed_and_starts_a_snip() {
        let mut h = Harness::new();
        h.down(WIN);
        h.down(SHIFT);
        assert!(h.down(S));
        assert!(h.up(S));
        h.up(SHIFT);
        h.up(WIN);
        assert_eq!(h.actions(), vec![HotkeyAction::Snip]);
        assert_eq!(h.mask_count(), 1);
    }

    #[test]
    fn holding_the_keys_starts_only_one_snip() {
        let mut h = Harness::new();
        h.down(WIN);
        h.down(SHIFT);
        for _ in 0..10 {
            assert!(h.down(S));
        }
        assert!(h.up(S));
        assert_eq!(h.actions(), vec![HotkeyAction::Snip]);
    }

    #[test]
    fn normal_typing_is_never_blocked() {
        let mut h = Harness::new();
        assert!(!h.down(S));
        assert!(!h.up(S));

        h.down(SHIFT);
        assert!(!h.down(S));
        assert!(!h.up(S));
        h.up(SHIFT);

        h.down(CTRL);
        assert!(!h.down(S));
        assert!(!h.up(S));
        h.up(CTRL);

        h.down(WIN);
        h.down(SHIFT);
        h.down(CTRL);
        assert!(!h.down(S));
        assert!(!h.up(S));
        h.up(CTRL);
        h.up(SHIFT);
        h.up(WIN);

        assert!(h.effects.is_empty());
    }

    #[test]
    fn twenty_snips_in_a_row_all_fire() {
        let mut h = Harness::new();
        for _ in 0..20 {
            h.down(WIN);
            h.down(SHIFT);
            assert!(h.down(S));
            assert!(h.up(S));
            h.up(SHIFT);
            h.up(WIN);
        }
        assert_eq!(h.actions().len(), 20);
    }

    #[test]
    fn custom_shortcuts_fire_their_own_action() {
        let mut h = Harness::new();
        h.state.bindings = vec![
            (Hotkey::parse("Win+Shift+S").unwrap(), HotkeyAction::Snip),
            (Hotkey::parse("Ctrl+Alt+X").unwrap(), HotkeyAction::SnipWindow),
            (Hotkey::parse("Ctrl+Alt+F").unwrap(), HotkeyAction::SnipFullScreen),
            (Hotkey::parse("Ctrl+Alt+M").unwrap(), HotkeyAction::MarkUpLast),
        ];
        h.down(CTRL);
        h.down(ALT);
        assert!(h.down(X));
        assert!(h.up(X));
        assert_eq!(h.actions(), vec![HotkeyAction::SnipWindow]);
        assert_eq!(h.mask_count(), 1); // Alt triggers mask
    }

    #[test]
    fn print_screen_only_snips_when_turned_on() {
        let mut h = Harness::new();
        assert!(!h.down(PRTSC));
        h.up(PRTSC);
        h.state.print_screen = true;
        assert!(h.down(PRTSC));
        assert!(h.up(PRTSC));
        assert_eq!(h.actions(), vec![HotkeyAction::Snip]);
        assert_eq!(h.mask_count(), 0);
    }

    #[test]
    fn esc_is_only_taken_while_snipping() {
        let mut h = Harness::new();
        assert!(!h.down(ESC));
        h.up(ESC);
        h.state.intercept_escape = true;
        assert!(h.down(ESC));
        assert!(h.up(ESC));
        assert_eq!(h.effects, vec![Effect::CancelSnip]);
    }

    #[test]
    fn recording_captures_the_combo_instead_of_snipping() {
        let mut h = Harness::new();
        h.state.recorder = Some(12345);
        h.down(WIN);
        h.down(SHIFT);
        assert!(h.down(S));
        assert!(h.up(S));
        assert_eq!(
            h.effects,
            vec![Effect::Recorded {
                target: 12345,
                hotkey: Hotkey::parse("Win+Shift+S").unwrap(),
                mask: true,
            }]
        );
        assert!(h.actions().is_empty());
        assert_eq!(h.state.recorder, None);
    }

    #[test]
    fn pack_and_unpack_round_trip() {
        for text in ["Win+Shift+S", "Ctrl+Alt+F9", "Print Screen", "Win+Alt+Page Up"] {
            let hk = Hotkey::parse(text).unwrap();
            assert_eq!(unpack(pack(hk)), hk);
        }
    }
}
