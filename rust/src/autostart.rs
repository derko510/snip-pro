//! CONTRACT STUB — replaced by the "system" agent. Port of Autostart + Session + StartMenu in ../Support.cs / ../Program.cs.
//! Task Scheduler task named channel::ID: LogonTrigger with 1-minute repetition, IgnoreNew,
//! "--background", Priority 4, LeastPrivilege or HighestAvailable (admin via `runas schtasks`).

pub fn is_elevated() -> bool {
    false
}
pub fn task_exists() -> bool {
    false
}
/// Register (or re-register) the startup task. Err("cancelled") if the UAC prompt was declined.
pub fn install(_admin: bool) -> Result<(), String> {
    Err("stub".into())
}
pub fn remove() -> Result<(), String> {
    Err("stub".into())
}
/// After we exit, start again through the task (used when switching admin mode).
pub fn relaunch_via_task_after_exit() {}
/// Remove old HKCU Run values ("Snip", "SnipPro") and make sure the task exists.
pub fn migrate_from_run_key() {}
/// Start menu shortcut "<channel::NAME>.lnk" pointing at this exe (skipped for exes under \target\).
pub fn ensure_start_menu() {}
/// Identifies this sign-in: "<session id>:<explorer start time>". Changes on sign-out/restart.
pub fn session_marker() -> String {
    String::new()
}
