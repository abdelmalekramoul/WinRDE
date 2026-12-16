#![windows_subsystem = "windows"]
// wiztree [X:]  NTFS usage treemap. Disk queries cached records and shares the parser with rs-du.
// Click a folder: go in. Right click / Backspace: up. Click a file: show it in Explorer. Tab: next drive. F5: rescan. Esc: quit.
// Needs admin for volume queries. Starts itself elevated (UAC) when necessary.
// Show the 300 biggest items at each level. The first map may be a partial preview.
use winrust_common::{t, tf};
mod records;
mod scanner;
mod tree;
use scanner::{Reply, Scanner};
use tree::Tree;
use winrust_common::mft::{human, ROOT};
use std::{cell::RefCell, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Dwm::*,
    Graphics::Gdi::*,
    Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives},
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, Shell::{IsUserAnAdmin, ShellExecuteW}, WindowsAndMessaging::*},
};

const WM_DONE: u32 = WM_APP + 1; // the scanner owns the reply
const DRIVE_FIXED: u32 = 3;
const MAX_CELLS: usize = 300;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

#[derive(Default)]
struct App {
    tree: Option<Tree>,
    scanner: Option<Scanner>,
    items: Option<(u32, Vec<(u32, u64)>)>,
    drive: char,
    cur: u32,
    status: String,
    preview: Option<&'static str>,
    loading: Option<(std::time::Instant, &'static winrust_common::style::Pal)>,
    cells: Vec<(RECT, u32)>,
    hot: Option<usize>,
    dpi: i32,
    font: isize,
}
thread_local! { static APP: RefCell<App> = RefCell::new(App { drive: 'C', cur: ROOT, dpi: 96, ..Default::default() }) }

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Squarified treemap: `items` (id, size) biggest first, laid out in the rectangle (x, y, w, h).
fn squarify(items: &[(u32, u64)], (mut x, mut y, mut w, mut h): (f64, f64, f64, f64)) -> Vec<(u32, [f64; 4])> {
    let total: f64 = items.iter().map(|i| i.1 as f64).sum();
    let mut out = vec![];
    if total <= 0.0 || w <= 0.0 || h <= 0.0 {
        return out;
    }
    let scale = w * h / total;
    let area = |k: usize| items[k].1 as f64 * scale;
    let mut i = 0;
    while i < items.len() {
        let side = w.min(h);
        let worst = |s: f64, mx: f64, mn: f64| (side * side * mx / (s * s)).max(s * s / (side * side * mn));
        let (mut j, mut s, mut mx, mut mn) = (i + 1, area(i), area(i), area(i));
        let mut cur = worst(s, mx, mn);
        while j < items.len() {
            let a = area(j);
            let next = worst(s + a, mx.max(a), mn.min(a));
            if next > cur {
                break;
            }
            (s, mx, mn, cur, j) = (s + a, mx.max(a), mn.min(a), next, j + 1);
        }
        if w >= h {
            // a column on the left
            let (cw, mut yy) = (s / h, y);
            for (k, &(id, _)) in items.iter().enumerate().take(j).skip(i) {
                let ch = area(k) / cw;
                out.push((id, [x, yy, x + cw, yy + ch]));
                yy += ch;
            }
            x += cw;
            w -= cw;
        } else {
            // a row on top
            let (rh, mut xx) = (s / w, x);
            for (k, &(id, _)) in items.iter().enumerate().take(j).skip(i) {
                let cw = area(k) / rh;
                out.push((id, [xx, y, xx + cw, y + rh]));
                xx += cw;
            }
            y += rh;
            h -= rh;
        }
        i = j;
    }
    out
}

/// Stable colour per extension / folder name (folders darker than files).
fn color(name: &str, dir: bool) -> u32 {
    let key = if dir { name } else { name.rsplit_once('.').map_or("", |e| e.1) };
    let hue = (key.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b.to_ascii_lowercase() as u32)) % 360) as f64;
    let (s, v) = if dir { (0.28, 0.36) } else { (0.42, 0.66) }; // muted: the map reads calm, the labels stay legible
    let f = |n: f64| {
        let k = (n + hue / 60.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0) as u8
    };
    rgb(f(5.0), f(3.0), f(1.0))
}

fn fixed_drives() -> Vec<char> {
    let mask = unsafe { GetLogicalDrives() };
    ('A'..='Z').filter(|c| mask & (1 << (*c as u8 - b'A')) != 0 && unsafe { GetDriveTypeW(wide(&format!("{c}:\\")).as_ptr()) } == DRIVE_FIXED).collect()
}

fn rescan(hwnd: HWND, drive: char) {
    // Keep a burst of F5 presses from restarting the same scan over and over.
    if APP.with_borrow(|a| a.drive == drive && a.loading.is_some()) {
        return;
    }
    APP.with_borrow_mut(|a| {
        let same = a.drive == drive;
        if !same {
            (a.tree, a.drive, a.cur, a.preview) = (None, drive, ROOT, None);
            a.items = None;
            a.hot = None;
            a.cells.clear();
        }
        let palette = a.loading.map_or_else(winrust_common::style::pal, |s| s.1);
        a.loading = Some((std::time::Instant::now(), palette));
        a.status = tf!("Чтение MFT диска {drive}: ...", "Reading the MFT of {drive}: ...", ja: "ドライブ {drive}: の MFT を読み込んでいます...", pt: "Lendo a MFT de {drive}: ...", zh: "正在读取 {drive}: 的 MFT…", es: "Leyendo la MFT de {drive}: ...", de: "MFT von {drive} wird gelesen: ...", fr: "Lecture de la MFT de {drive}…", tr: "{drive} sürücüsünün MFT'si okunuyor: ...", tw: "正在讀取 {drive}: 的 MFT…");
    });
    let caption = APP.with_borrow(|a| wide(&format!("WinRust Disk — {}", a.status)));
    unsafe {
        SetWindowTextW(hwnd, caption.as_ptr());
        SetTimer(hwnd, 1, 250, None);
        InvalidateRect(hwnd, null(), 0);
    }
    APP.with_borrow_mut(|a| {
        a.scanner.get_or_insert_with(|| Scanner::new(hwnd)).request(drive, a.tree.is_none());
    });
}

/// A dark caption on the dark styles (#301).
unsafe fn title_bar(hwnd: HWND) {
    let dark = !winrust_common::style::style().light() as i32;
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &dark as *const _ as _, 4) };
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        // Before the first map there is only a status line to paint. Avoid
        // allocating and copying a full-window bitmap for that single line.
        if APP.with_borrow(|a| {
            let Some((_, pal)) = a.loading else { return false };
            if a.tree.is_some() { return false; }
            let brush = CreateSolidBrush(pal.bg);
            FillRect(dc, &rc, brush);
            DeleteObject(brush as _);
            let old = SelectObject(dc, a.font as _);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, pal.dim);
            DrawTextW(dc, wide(&a.status).as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            SelectObject(dc, old);
            true
        }) {
            EndPaint(hwnd, &ps);
            return;
        }
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(mem, bmp);
        APP.with_borrow_mut(|a| {
            let k = a.dpi as f64 / 96.0;
            let (top, bot) = ((44.0 * k) as i32, (30.0 * k) as i32);
            let fill = |r: &RECT, c: u32| {
                let b = CreateSolidBrush(c);
                FillRect(mem, r, b);
                DeleteObject(b as _);
            };
            // pal() periodically re-reads files on the volume being scanned.
            let pal = a.loading.map_or_else(winrust_common::style::pal, |s| s.1);
            fill(&rc, pal.bg);
            SelectObject(mem, a.font as _);
            SetBkMode(mem, TRANSPARENT as _);
            let text = |s: &str, mut r: RECT, c: u32, fmt: u32| {
                SetTextColor(mem, c);
                let t = wide(s);
                DrawTextW(mem, t.as_ptr(), -1, &mut r, fmt);
            };
            let one = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
            a.cells.clear();
            let mut head = format!("{}:", a.drive);
            let mut foot = a.status.clone();
            if let Some(t) = &a.tree {
                head = t.path(a.cur, a.drive);
                if a.items.as_ref().is_none_or(|(id, _)| *id != a.cur) {
                    a.items = Some((a.cur, t.items(a.cur)));
                }
                let items = &a.items.as_ref().unwrap().1;
                let pad = 8.0 * k;
                for (id, r) in squarify(items, (pad, top as f64, w as f64 - 2.0 * pad, (h - top - bot) as f64 - pad)) {
                    a.cells.push((RECT { left: r[0] as i32, top: r[1] as i32, right: r[2] as i32, bottom: r[3] as i32 }, id));
                }
                for (n, (c, id)) in a.cells.iter().enumerate() {
                    let name = t.name(*id);
                    let inner = RECT { left: c.left + 1, top: c.top + 1, right: c.right - 1, bottom: c.bottom - 1 };
                    fill(&inner, color(name, t.is_dir(*id)));
                    if a.hot == Some(n) {
                        let b = CreateSolidBrush(rgb(255, 255, 255));
                        FrameRect(mem, &inner, b);
                        DeleteObject(b as _);
                    }
                    if inner.right - inner.left > (70.0 * k) as i32 && inner.bottom - inner.top > (34.0 * k) as i32 {
                        let r = RECT { left: inner.left + 6, top: inner.top + 4, right: inner.right - 4, bottom: inner.bottom - 2 };
                        text(&format!("{}\n{}", name, human(t.size(*id))), r, rgb(255, 255, 255), DT_LEFT | DT_TOP | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX);
                    }
                }
                let size = t.size(a.cur);
                head = format!("{head}    {}", human(size));
                if let Some(label) = a.preview {
                    head.push_str("    ·    ");
                    head.push_str(label);
                }
                foot = match a.hot.and_then(|n| a.cells.get(n)) {
                    Some((_, id)) => format!("{}    {}", t.path(*id, a.drive), human(t.size(*id))),
                    None if !a.status.is_empty() => a.status.clone(),
                    None => t!("Щелчок: открыть папку / показать файл    Ctrl+щелчок: открыть в проводнике    ПКМ, Backspace: вверх    Tab: диск    F5: обновить", "Click: open folder / show file    Ctrl+click: reveal in Explorer    Right click, Backspace: up    Tab: drive    F5: rescan", ja: "クリック: フォルダーを開く / ファイルを表示    Ctrl+クリック: エクスプローラーで開く    右クリック、Backspace: 上へ    Tab: ドライブ    F5: 再スキャン", pt: "Clique: abrir pasta / mostrar arquivo    Ctrl+clique: abrir no Explorer    Botão direito, Backspace: subir    Tab: unidade    F5: examinar", zh: "单击：打开文件夹 / 定位文件    Ctrl+单击：在资源管理器中定位    右键、Backspace：上一层    Tab：磁盘    F5：重新扫描", es: "Clic: abrir carpeta / mostrar archivo    Ctrl+clic: mostrar en el Explorador    Clic derecho, Retroceso: subir    Tab: unidad    F5: volver a analizar", fr: "Clic : ouvrir le dossier / afficher le fichier    Ctrl+clic : afficher dans l’Explorateur    Clic droit, Retour arrière : remonter    Tab : lecteur    F5 : réanalyser").into(),
                };
            }
            text(&head, RECT { left: (12.0 * k) as i32, top: 0, right: w - 12, bottom: top }, pal.accent, one);
            text(&foot, RECT { left: (12.0 * k) as i32, top: h - bot, right: w - 12, bottom: h }, pal.dim, one);
        });
        BitBlt(dc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp as _);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

fn up(hwnd: HWND) {
    APP.with_borrow_mut(|a| {
        if let (Some(t), true) = (&a.tree, a.cur != ROOT) {
            a.cur = t.parent(a.cur);
            a.hot = None;
        }
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == winrust_common::style::msg() {
            winrust_common::style::reload(); // the style changed in the bar's menu
            APP.with_borrow_mut(|a| {
                if let Some((_, pal)) = &mut a.loading {
                    *pal = winrust_common::style::pal();
                }
            });
            title_bar(hwnd);
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        match msg {
            WM_CREATE => {
                title_bar(hwnd);
                // Start the worker while Windows finishes creating and showing the window.
                rescan(hwnd, APP.with_borrow(|a| a.drive));
                let dpi = GetDpiForSystem() as i32;
                let f = CreateFontW(-(15 * dpi / 96), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::sans_face()).as_ptr());
                APP.with_borrow_mut(|a| (a.dpi, a.font) = (dpi, f as isize));
                0
            }
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_TIMER if wp == 1 => {
                // Show elapsed time even while Windows is still opening the volume.
                // Updating only the caption leaves the treemap and hover state alone.
                let caption = APP.with_borrow(|a| {
                    let elapsed = a.loading?.0.elapsed().as_secs_f32();
                    let percent = a.scanner.as_ref()?.percent();
                    let mut text = format!("WinRust Disk — {}  {elapsed:.1} s", a.status);
                    if percent != 0 {
                        text.push_str(&format!("  ·  {percent}%"));
                    }
                    Some(wide(&text))
                });
                if let Some(text) = caption {
                    SetWindowTextW(hwnd, text.as_ptr());
                }
                0
            }
            WM_DONE => {
                let Some(result) = APP.with_borrow(|a| a.scanner.as_ref()?.take()) else { return 0 };
                let preview = matches!(result, Reply::Preview(_));
                APP.with_borrow_mut(|a| {
                    match result {
                        Reply::Preview(tree) => {
                            a.preview = Some(t!("Предпросмотр: неполные размеры файлов", "Preview: partial totals", ja: "プレビュー: ファイルサイズの一部", pt: "Prévia: tamanhos parciais", zh: "预览：部分文件大小", es: "Vista previa: tamaños parciales", de: "Vorschau: vorläufige Dateigrößen", fr: "Aperçu des tailles partielles", tr: "Önizleme: kısmi dosya boyutları", tw: "預覽：部分檔案大小"));
                            a.tree = Some(tree);
                        }
                        Reply::Complete(result) => {
                            a.loading = None;
                            a.preview = None;
                            match result {
                                Ok(tree) => {
                                    a.cur = a.tree.as_ref().map_or(ROOT, |old| tree.restore(old, a.cur));
                                    a.tree = Some(tree);
                                    a.status.clear();
                                }
                                Err(e) => {
                                    a.tree = None;
                                    a.cur = ROOT;
                                    a.status = e;
                                }
                            }
                        }
                    }
                    a.items = None;
                    a.cells.clear();
                    a.hot = None;
                });
                InvalidateRect(hwnd, null(), 0);
                if !preview {
                    KillTimer(hwnd, 1);
                    UpdateWindow(hwnd);
                    SetWindowTextW(hwnd, wide("WinRust Disk").as_ptr());
                }
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                let changed = APP.with_borrow_mut(|a| {
                    let n = a.cells.iter().position(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
                    std::mem::replace(&mut a.hot, n) != n
                });
                if changed {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => {
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                let act = APP.with_borrow_mut(|a| {
                    let id = a.hot.and_then(|n| a.cells.get(n))?.1;
                    let t = a.tree.as_ref()?;
                    let path = t.path(id, a.drive);
                    if t.is_dir(id) && !ctrl {
                        // Click: open folder
                        (a.cur, a.hot) = (id, None);
                        None
                    } else {
                        // Ctrl+Click: reveal in Explorer
                        Some(path)
                    }
                });
                if let Some(p) = act {
                    winrust_common::reveal(&p);
                }
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_RBUTTONDOWN => {
                up(hwnd);
                0
            }
            WM_KEYDOWN => {
                match wp as u16 {
                    VK_ESCAPE => {
                        DestroyWindow(hwnd);
                    }
                    VK_BACK => up(hwnd),
                    VK_F5 => rescan(hwnd, APP.with_borrow(|a| a.drive)),
                    VK_TAB => {
                        let (d, all) = (APP.with_borrow(|a| a.drive), fixed_drives());
                        if let Some(n) = all.iter().position(|&c| c == d) {
                            rescan(hwnd, all[(n + 1) % all.len()]);
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, 1);
                APP.with_borrow_mut(|a| {
                    a.tree = None;
                    DeleteObject(a.font as _);
                });
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// The token's elevation type: 3 is the split token Explorer gives, which a UAC request raises. Anything else without admin
/// rights cannot be raised from here: a standard user (1), or the "basic user" token `runas /trustlevel` derives from an
/// elevated one (WinRust starts the bar, the search and what they open with it), which still says 2 (full). From that one
/// a UAC request quietly starts another copy without rights.
fn elevation() -> i32 {
    use windows_sys::Win32::{Security::{GetTokenInformation, TOKEN_QUERY, TokenElevationType}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    unsafe {
        let (mut tok, mut kind, mut n) = (null_mut(), 0i32, 0u32);
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return 1;
        }
        let ok = GetTokenInformation(tok, TokenElevationType, (&mut kind as *mut i32).cast(), 4, &mut n) != 0;
        CloseHandle(tok);
        if ok { kind } else { 1 }
    }
}

/// Explorer is the shell (not WinRust's file manager): it can start a program with its own token.
fn explorer_is_shell() -> bool {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), &mut pid);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return false;
        }
        let (mut b, mut len) = ([0u16; 520], 520u32);
        let ok = QueryFullProcessImageNameW(p, 0, b.as_mut_ptr(), &mut len) != 0;
        CloseHandle(p);
        ok && String::from_utf16_lossy(&b[..len as usize]).to_lowercase().ends_with("\\explorer.exe")
    }
}

/// Explorer starts programs without arguments: the copy it starts finds them here (written a moment before).
fn note_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|l| std::path::PathBuf::from(l).join(r"WinRust\disk-start.txt"))
}

fn take_note() -> Option<Vec<String>> {
    let p = note_path()?;
    let fresh = p.metadata().ok()?.modified().ok()?.elapsed().is_ok_and(|e| e.as_secs() < 30);
    let text = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    fresh.then(|| text.split_whitespace().map(String::from).collect())
}

fn main() {
    unsafe {
        let mut args: Vec<String> = std::env::args().skip(1).collect();
        if args.is_empty() {
            args = take_note().unwrap_or_default();
        }
        let has = |f: &str| args.iter().any(|a| a == f);
        let drive = args.iter().find(|a| a.len() == 2 && a.ends_with(':')).and_then(|a| a.chars().next()).filter(char::is_ascii_alphabetic).map_or('C', |c| c.to_ascii_uppercase());
        if IsUserAnAdmin() == 0 {
            // Volume queries need admin. Asked for once at most: on a PC that elevates without a prompt, a copy that
            // could not be raised started the next one forever (the cursor spun, nothing opened)
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let mode = format!("{drive}:");
            if has("--elevated") {
                let msg = t!("WinRust Disk нужны права администратора, чтобы читать диски, а Windows их не дала. Откройте его из меню «Пуск».", "WinRust Disk needs administrator rights to read the drives, and Windows did not give them. Open it from the Start menu.", ja: "WinRust Disk はドライブを読み取るために管理者権限が必要ですが、Windows から付与されませんでした。スタート メニューから開いてください。", pt: "O WinRust Disk precisa de direitos de administrador para ler as unidades, e o Windows não os concedeu. Abra-o pelo menu Iniciar.", zh: "WinRust Disk 需要管理员权限才能读取磁盘，但 Windows 没有授予。请从开始菜单打开它。", es: "WinRust Disk necesita permisos de administrador para leer las unidades y Windows no los concedió. Ábrelo desde el menú Inicio.", de: "WinRust Disk benötigt Administratorrechte, um die Laufwerke zu lesen, und Windows hat sie nicht erteilt. Öffnen Sie es über das Startmenü.", fr: "WinRust Disk a besoin des droits d’administrateur pour lire les lecteurs, mais Windows ne les lui a pas accordés. Ouvrez-le depuis le menu Démarrer.", tr: "WinRust Disk sürücüleri okumak için yönetici izni istiyor, Windows vermedi. Başlat menüsünden aç.", tw: "WinRust Disk 需要系統管理員權限才能讀取磁碟機，但 Windows 未授予該權限。請從「開始」功能表開啟它。");
                MessageBoxW(null_mut(), wide(msg).as_ptr(), wide("WinRust Disk").as_ptr(), MB_ICONWARNING);
                return;
            }
            if elevation() != 3 && !has("--via-shell") && explorer_is_shell() && let Some(note) = note_path() {
                // a token UAC cannot raise: Explorer starts a copy with its own, and that one asks
                let _ = note.parent().map(std::fs::create_dir_all);
                if std::fs::write(&note, format!("{mode} --via-shell")).is_ok() && std::process::Command::new("explorer.exe").arg(&exe).spawn().is_ok() {
                    return;
                }
            }
            ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(&exe).as_ptr(), wide(&format!("{mode} --elevated")).as_ptr(), null(), SW_SHOWNORMAL);
            return;
        }
        SetProcessDPIAware();
        APP.with_borrow_mut(|a| a.drive = drive);
        let (inst, class) = (GetModuleHandleW(null()), wide("WinRustDisk"));
        let wc = WNDCLASSW { style: 0, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: LoadIconW(inst, 1 as _), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let p = winrust_common::place::centered(1280, 800);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide("WinRust Disk").as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, p.x, p.y, p.w, p.h, null_mut(), null_mut(), inst, null());
        if hwnd.is_null() {
            return;
        }
        UpdateWindow(hwnd);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        // Destroy the window before waiting for any outstanding volume I/O.
        drop(APP.with_borrow_mut(|a| a.scanner.take()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn treemap_fills_the_rect_and_keeps_size_ratios() {
        let items = [(1, 600), (2, 300), (3, 200), (4, 100), (5, 100)];
        let cells = squarify(&items, (0.0, 0.0, 400.0, 300.0));
        assert_eq!(cells.len(), 5);
        let a = |id: u32| {
            let r = cells.iter().find(|c| c.0 == id).unwrap().1;
            (r[2] - r[0]) * (r[3] - r[1])
        };
        let total: f64 = (1..=5).map(a).sum();
        assert!((total - 120_000.0).abs() < 1.0, "area {total}");
        assert!((a(1) / a(2) - 2.0).abs() < 1e-6);
    }
}
