#![windows_subsystem = "windows"]
// photoview [picture]   Fast picture viewer (WIC decoder, GDI window). The other pictures of the folder are one key away.
// Left/Right, Space, Backspace, PgUp/PgDn: previous / next    Home/End: first / last    wheel: zoom    drag: pan
// double click, F: fit <-> 100%    1: 100%    R / Shift+R: turn right / left    Del: to the Recycle Bin    Esc: close
// Files sorted by plain case-insensitive name (no "2 before 10" ordering). The worker can prepare one local neighbour.
mod cache;
mod decode;
mod loader;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForSystem,
        Input::KeyboardAndMouse::*,
        Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, FOF_ALLOWUNDO, FO_DELETE, HDROP, SHFileOperationW, SHFILEOPSTRUCTW},
        WindowsAndMessaging::*,
    },
};

pub const EXTS: [&str; 11] = ["jpg", "jpeg", "jfif", "png", "bmp", "gif", "tif", "tiff", "webp", "heic", "avif"];
const WM_IMG: u32 = WM_APP + 1;
const BG: [u8; 3] = [24, 22, 22]; // BGR of rgb(22, 22, 24), the shared graphite

#[derive(Default)]
struct App {
    files: Vec<PathBuf>,
    idx: usize,
    backwards: bool,
    img: Option<decode::Picture>,
    small: cache::Scaled,
    img_gen: u32,
    loader: Option<loader::Loader>,
    note: String,
    zoom: Option<f64>, // None = fit
    off: (f64, f64),
    drag: Option<(i32, i32)>,
}
thread_local! { static APP: RefCell<App> = RefCell::new(App::default()) }

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn is_pic(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn open(hwnd: HWND, path: &Path) {
    let Some(dir) = path.parent() else { return };
    // Start the requested decode before sorting siblings in a large directory.
    if hwnd.is_null() {
        APP.with_borrow_mut(|a| a.files.push(path.to_path_buf()));
        load(hwnd);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_pic(p)).collect();
    files.sort_by_cached_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let idx = files.iter().position(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str())).unwrap_or_else(|| {
        files.insert(0, path.to_path_buf());
        0
    });
    APP.with_borrow_mut(|a| {
        a.backwards = idx + 1 == files.len();
        (a.files, a.idx) = (files, idx);
    });
    if !hwnd.is_null() { load(hwnd); }
}

fn load(hwnd: HWND) {
    let mut rc = RECT::default();
    if hwnd.is_null() {
        // Overlap the first decode with window creation. Paint still uses the actual client size.
        unsafe { AdjustWindowRectEx(&mut rc, WS_OVERLAPPEDWINDOW, 0, 0) };
        let p = winrust_common::place::centered(1280, 800);
        rc.right = p.w - (rc.right - rc.left);
        rc.bottom = p.h - (rc.bottom - rc.top);
    } else {
        unsafe { GetClientRect(hwnd, &mut rc) };
    }
    APP.with_borrow_mut(|a| {
        (a.zoom, a.off) = (None, (0.0, 0.0));
        a.note.clear();
        a.img = None;
        a.small.clear();
        if let Some(path) = a.files.get(a.idx) {
            a.loader.get_or_insert_with(|| loader::Loader::new(hwnd)).load(path.clone(), (rc.right, rc.bottom));
        } else {
            a.loader = None;
        }
    });
    if !hwnd.is_null() {
        unsafe { InvalidateRect(hwnd, null(), 0) };
        title(hwnd);
    }
}

fn go(hwnd: HWND, to: impl FnOnce(usize, usize) -> usize) {
    let moved = APP.with_borrow_mut(|a| {
        let n = to(a.idx, a.files.len());
        if a.files.is_empty() || n == a.idx {
            return false;
        }
        a.backwards = n < a.idx;
        a.idx = n;
        true
    });
    if moved {
        load(hwnd);
    }
}

/// (scale, x, y) of the picture inside a client area of cw x ch.
fn view(a: &App, cw: f64, ch: f64) -> Option<(f64, f64, f64)> {
    let i = a.img.as_ref()?;
    let z = a.zoom.unwrap_or_else(|| (cw / i.w as f64).min(ch / i.h as f64).min(1.0));
    Some((z, (cw - i.w as f64 * z) / 2.0 + a.off.0, (ch - i.h as f64 * z) / 2.0 + a.off.1))
}

/// File, place in the folder, size and the zoom it is shown at.
fn title(hwnd: HWND) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut rc) };
    let t = APP.with_borrow(|a| match (a.files.get(a.idx), &a.img) {
        (Some(p), img) => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let size = img.as_ref().map_or(String::new(), |i| format!("  {}x{}", i.w, i.h));
            let zoom = view(a, rc.right as f64, rc.bottom as f64).map_or(String::new(), |(z, _, _)| format!("  {} %", (z * 100.0).round()));
            format!("{name}  ({}/{}){size}{zoom}  - {}", a.idx + 1, a.files.len(), winrust_common::t!("Просмотр фото", "Photo viewer", ja: "フォト ビューアー", pt: "Visualizador de fotos", zh: "图片查看器", es: "Visor de fotos", de: "Fotoanzeige", fr: "Visionneuse de photos", tr: "Fotoğraf görüntüleyici", tw: "相片檢視器"))
        }
        _ => winrust_common::t!("Просмотр фото", "Photo viewer", ja: "フォト ビューアー", pt: "Visualizador de fotos", zh: "图片查看器", es: "Visor de fotos", de: "Fotoanzeige", fr: "Visionneuse de photos", tr: "Fotoğraf görüntüleyici", tw: "相片檢視器").into(),
    });
    unsafe { SetWindowTextW(hwnd, wide(&t).as_ptr()) };
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right, rc.bottom);
        if cw == 0 || ch == 0 {
            EndPaint(hwnd, &ps);
            return;
        }
        let b = CreateSolidBrush(BG[2] as u32 | (BG[1] as u32) << 8 | (BG[0] as u32) << 16);
        APP.with_borrow_mut(|a| {
            if let Some((z, x, y)) = view(a, cw as f64, ch as f64) {
                let Some(i) = a.img.as_mut() else { return };
                let (dw, dh) = ((i.w as f64 * z).round().max(1.) as i32, (i.h as f64 * z).round().max(1.) as i32);
                let (pixels, bits) = i.for_size(dw, dh);
                // Retain the generation-keyed cache for resizes and full-resolution fallback.
                if bits == 32 && (dw < pixels.w || dh < pixels.h) && a.small.get(a.img_gen, dw, dh).is_none() {
                    if let Some(px) = decode::scaled(pixels, dw, dh) {
                        a.small.set(a.img_gen, dw, dh, px);
                    }
                }
                let (sw, sh, px) = match a.small.get(a.img_gen, dw, dh) {
                    Some(px) => (dw, dh, px),
                    None => (pixels.w, pixels.h, pixels.data.as_slice()),
                };
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: sw, biHeight: -sh, biPlanes: 1, biBitCount: bits, biCompression: BI_RGB, ..std::mem::zeroed() };
                SetStretchBltMode(dc, if sw > dw || sh > dh { HALFTONE } else { COLORONCOLOR } as _);
                StretchDIBits(dc, x as i32, y as i32, dw, dh, 0, 0, sw, sh, px.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
                // Paint only the exposed margins. The decoded DIB already buffers the entire image.
                ExcludeClipRect(dc, x as i32, y as i32, x as i32 + dw, y as i32 + dh);
                FillRect(dc, &rc, b);
            } else {
                FillRect(dc, &rc, b);
                if !a.files.is_empty() && a.note.is_empty() {
                    return;
                }
                let dpi = GetDpiForSystem() as i32;
                let font = CreateFontW(-(18 * dpi / 96), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::sans_face()).as_ptr());
                let old = SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, 0x93_8e_8e);
                let mut r = rc;
                let t = wide(if a.files.is_empty() { winrust_common::t!("Откройте фото этой программой или перетащите его сюда", "Open a picture with this program, or drop one here", ja: "このプログラムで画像を開くか、ここにドロップしてください", pt: "Abra uma imagem com este programa ou solte uma aqui", zh: "用它打开一张图片，或把图片拖到这里", es: "Abre una imagen con este programa o suéltala aquí", de: "Öffnen Sie ein Bild mit diesem Programm oder ziehen Sie eines hierher", fr: "Ouvrez une image avec ce programme ou déposez-la ici", tr: "Bu programla bir resim aç veya buraya sürükle", tw: "使用此程式開啟圖片，或將圖片拖曳至此") } else { &a.note });
                DrawTextW(dc, t.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                SelectObject(dc, old);
                DeleteObject(font);
            }
        });
        DeleteObject(b as _);
        EndPaint(hwnd, &ps);
    }
}

/// Moves the current file to the Recycle Bin (Explorer asks first) and shows the next picture.
fn delete_current(hwnd: HWND) {
    let _com = decode::com_init();
    let Some(p) = APP.with_borrow(|a| a.files.get(a.idx).cloned()) else { return };
    let mut from = wide(&p.to_string_lossy());
    from.push(0); // the list ends with a double NUL
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    (op.hwnd, op.wFunc, op.pFrom, op.fFlags) = (hwnd, FO_DELETE, from.as_ptr(), FOF_ALLOWUNDO as u16);
    if unsafe { SHFileOperationW(&mut op) } == 0 && op.fAnyOperationsAborted == 0 {
        APP.with_borrow_mut(|a| {
            a.files.remove(a.idx);
            a.idx = a.idx.min(a.files.len().saturating_sub(1));
        });
        load(hwnd);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let client = || {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            (rc.right as f64, rc.bottom as f64)
        };
        match msg {
            WM_CREATE => {
                DragAcceptFiles(hwnd, 1);
                APP.with_borrow(|a| {
                    if let Some(loader) = &a.loader {
                        loader.attach(hwnd);
                    }
                });
                0
            }
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_SIZE => {
                InvalidateRect(hwnd, null(), 0);
                title(hwnd); // a fitted picture changes its zoom with the window
                0
            }
            WM_DROPFILES => {
                let d = wp as HDROP;
                let mut buf = [0u16; 1024];
                let n = DragQueryFileW(d, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
                DragFinish(d);
                open(hwnd, Path::new(&String::from_utf16_lossy(&buf[..n])));
                0
            }
            WM_IMG => {
                if let Some(r) = APP.with_borrow(|a| a.loader.as_ref()?.take()) {
                    APP.with_borrow_mut(|a| match r {
                        Ok(i) => {
                            a.img_gen = a.img_gen.wrapping_add(1);
                            a.img = Some(i);
                            let next = if a.backwards { a.idx.checked_sub(1) } else { Some(a.idx + 1) };
                            if let (Some(loader), Some(path)) = (&a.loader, next.and_then(|n| a.files.get(n))) {
                                let (cw, ch) = client();
                                loader.prefetch(path.clone(), (cw as i32, ch as i32));
                            }
                            a.note.clear();
                        }
                        Err(e) => (a.img, a.note) = (None, winrust_common::tf!("Не удалось открыть это изображение: {}", "Cannot open this picture: {}", ja: "この画像を開けません: {}", pt: "Não foi possível abrir esta imagem: {}", zh: "无法打开这张图片：{}", es: "No se puede abrir esta imagen: {}", de: "Dieses Bild kann nicht geöffnet werden: {}", fr: "Impossible d’ouvrir cette image : {}", tr: "Bu resim açılamadı: {}", tw: "無法開啟此圖片：{}", e)),
                    });
                    InvalidateRect(hwnd, null(), 0);
                    title(hwnd);
                }
                0
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: (lp >> 16) as i16 as i32 };
                ScreenToClient(hwnd, &mut p);
                let (cw, ch) = client();
                let k = if (wp >> 16) as i16 > 0 { 1.15 } else { 1.0 / 1.15 };
                APP.with_borrow_mut(|a| {
                    if let (Some(i), Some((z, x, y))) = (&a.img, view(a, cw, ch)) {
                        let z2 = (z * k).clamp(0.02, 32.0);
                        // keep the image point under the cursor where it is
                        let (u, v) = ((p.x as f64 - x) / z, (p.y as f64 - y) / z);
                        a.off = (p.x as f64 - u * z2 - (cw - i.w as f64 * z2) / 2.0, p.y as f64 - v * z2 - (ch - i.h as f64 * z2) / 2.0);
                        a.zoom = Some(z2);
                    }
                });
                InvalidateRect(hwnd, null(), 0);
                title(hwnd);
                0
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                APP.with_borrow_mut(|a| a.drag = Some(((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32)));
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                let moved = APP.with_borrow_mut(|a| {
                    let Some((px, py)) = a.drag else { return false };
                    a.off = (a.off.0 + (x - px) as f64, a.off.1 + (y - py) as f64);
                    a.drag = Some((x, y));
                    true
                });
                if moved {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                APP.with_borrow_mut(|a| a.drag = None);
                0
            }
            WM_LBUTTONDBLCLK => {
                APP.with_borrow_mut(|a| (a.zoom, a.off) = (a.zoom.is_none().then_some(1.0), (0.0, 0.0)));
                InvalidateRect(hwnd, null(), 0);
                title(hwnd);
                0
            }
            WM_KEYDOWN => {
                match wp as u16 {
                    VK_ESCAPE => {
                        DestroyWindow(hwnd);
                    }
                    VK_RIGHT | VK_SPACE | VK_NEXT => go(hwnd, |i, n| (i + 1).min(n.saturating_sub(1))),
                    VK_LEFT | VK_BACK | VK_PRIOR => go(hwnd, |i, _| i.saturating_sub(1)),
                    VK_HOME => go(hwnd, |_, _| 0),
                    VK_END => go(hwnd, |_, n| n.saturating_sub(1)),
                    VK_DELETE => delete_current(hwnd),
                    0x52 => {
                        // R: a quarter turn right (Shift: left); the view fits again
                        let cw = GetKeyState(VK_SHIFT as i32) >= 0;
                        APP.with_borrow_mut(|a| {
                            if let Some(i) = a.img.as_mut() {
                                i.turn(cw);
                                a.img_gen = a.img_gen.wrapping_add(1);
                                a.small.clear();
                                (a.zoom, a.off) = (None, (0.0, 0.0));
                            }
                        });
                        InvalidateRect(hwnd, null(), 0);
                        title(hwnd);
                    }
                    k if k == b'1' as u16 || k == b'F' as u16 || k == b'0' as u16 => {
                        APP.with_borrow_mut(|a| (a.zoom, a.off) = (if k == b'1' as u16 { Some(1.0) } else { None }, (0.0, 0.0)));
                        InvalidateRect(hwnd, null(), 0);
                        title(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                APP.with_borrow_mut(|a| {
                    a.loader = None;
                    a.img = None;
                });
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() {
    unsafe {
        SetProcessDPIAware();
        if let Some(p) = std::env::args_os().nth(1) {
            open(null_mut(), Path::new(&p));
        }
        let (inst, class) = (GetModuleHandleW(null()), wide("WinRustPhoto"));
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: null_mut(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let p = winrust_common::place::centered(1280, 800);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(winrust_common::t!("Просмотр фото", "Photo viewer", ja: "フォト ビューアー", pt: "Visualizador de fotos", zh: "图片查看器", es: "Visor de fotos", de: "Fotoanzeige", fr: "Visionneuse de photos", tr: "Fotoğraf görüntüleyici", tw: "相片檢視器")).as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, p.x, p.y, p.w, p.h, null_mut(), null_mut(), inst, null());
        if hwnd.is_null() {
            return;
        }
        let dark = 1i32;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as _, 4);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
