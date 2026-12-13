//! Port of Output in ../Support.cs: clipboard (PNG + CF_DIB), non-overwriting PNG save, open, reveal.

use crate::gfx::wide;
use crate::image::Image;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Clipboard: registered "PNG" format + CF_DIB (white-flattened if transparent). Retries up to 4x.
pub fn copy_to_clipboard(img: &Image) -> bool {
    if img.is_empty() {
        return false;
    }
    let png = match img.encode_png() {
        Ok(b) => b,
        Err(e) => {
            crate::logf!("clipboard png encode: {e}");
            return false;
        }
    };
    let dib = build_dib(img);
    let png_fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };

    for attempt in 0..4 {
        unsafe {
            if let Err(e) = OpenClipboard(None) {
                crate::logf!("clipboard attempt {}: {e}", attempt + 1);
                if attempt < 3 {
                    std::thread::sleep(Duration::from_millis(120));
                }
                continue;
            }

            let _ = EmptyClipboard();
            let png_ok = if png_fmt != 0 {
                set_clipboard_bytes(png_fmt, &png)
            } else {
                false
            };
            let dib_ok = set_clipboard_bytes(CF_DIB.0 as u32, &dib);
            let _ = CloseClipboard();
            return png_ok && dib_ok;
        }
    }
    false
}

unsafe fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> bool {
    let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
        return false;
    };
    let ptr = GlobalLock(hg) as *mut u8;
    if ptr.is_null() {
        let _ = GlobalFree(Some(hg));
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    let _ = GlobalUnlock(hg);
    if SetClipboardData(format, Some(HANDLE(hg.0))).is_err() {
        let _ = GlobalFree(Some(hg));
        return false;
    }
    true
}

/// Build a 32bpp bottom-up CF_DIB (`BITMAPINFOHEADER` + pixels), flattened onto white if transparent.
pub(crate) fn build_dib(img: &Image) -> Vec<u8> {
    let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let row_bytes = (img.w as usize) * 4;
    let img_bytes = row_bytes * (img.h as usize);
    let mut out = Vec::with_capacity(hdr_size + img_bytes);

    let hdr = BITMAPINFOHEADER {
        biSize: hdr_size as u32,
        biWidth: img.w as i32,
        biHeight: img.h as i32, // positive = bottom-up
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: img_bytes as u32,
        ..Default::default()
    };
    let hdr_bytes = unsafe { std::slice::from_raw_parts(&hdr as *const _ as *const u8, hdr_size) };
    out.extend_from_slice(hdr_bytes);

    let transparent = img.has_transparency();
    for y in (0..img.h as usize).rev() {
        let row = &img.px[y * row_bytes..(y + 1) * row_bytes];
        if !transparent {
            out.extend_from_slice(row);
        } else {
            for px in row.chunks_exact(4) {
                let a = px[3];
                if a == 255 {
                    out.extend_from_slice(px);
                } else if a == 0 {
                    out.extend_from_slice(&[255, 255, 255, 255]);
                } else {
                    let a32 = a as u32;
                    let inv = 255 - a32;
                    out.push(((px[0] as u32 * a32 + 255 * inv + 127) / 255) as u8);
                    out.push(((px[1] as u32 * a32 + 255 * inv + 127) / 255) as u8);
                    out.push(((px[2] as u32 * a32 + 255 * inv + 127) / 255) as u8);
                    out.push(255);
                }
            }
        }
    }
    out
}

/// Save as "Snip Pro yyyy-MM-dd HHmmss.png" (never overwrites: " (2)", " (3)"...). Creates the folder.
pub fn save_to(img: &Image, folder: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let t = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let bytes = img.encode_png().map_err(|e| std::io::Error::other(e.to_string()))?;

    let mut i = 1u32;
    loop {
        let name = if i == 1 {
            format!("Snip Pro {stamp}.png")
        } else {
            format!("Snip Pro {stamp} ({i}).png")
        };
        let path = folder.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(&bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                i += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Open a file/folder with its default app.
pub fn open(path: &Path) {
    let p = wide(&path.to_string_lossy());
    let h = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL) };
    if (h.0 as isize) <= 32 {
        crate::logf!("open {}: failed ({})", path.display(), h.0 as isize);
    }
}

/// Show a file selected in Explorer (or open its folder).
pub fn reveal(path: &Path) {
    if path.exists() {
        let arg = format!("/select,\"{}\"", path.display());
        if let Err(e) = std::process::Command::new("explorer.exe").raw_arg(arg).spawn() {
            crate::logf!("reveal {}: {e}", path.display());
        }
    } else {
        open(path.parent().unwrap_or(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_never_overwrites_an_existing_snip() {
        let dir = std::env::temp_dir().join(format!(
            "snippro-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let img = Image::filled(20, 20, [10, 20, 30, 255]);
        let a = save_to(&img, &dir).unwrap();
        let b = save_to(&img, &dir).unwrap();
        let c = save_to(&img, &dir).unwrap();
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert!(a.exists() && b.exists() && c.exists());
        let name_a = a.file_name().unwrap().to_string_lossy();
        let name_b = b.file_name().unwrap().to_string_lossy();
        let name_c = c.file_name().unwrap().to_string_lossy();
        assert!(name_a.starts_with("Snip Pro ") && name_a.ends_with(".png"));
        assert!(name_b.contains(" (2).png"));
        assert!(name_c.contains(" (3).png"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dib_is_bottom_up_32bpp_and_flattens_transparency_onto_white() {
        let mut img = Image::new(2, 2);
        // top row: opaque red [0, 0, 255, 255], fully transparent [0, 0, 0, 0]
        img.set(0, 0, [0, 0, 255, 255]);
        img.set(1, 0, [0, 0, 0, 0]);
        // bottom row: half-transparent black [0, 0, 0, 128], opaque green [0, 255, 0, 255]
        img.set(0, 1, [0, 0, 0, 128]);
        img.set(1, 1, [0, 255, 0, 255]);

        let dib = build_dib(&img);
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        assert_eq!(dib.len(), hdr_size + 2 * 2 * 4);
        let hdr = unsafe { &*(dib.as_ptr() as *const BITMAPINFOHEADER) };
        assert_eq!(hdr.biWidth, 2);
        assert_eq!(hdr.biHeight, 2); // positive = bottom-up
        assert_eq!(hdr.biBitCount, 32);

        let px = &dib[hdr_size..];
        // First row in DIB is bottom row of image (y = 1)
        // (0, 1) half-transparent black over white -> ~127
        assert!((px[0] as i32 - 127).abs() <= 1);
        assert_eq!(px[3], 255);
        // (1, 1) opaque green
        assert_eq!(&px[4..8], &[0, 255, 0, 255]);
        // Second row in DIB is top row of image (y = 0)
        assert_eq!(&px[8..12], &[0, 0, 255, 255]);
        // (1, 0) transparent -> white
        assert_eq!(&px[12..16], &[255, 255, 255, 255]);
    }
}
