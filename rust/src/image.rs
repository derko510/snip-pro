//! In-memory image (BGRA, straight alpha, top-down rows) plus PNG/JPG load and PNG save through WIC.

use windows::core::{Result, GUID};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};

#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    /// w*h*4 bytes, B G R A, rows top to bottom.
    pub px: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}x{})", self.w, self.h)
    }
}

impl Image {
    pub fn new(w: u32, h: u32) -> Image {
        Image { w, h, px: vec![0; (w as usize) * (h as usize) * 4] }
    }

    pub fn filled(w: u32, h: u32, bgra: [u8; 4]) -> Image {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w as usize * h as usize) {
            px.extend_from_slice(&bgra);
        }
        Image { w, h, px }
    }

    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3]]
    }

    pub fn set(&mut self, x: u32, y: u32, bgra: [u8; 4]) {
        let i = ((y * self.w + x) * 4) as usize;
        self.px[i..i + 4].copy_from_slice(&bgra);
    }

    /// Copy of a sub-rectangle (clamped to the image).
    pub fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Image {
        let x0 = x.clamp(0, self.w as i32) as u32;
        let y0 = y.clamp(0, self.h as i32) as u32;
        let x1 = (x + w).clamp(0, self.w as i32) as u32;
        let y1 = (y + h).clamp(0, self.h as i32) as u32;
        let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let mut out = Image::new(cw, ch);
        for row in 0..ch {
            let src = (((y0 + row) * self.w + x0) * 4) as usize;
            let dst = (row * cw * 4) as usize;
            out.px[dst..dst + (cw * 4) as usize].copy_from_slice(&self.px[src..src + (cw * 4) as usize]);
        }
        out
    }

    pub fn has_transparency(&self) -> bool {
        self.px.chunks_exact(4).any(|p| p[3] != 255)
    }

    /// Force every pixel opaque (GDI drawing leaves alpha at 0).
    pub fn make_opaque(&mut self) {
        for p in self.px.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }

    /// Scaled copy that fits in max_w x max_h (never enlarges), high-quality bicubic.
    pub fn scaled_to_fit(&self, max_w: u32, max_h: u32) -> Image {
        let k = (max_w as f32 / self.w as f32).min(max_h as f32 / self.h as f32).min(1.0);
        let w = ((self.w as f32 * k) as u32).max(1);
        let h = ((self.h as f32 * k) as u32).max(1);
        if w == self.w && h == self.h {
            return self.clone();
        }
        crate::gfx::scale_image(self, w, h)
    }

    // ------------------------------------------------------------ WIC load / save

    pub fn load(path: &std::path::Path) -> Result<Image> {
        let bytes = std::fs::read(path).map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
        Image::decode(&bytes) // read first so the file is never held open
    }

    pub fn decode(bytes: &[u8]) -> Result<Image> {
        unsafe {
            com_init();
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = f.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let dec = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = dec.GetFrame(0)?;
            let conv = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &frame)?;
            let (mut w, mut h) = (0u32, 0u32);
            conv.GetSize(&mut w, &mut h)?;
            let mut img = Image::new(w, h);
            conv.CopyPixels(std::ptr::null(), w * 4, &mut img.px)?;
            Ok(img)
        }
    }

    /// PNG bytes. Opaque images are written as 24-bit (smaller files), others as 32-bit with alpha.
    pub fn encode_png(&self) -> Result<Vec<u8>> {
        unsafe {
            com_init();
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = CreateStreamOnHGlobal(Default::default(), true)?;
            let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.unwrap();
            frame.Initialize(None)?;
            frame.SetSize(self.w, self.h)?;

            let opaque = !self.has_transparency();
            let mut fmt: GUID = if opaque { GUID_WICPixelFormat24bppBGR } else { GUID_WICPixelFormat32bppBGRA };
            frame.SetPixelFormat(&mut fmt)?;
            if opaque && fmt == GUID_WICPixelFormat24bppBGR {
                let stride = ((self.w * 3 + 3) & !3) as usize;
                let mut buf = vec![0u8; stride * self.h as usize];
                for y in 0..self.h as usize {
                    for x in 0..self.w as usize {
                        let s = (y * self.w as usize + x) * 4;
                        let d = y * stride + x * 3;
                        buf[d..d + 3].copy_from_slice(&self.px[s..s + 3]);
                    }
                }
                frame.WritePixels(self.h, stride as u32, &mut buf)?;
            } else {
                let mut buf = self.px.clone();
                frame.WritePixels(self.h, self.w * 4, &mut buf)?;
            }
            frame.Commit()?;
            enc.Commit()?;

            let hg = GetHGlobalFromStream(&stream)?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let len = stat.cbSize as usize;
            let p = windows::Win32::System::Memory::GlobalLock(hg) as *const u8;
            let out = std::slice::from_raw_parts(p, len).to_vec();
            let _ = windows::Win32::System::Memory::GlobalUnlock(hg);
            Ok(out)
        }
    }

    pub fn save_png(&self, path: &std::path::Path) -> Result<()> {
        let bytes = self.encode_png()?;
        std::fs::write(path, bytes).map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))
    }
}

/// COM for this thread (STA on the UI thread is set up in main; elsewhere MTA). Safe to call repeatedly.
pub fn com_init() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    DONE.with(|d| {
        if !d.get() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            d.set(true);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_round_trip_keeps_every_pixel() {
        let mut img = Image::new(37, 21);
        for y in 0..21 {
            for x in 0..37 {
                img.set(x, y, [(x * 7) as u8, (y * 11) as u8, ((x + y) * 3) as u8, 255]);
            }
        }
        let back = Image::decode(&img.encode_png().unwrap()).unwrap();
        assert_eq!(back, img);

        img.set(3, 3, [1, 2, 3, 128]);
        let back = Image::decode(&img.encode_png().unwrap()).unwrap();
        assert_eq!(back.get(3, 3), [1, 2, 3, 128]);
    }

    #[test]
    fn crop_clamps_to_the_image() {
        let img = Image::filled(10, 10, [1, 2, 3, 255]);
        let c = img.crop(5, 5, 20, 20);
        assert_eq!((c.w, c.h), (5, 5));
    }
}
