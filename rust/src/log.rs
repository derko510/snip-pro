//! Tiny append-only log in %LOCALAPPDATA%\SnipPro\snip.log (same format as the C# app).

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static GATE: Mutex<()> = Mutex::new(());

pub fn dir() -> PathBuf {
    if let Ok(over) = std::env::var("SNIPPRO_DIR") {
        return PathBuf::from(over); // tests / experiments
    }
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join(crate::channel::ID)
}

pub fn path() -> PathBuf {
    dir().join("snip.log")
}

pub fn write(line: impl AsRef<str>) {
    let _g = GATE.lock();
    let _ = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let p = path();
        if std::fs::metadata(&p).map(|m| m.len() > 1_000_000).unwrap_or(false) {
            let _ = std::fs::remove_file(&p);
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p)?;
        writeln!(f, "{}  {}", now_stamp(), line.as_ref())
    })();
}

/// "yyyy-MM-dd HH:mm:ss.fff" in local time.
pub fn now_stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds)
}

#[macro_export]
macro_rules! logf {
    ($($arg:tt)*) => { $crate::log::write(format!($($arg)*)) };
}
