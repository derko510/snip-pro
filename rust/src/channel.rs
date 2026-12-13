//! Build channel. Until the Rust build replaces the installed C# app, builds use "dev" names
//! (mutex, events, scheduled task, settings folder, Start menu link, default shortcut) so a dev
//! build can never poke, re-point or fight the installed Snip Pro.
//! Build with SNIPPRO_CHANNEL=release to produce the real thing.

pub const RELEASE: bool = match option_env!("SNIPPRO_CHANNEL") {
    Some(v) => is_release(v.as_bytes()),
    None => false,
};

const fn is_release(v: &[u8]) -> bool {
    let want = b"release";
    if v.len() != want.len() {
        return false;
    }
    let mut i = 0;
    while i < v.len() {
        if v[i] != want[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// "SnipPro" in release, "SnipProDev" in dev builds. Used for the task name, mutex/event names,
/// the %LOCALAPPDATA% folder and the Start menu link.
pub const ID: &str = if RELEASE { "SnipPro" } else { "SnipProDev" };

/// Display name.
pub const NAME: &str = if RELEASE { "Snip Pro" } else { "Snip Pro (dev)" };

/// Default "new snip" shortcut. Dev builds use one that can't clash with the installed app.
pub const DEFAULT_SNIP_KEY: &str = if RELEASE { "Win+Shift+S" } else { "Ctrl+Alt+F9" };

pub fn object_name(suffix: &str) -> String {
    format!("Local\\{}.{}", ID, suffix)
}
