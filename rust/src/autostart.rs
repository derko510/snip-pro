//! Port of Autostart + Session + StartMenu in ../Support.cs / ../Program.cs.
//! Task Scheduler task named `channel::ID`: LogonTrigger with 1-minute repetition, IgnoreNew,
//! "--background", Priority 4, LeastPrivilege or HighestAvailable (admin via `runas schtasks`).

use crate::gfx::wide;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, FILETIME, HANDLE, MAX_PATH,
};
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, TokenElevation, TokenUser, SID_NAME_USE,
    TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::System::ProcessStatus::K32EnumProcesses;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, KEY_WRITE,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    OpenProcessToken, QueryFullProcessImageNameW, WaitForSingleObject, CREATE_NO_WINDOW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellExecuteExW, ShellLink,
    KF_FLAG_DEFAULT, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub(crate) fn task_name() -> &'static str {
    crate::channel::ID
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

pub fn task_exists() -> bool {
    let (code, _) = schtasks(&["/query", "/tn", task_name()]);
    code == 0
}

fn task_is_elevated() -> bool {
    let (code, out) = schtasks(&["/query", "/tn", task_name(), "/xml"]);
    code == 0 && out.contains("HighestAvailable")
}

/// Register (or re-register) the startup task. Err("cancelled") if the UAC prompt was declined.
pub fn install(admin: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let user = current_user();
    let xml = task_xml(&user, &exe.to_string_lossy(), admin);
    let file = std::env::temp_dir().join(format!("{}-task.xml", task_name()));
    write_utf16le_bom(&file, &xml).map_err(|e| e.to_string())?;

    let need_admin = (admin || task_is_elevated()) && !is_elevated();
    let res = if need_admin {
        let params = format!("/create /tn {} /xml \"{}\" /f", task_name(), file.display());
        schtasks_elevated(&params)
    } else {
        let file_s = file.to_string_lossy().into_owned();
        let (code, out) = schtasks(&["/create", "/tn", task_name(), "/xml", &file_s, "/f"]);
        if code == 0 {
            Ok(())
        } else {
            Err(out)
        }
    };
    let _ = std::fs::remove_file(&file);
    if res.is_ok() && crate::channel::RELEASE {
        remove_run_key();
    }
    res
}

pub fn remove() -> Result<(), String> {
    let need_admin = task_is_elevated() && !is_elevated();
    let res = if need_admin {
        let params = format!("/delete /tn {} /f", task_name());
        schtasks_elevated(&params)
    } else {
        let (code, out) = schtasks(&["/delete", "/tn", task_name(), "/f"]);
        if code == 0 {
            Ok(())
        } else {
            Err(out)
        }
    };
    if crate::channel::RELEASE {
        remove_run_key();
    }
    res
}

/// After we exit, start again through the task (used when switching admin mode).
pub fn relaunch_via_task_after_exit() {
    let arg = format!("/c ping -n 3 127.0.0.1 >nul & schtasks /run /tn {}", task_name());
    if let Err(e) = std::process::Command::new("cmd.exe")
        .raw_arg(arg)
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
    {
        crate::logf!("relaunch via task: {e}");
    }
}

/// Remove old HKCU Run values ("Snip", "SnipPro") and make sure the task exists (release builds only).
pub fn migrate_from_run_key() {
    if !crate::channel::RELEASE {
        return;
    }
    if !has_legacy_run_values() {
        return;
    }
    if !task_exists() {
        let _ = install(false);
    }
    remove_run_key();
}

/// Start menu shortcut "<channel::NAME>.lnk" pointing at this exe (skipped for exes under \target\).
pub fn ensure_start_menu() {
    if !crate::channel::RELEASE {
        return; // dev builds never touch the Start menu
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe.to_string_lossy().into_owned();
    // A copy run with its own data folder (tests, demo recording) must not re-point the real shortcut.
    if should_skip_start_menu(&exe_str) || std::env::var_os("SNIPPRO_DIR").is_some() {
        return;
    }
    let Some(lnk_path) = start_menu_link_path() else {
        return;
    };

    crate::image::com_init();
    unsafe {
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return;
        };
        let Ok(persist) = link.cast::<IPersistFile>() else {
            return;
        };
        let lnk_w = wide(&lnk_path.to_string_lossy());
        if lnk_path.exists() && persist.Load(PCWSTR(lnk_w.as_ptr()), STGM_READ).is_ok() {
            let mut target_buf = [0u16; MAX_PATH as usize];
            if link
                .GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                .is_ok()
            {
                let end = target_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(target_buf.len());
                let existing = String::from_utf16_lossy(&target_buf[..end]);
                if existing.eq_ignore_ascii_case(&exe_str) {
                    return;
                }
            }
        }

        let exe_w = wide(&exe_str);
        let dir_str = exe
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir_w = wide(&dir_str);
        let _ = link.SetPath(PCWSTR(exe_w.as_ptr()));
        let _ = link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()));
        let _ = link.SetDescription(w!("Snip Pro: snip any part of the screen"));
        let _ = link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0);
        if persist.Save(PCWSTR(lnk_w.as_ptr()), true).is_ok() {
            crate::logf!("start menu shortcut: {}", lnk_path.display());
        }
    }
}

/// Identifies this sign-in: "<session id>:<explorer start time>". Changes on sign-out/restart.
pub fn session_marker() -> String {
    unsafe {
        let mut my_sid = 0u32;
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut my_sid).is_err() {
            return "unknown".into();
        }
        let mut pids = vec![0u32; 1024];
        let mut bytes_returned = 0u32;
        loop {
            let byte_cap = (pids.len() * std::mem::size_of::<u32>()) as u32;
            if !K32EnumProcesses(pids.as_mut_ptr(), byte_cap, &mut bytes_returned).as_bool() {
                return "unknown".into();
            }
            let count = bytes_returned as usize / std::mem::size_of::<u32>();
            if count < pids.len() {
                pids.truncate(count);
                break;
            }
            pids.resize(pids.len() * 2, 0);
        }

        let mut earliest: Option<u64> = None;
        let mut name_buf = [0u16; MAX_PATH as usize];
        for pid in pids {
            if pid == 0 {
                continue;
            }
            let mut sid = 0u32;
            if ProcessIdToSessionId(pid, &mut sid).is_err() || sid != my_sid {
                continue;
            }
            let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                continue;
            };
            let mut len = name_buf.len() as u32;
            let is_explorer = if QueryFullProcessImageNameW(
                proc_h,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
            {
                let path = String::from_utf16_lossy(&name_buf[..len as usize]);
                path.rsplit(['\\', '/'])
                    .next()
                    .is_some_and(|f| f.eq_ignore_ascii_case("explorer.exe"))
            } else {
                false
            };

            if is_explorer {
                let (mut c, mut e, mut k, mut u) = (
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                );
                if GetProcessTimes(proc_h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                    let ticks = ((c.dwHighDateTime as u64) << 32) | (c.dwLowDateTime as u64);
                    earliest = Some(earliest.map_or(ticks, |prev| prev.min(ticks)));
                }
            }
            let _ = CloseHandle(proc_h);
        }

        match earliest {
            Some(ticks) => format!("{my_sid}:{}", filetime_to_rfc3339(ticks)),
            None => "unknown".into(),
        }
    }
}

pub(crate) fn should_skip_start_menu(exe_path: &str) -> bool {
    let p = exe_path.to_ascii_lowercase();
    p.contains("\\target\\") || p.contains("\\cargo-targets\\")
}

pub(crate) fn start_menu_link_path() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        if s.is_empty() {
            return None;
        }
        Some(PathBuf::from(s).join(format!("{}.lnk", crate::channel::NAME)))
    }
}

pub(crate) fn task_xml(user: &str, exe: &str, admin: bool) -> String {
    let user = xml_escape(user);
    let exe = xml_escape(exe);
    let run_level = if admin { "HighestAvailable" } else { "LeastPrivilege" };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <RegistrationInfo>\r\n\
    <Description>Snip Pro: Win+Shift+S screenshot tool. Starts at sign-in and comes back within a minute if it stops.</Description>\r\n\
  </RegistrationInfo>\r\n\
  <Triggers>\r\n\
    <LogonTrigger>\r\n\
      <Enabled>true</Enabled>\r\n\
      <UserId>{user}</UserId>\r\n\
      <Repetition><Interval>PT1M</Interval><StopAtDurationEnd>false</StopAtDurationEnd></Repetition>\r\n\
    </LogonTrigger>\r\n\
  </Triggers>\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      <UserId>{user}</UserId>\r\n\
      <LogonType>InteractiveToken</LogonType>\r\n\
      <RunLevel>{run_level}</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <StartWhenAvailable>true</StartWhenAvailable>\r\n\
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>\r\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n\
    <Enabled>true</Enabled>\r\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n\
    <Priority>4</Priority>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec><Command>{exe}</Command><Arguments>--background</Arguments></Exec>\r\n\
  </Actions>\r\n\
</Task>"
    )
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn write_utf16le_bom(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for u in text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(path, bytes)
}

fn current_user() -> String {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_ok() {
            let mut needed = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
            if needed > 0 {
                let mut buf = vec![0u8; needed as usize];
                if GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buf.as_mut_ptr() as *mut _),
                    needed,
                    &mut needed,
                )
                .is_ok()
                {
                    let tu = &*(buf.as_ptr() as *const TOKEN_USER);
                    let mut name_len = 256u32;
                    let mut dom_len = 256u32;
                    let mut name = vec![0u16; name_len as usize];
                    let mut dom = vec![0u16; dom_len as usize];
                    let mut use_type = SID_NAME_USE::default();
                    if LookupAccountSidW(
                        None,
                        tu.User.Sid,
                        Some(windows::core::PWSTR(name.as_mut_ptr())),
                        &mut name_len,
                        Some(windows::core::PWSTR(dom.as_mut_ptr())),
                        &mut dom_len,
                        &mut use_type,
                    )
                    .is_ok()
                    {
                        let _ = CloseHandle(token);
                        let d = String::from_utf16_lossy(&dom[..dom_len as usize]);
                        let n = String::from_utf16_lossy(&name[..name_len as usize]);
                        return if d.is_empty() { n } else { format!("{d}\\{n}") };
                    }
                }
            }
            let _ = CloseHandle(token);
        }
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    match std::env::var("USERDOMAIN") {
        Ok(dom) if !dom.is_empty() && !user.is_empty() => format!("{dom}\\{user}"),
        _ => user,
    }
}

fn schtasks(args: &[&str]) -> (i32, String) {
    match std::process::Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
    {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.code().unwrap_or(-1), text)
        }
        Err(e) => (-1, e.to_string()),
    }
}

fn schtasks_elevated(params: &str) -> Result<(), String> {
    let params_w = wide(params);
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: w!("schtasks.exe"),
            lpParameters: PCWSTR(params_w.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut sei) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Err("cancelled".into());
            }
            return Err(e.to_string());
        }
        if !sei.hProcess.is_invalid() {
            let _ = WaitForSingleObject(sei.hProcess, 30_000);
            let mut code = 0u32;
            let _ = GetExitCodeProcess(sei.hProcess, &mut code);
            let _ = CloseHandle(sei.hProcess);
            if code != 0 {
                return Err(format!("schtasks exited with {code}"));
            }
        }
        Ok(())
    }
}

fn has_legacy_run_values() -> bool {
    let sub = wide(RUN_KEY);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), Some(0), KEY_READ, &mut hkey)
            .is_err()
        {
            return false;
        }
        let has = RegQueryValueExW(hkey, w!("Snip"), None, None, None, None).is_ok()
            || RegQueryValueExW(hkey, w!("SnipPro"), None, None, None, None).is_ok();
        let _ = RegCloseKey(hkey);
        has
    }
}

fn remove_run_key() {
    let sub = wide(RUN_KEY);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), Some(0), KEY_WRITE, &mut hkey)
            .is_ok()
        {
            let _ = RegDeleteValueW(hkey, w!("Snip"));
            let _ = RegDeleteValueW(hkey, w!("SnipPro"));
            let _ = RegCloseKey(hkey);
        }
    }
}

pub(crate) fn filetime_to_rfc3339(ft: u64) -> String {
    const TICKS_PER_SEC: u64 = 10_000_000;
    const SECS_1601_TO_1970: u64 = 11_644_473_600;
    if ft < SECS_1601_TO_1970 * TICKS_PER_SEC {
        return ft.to_string();
    }
    let unix_ticks = ft - SECS_1601_TO_1970 * TICKS_PER_SEC;
    let total_secs = (unix_ticks / TICKS_PER_SEC) as i64;
    let frac = (unix_ticks % TICKS_PER_SEC) as u32;
    let days = total_secs.div_euclid(86_400);
    let sod = total_secs.rem_euclid(86_400);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{frac:07}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_name_uses_channel_id() {
        assert_eq!(task_name(), crate::channel::ID);
        if !crate::channel::RELEASE {
            assert_eq!(task_name(), "SnipProDev");
        }
    }

    #[test]
    fn task_xml_has_expected_structure_and_escapes_inputs() {
        let xml_std = task_xml("PC\\Alice&Bob", "C:\\Program Files\\Snip<1>\\SnipPro.exe", false);
        assert!(xml_std.contains("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"));
        assert!(xml_std.contains("<UserId>PC\\Alice&amp;Bob</UserId>"));
        assert!(xml_std.contains("<Interval>PT1M</Interval>"));
        assert!(xml_std.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml_std.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(xml_std.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml_std.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml_std.contains("<Priority>4</Priority>"));
        assert!(xml_std.contains("<Command>C:\\Program Files\\Snip&lt;1&gt;\\SnipPro.exe</Command>"));
        assert!(xml_std.contains("<Arguments>--background</Arguments>"));

        let xml_adm = task_xml("DOMAIN\\User", "C:\\SnipPro.exe", true);
        assert!(xml_adm.contains("<RunLevel>HighestAvailable</RunLevel>"));
    }

    #[test]
    fn start_menu_skips_cargo_target_builds() {
        assert!(should_skip_start_menu("C:\\repo\\rust\\target\\debug\\SnipPro.exe"));
        assert!(should_skip_start_menu("C:\\repo\\rust\\TARGET\\release\\SnipPro.exe"));
        assert!(!should_skip_start_menu("C:\\Program Files\\Snip Pro\\SnipPro.exe"));
    }

    #[test]
    fn start_menu_link_uses_channel_name() {
        let p = start_menu_link_path().unwrap();
        assert_eq!(
            p.file_name().unwrap().to_string_lossy(),
            format!("{}.lnk", crate::channel::NAME)
        );
    }

    #[test]
    fn session_marker_is_stable_within_same_session() {
        let a = session_marker();
        let b = session_marker();
        assert_eq!(a, b);
        assert!(!a.is_empty());
        if a != "unknown" {
            assert!(a.contains(':'));
        }
    }

    #[test]
    fn filetime_to_rfc3339_formats_epoch_and_ticks() {
        assert_eq!(filetime_to_rfc3339(116_444_736_000_000_000), "1970-01-01T00:00:00.0000000Z");
        assert_eq!(filetime_to_rfc3339(116_444_736_001_234_567), "1970-01-01T00:00:00.1234567Z");
    }
}
