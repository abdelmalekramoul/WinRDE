// Top-down DIBs. Fitted opaque frames can stay in WIC's native 24-bit BGR.
// Full images are BGRA, rotated by EXIF orientation and composited over the viewer background.
use std::{
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr::null,
};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_OUTOFMEMORY, GENERIC_READ},
        Graphics::Imaging::*,
        System::Com::*,
    },
    core::*,
};
use windows_sys::Win32::Storage::FileSystem::*;

pub struct Img {
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}

pub struct Apartment(bool);

pub fn com_init() -> Apartment {
    Apartment(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() })
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// EXIF orientation (1..8) -> the WIC transform that makes the picture upright.
fn transform(orientation: u16) -> i32 {
    match orientation {
        2 => 8,     // mirrored
        3 => 2,     // 180
        4 => 16,    // mirrored vertically
        5 => 1 | 8, // transpose
        6 => 1,     // 90 clockwise
        7 => 3 | 8, // transverse
        8 => 3,     // 90 counter-clockwise
        _ => 0,
    }
}

/// A fitted image and its source always move together. No screen-size cache survives a frame change.
pub struct Picture {
    pub w: i32,
    pub h: i32,
    pixels: Img,
    original: Option<Vec<u8>>,
}

impl Picture {
    fn restore(&mut self) -> Result<()> {
        if let Some(bytes) = &self.original {
            let _com = com_init();
            *self = from_bytes(bytes, (0, 0), super::BG, false)?;
        }
        Ok(())
    }

    pub fn turn(&mut self, cw: bool) {
        if self.restore().is_ok() {
            self.pixels = turned(&self.pixels, cw);
            (self.w, self.h) = (self.h, self.w);
        }
    }

    pub fn for_size(&mut self, w: i32, h: i32) -> (&Img, u16) {
        let size = (w, h);
        if size == (self.pixels.w, self.pixels.h) || self.restore().is_err() {
            return (&self.pixels, if self.original.is_some() { 24 } else { 32 });
        }
        (&self.pixels, 32)
    }
}

/// Keep a bounded compressed snapshot when decoding straight to fit. Zoom never reads a changed file.
pub fn open(path: &Path, fit: (i32, i32), cached: Option<Preview>) -> Result<Picture> {
    if let Some(hit) = cached.filter(|p| p.valid(path, fit)) {
        return Ok(hit.picture);
    }
    if let Some(bytes) = snapshot(path, 16 * 1024 * 1024)
        && let Ok(pic) = with_snapshot(bytes, fit, false) {
        return Ok(pic);
    }
    from_file(path)
}

fn with_snapshot(bytes: Vec<u8>, fit: (i32, i32), prefetch: bool) -> Result<Picture> {
    let mut pic = from_bytes(&bytes, fit, super::BG, prefetch)?;
    if (pic.w, pic.h) != (pic.pixels.w, pic.pixels.h) {
        pic.original = Some(bytes);
    }
    Ok(pic)
}

// Limit speculative work to small, local JPEGs and PNGs. Skip placeholders and reparse points.
fn stamp(path: &Path) -> Option<(u64, u64)> {
    let Component::Prefix(prefix) = path.components().next()? else { return None };
    let Prefix::Disk(letter) = prefix.kind() else { return None };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    const DRIVE_FIXED: u32 = 3;
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
        return None;
    }
    let m = path.symlink_metadata().ok()?;
    const EXCLUDE: u32 = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    (m.is_file() && m.len() <= 8 * 1024 * 1024 && m.file_attributes() & EXCLUDE == 0).then_some((m.len(), m.last_write_time()))
}

pub struct Preview {
    path: PathBuf,
    fit: (i32, i32),
    stamp: (u64, u64),
    picture: Picture,
}

impl Preview {
    pub fn prepare(path: PathBuf, fit: (i32, i32)) -> Option<Self> {
        let stamp = stamp(&path)?;
        // Prepare the zoom source along with its pixels, avoiding a second file read on navigation.
        let bytes = snapshot(&path, 8 * 1024 * 1024)?;
        let picture = with_snapshot(bytes, fit, true).ok()?;
        Some(Self { path, fit, stamp, picture })
    }

    fn valid(&self, path: &Path, fit: (i32, i32)) -> bool {
        self.path == path && self.fit == fit && stamp(path) == Some(self.stamp)
    }
}

fn from_file(path: &Path) -> Result<Picture> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        decode(&f, &dec, (0, 0), super::BG, false)
    }
}

fn snapshot(path: &Path, limit: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > limit {
        return None;
    }
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn from_bytes(bytes: &[u8], fit: (i32, i32), bg: [u8; 3], prefetch: bool) -> Result<Picture> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = f.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let dec = f.CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)?;
        decode(&f, &dec, fit, bg, prefetch)
    }
}

// WIC takes a 32-bit buffer size. Reject oversized or empty frames before allocating.
fn buffer(stride: u32, height: u32) -> Result<Vec<u8>> {
    let len = stride.checked_mul(height).filter(|&n| n != 0).ok_or_else(|| Error::from_hresult(E_INVALIDARG))? as usize;
    let mut data = Vec::new();
    data.try_reserve_exact(len).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
    data.resize(len, 0);
    Ok(data)
}

fn decode(f: &IWICImagingFactory, dec: &IWICBitmapDecoder, fit: (i32, i32), bg: [u8; 3], prefetch: bool) -> Result<Picture> {
    unsafe {
        let frame = dec.GetFrame(0)?;
        let orientation = frame
            .GetMetadataQueryReader()
            .and_then(|q| {
                let mut v = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::default();
                q.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut v)?;
                u16::try_from(&v)
            })
            .unwrap_or(1);
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || w as u64 * h as u64 > u32::MAX as u64 / 4 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let t = transform(orientation);
        let opaque = frame.GetPixelFormat()? == GUID_WICPixelFormat24bppBGR;
        if prefetch && (!opaque || t != 0 || w as u64 * h as u64 > 32_000_000 || fit.0 <= 0 || fit.1 <= 0 || fit.0 as i64 * fit.1 as i64 > 4_000_000)
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if t == 0 && opaque && fit.0 > 0 && fit.1 > 0 {
            let z = (fit.0 as f64 / w as f64).min(fit.1 as f64 / h as f64);
            if z < 1.0 {
                // WIC can combine JPEG decode and downsampling when the scaler directly follows the frame.
                let dw = (w as f64 * z).round().max(1.) as u32;
                let dh = (h as f64 * z).round().max(1.) as u32;
                let sc = f.CreateBitmapScaler()?;
                sc.Initialize(&frame, dw, dh, WICBitmapInterpolationModeHighQualityCubic)?;
                if sc.GetPixelFormat()? == GUID_WICPixelFormat24bppBGR {
                    let stride = (dw * 3 + 3) & !3; // DIB rows are DWORD-aligned.
                    let mut data = buffer(stride, dh)?;
                    sc.CopyPixels(null(), stride, &mut data)?;
                    let pixels = Img { w: dw as i32, h: dh as i32, data };
                    return Ok(Picture { w: w as i32, h: h as i32, pixels, original: None });
                }
            }
        }
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut src: IWICBitmapSource = conv.cast()?;
        if t != 0 {
            let r = f.CreateBitmapFlipRotator()?;
            r.Initialize(&src, WICBitmapTransformOptions(t))?;
            src = r.cast()?;
            src.GetSize(&mut w, &mut h)?;
        }
        let mut data = buffer(w * 4, h)?;
        src.CopyPixels(null(), w * 4, &mut data)?;
        if !opaque {
            for p in data.as_chunks_mut::<4>().0 {
                let inv = 255 - p[3] as u32; // premultiplied: result = colour + bg * (1 - alpha)
                for c in 0..3 {
                    p[c] = (p[c] as u32 + bg[c] as u32 * inv / 255).min(255) as u8;
                }
                p[3] = 255;
            }
        }
        let pixels = Img { w: w as i32, h: h as i32, data };
        Ok(Picture { w: w as i32, h: h as i32, pixels, original: None })
    }
}

/// `img` scaled to `w` x `h` with WIC's high-quality cubic filter (Fant on a Windows without it): a big photo shown
/// small stays sharp and smooth, where GDI's halftone left it soft and jagged.
pub fn scaled(img: &Img, w: i32, h: i32) -> Option<Vec<u8>> {
    let _com = com_init();
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmp = f.CreateBitmapFromMemory(img.w as u32, img.h as u32, &GUID_WICPixelFormat32bppBGRA, img.w as u32 * 4, &img.data).ok()?;
        let sc = f.CreateBitmapScaler().ok()?;
        if sc.Initialize(&bmp, w as u32, h as u32, WICBitmapInterpolationModeHighQualityCubic).is_err() {
            sc.Initialize(&bmp, w as u32, h as u32, WICBitmapInterpolationModeFant).ok()?;
        }
        let mut out = buffer(w as u32 * 4, h as u32).ok()?;
        sc.CopyPixels(std::ptr::null(), w as u32 * 4, &mut out).ok()?;
        Some(out)
    }
}

/// `img` turned a quarter clockwise (`cw`) or counter-clockwise: for a photo the camera saved the wrong way up.
pub fn turned(img: &Img, cw: bool) -> Img {
    let (w, h) = (img.w as usize, img.h as usize);
    let mut out = vec![0u8; img.data.len()];
    for y in 0..h {
        for x in 0..w {
            // the new picture is h wide and w tall
            let (nx, ny) = if cw { (h - 1 - y, x) } else { (y, w - 1 - x) };
            let (s, d) = ((y * w + x) * 4, (ny * h + nx) * 4);
            out[d..d + 4].copy_from_slice(&img.data[s..s + 4]);
        }
    }
    Img { w: img.h, h: img.w, data: out }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn bitmap(colour: [u8; 3]) -> Vec<u8> {
        // 12x8 uncompressed BGR bitmap, no external fixtures.
        let mut bytes = vec![0u8; 54];
        bytes[..2].copy_from_slice(b"BM");
        bytes[2..6].copy_from_slice(&342u32.to_le_bytes());
        bytes[10] = 54;
        bytes[14] = 40;
        bytes[18] = 12;
        bytes[22] = 8;
        bytes[26] = 1;
        bytes[28] = 24;
        bytes.extend(colour.repeat(96));
        bytes
    }

    #[test]
    fn rejects_invalid_buffers_and_corrupt_data() {
        assert!(buffer(0, 1).is_err());
        assert!(buffer(u32::MAX, 2).is_err());
        let _com = com_init();
        assert!(from_bytes(b"not an image", (3, 2), super::super::BG, false).is_err());
        assert!(stamp(Path::new(r"\\server\share\test.jpg")).is_none());
    }

    #[test]
    fn fitted_dib_and_zoom_use_the_same_snapshot() {
        let _com = com_init();
        let colour = [0, 0, 255];
        let mut image = with_snapshot(bitmap(colour), (3, 2), true).unwrap();
        let (preview, bits) = image.for_size(3, 2);
        assert_eq!((bits, preview.data.len()), (24, 24)); // 9 bytes + 3 padding per row
        assert_eq!(&preview.data[12..15], &colour);
        let (full, bits) = image.for_size(12, 8);
        assert_eq!((bits, full.data.len()), (32, 384));
        assert_eq!(&full.data[..3], &colour);
        image.turn(true);
        assert_eq!((image.w, image.h), (8, 12));
    }

    /// 2x1 PNG, left pixel opaque red, right pixel fully transparent: the right one must come out as the background.
    #[test]
    fn decodes_png_and_composites_alpha_over_background() {
        // 8-bit RGBA, no interlace; IDAT built by hand (stored deflate block) so the test needs no image file.
        fn crc(d: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in d {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, ty: &[u8], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let mut body = ty.to_vec();
            body.extend(data);
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        let raw = [0u8, 255, 0, 0, 255, 0, 0, 0, 0]; // filter 0, red opaque, transparent
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        let mut z = vec![0x78, 0x01, 0x01, raw.len() as u8, 0, !(raw.len() as u8), 0xFF];
        z.extend(raw);
        z.extend(((b << 16) | a).to_be_bytes());
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        chunk(&mut png, b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        chunk(&mut png, b"IDAT", &z);
        chunk(&mut png, b"IEND", &[]);
        let _com = com_init();
        let img = from_bytes(&png, (0, 0), [10, 20, 30], false).unwrap().pixels;
        assert_eq!((img.w, img.h), (2, 1));
        assert_eq!(img.data[..4], [0, 0, 255, 255]); // BGRA of opaque red
        assert_eq!(img.data[4..8], [10, 20, 30, 255]); // the background, as given (BGR)
    }

    #[test]
    fn shrinking_keeps_the_colour_and_the_size() {
        let _com = com_init();
        let img = Img { w: 64, h: 48, data: [40u8, 120, 200, 255].repeat(64 * 48) };
        let out = scaled(&img, 16, 12).expect("WIC scaler");
        assert_eq!(out.len(), 16 * 12 * 4);
        assert!(
            out.as_chunks::<4>().0.iter().all(|p| p.iter().zip([40u8, 120, 200, 255]).all(|(&a, b)| a.abs_diff(b) <= 1)),
            "a flat colour stays flat"
        );
    }

    #[test]
    fn a_quarter_turn_moves_the_corners() {
        let px = |v: u8| [v, v, v, 255];
        let img = Img { w: 2, h: 1, data: [px(1), px(2)].concat() }; // one row: 1 2
        let cw = turned(&img, true);
        assert_eq!((cw.w, cw.h), (1, 2));
        assert_eq!(cw.data, [px(1), px(2)].concat()); // turned right, the row stands up: 1 on top
        let ccw = turned(&img, false);
        assert_eq!(ccw.data, [px(2), px(1)].concat()); // turned left: 2 on top
        let back = turned(&cw, false);
        assert_eq!((back.w, back.h), (2, 1));
        assert_eq!(back.data, img.data);
    }
}
