//! topbar flyouts: Start: the app list, groups, search scoring and pins.
//! (split out of fly.rs; shares its items through `super::*`).

use super::*;

/// Start's banner: the mod store lives in the search card (rs-launcher), opened on its "mods" page (hotkey id 3).
pub(super) unsafe fn open_store() -> bool {
    let h = FindWindowW(wide("rs_launcher").as_ptr(), null());
    if h.is_null() {
        return false;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    AllowSetForegroundWindow(pid); // the card must take the keyboard
    PostMessageW(h, WM_HOTKEY, 3, 0);
    true
}

/// The touch keyboard (TabTip), else the classic on-screen keyboard. Windows opens it by itself only for the Explorer shell.
pub fn touch_keyboard() {
    let tip = std::env::var_os("CommonProgramFiles").map(|p| std::path::PathBuf::from(p).join(r"microsoft shared\ink\TabTip.exe"));
    let exe = tip.filter(|p| p.is_file()).unwrap_or_else(|| "osk.exe".into());
    let _ = std::process::Command::new(exe).spawn();
}

/// The app list starts under the store banner, or in its place (#352).
pub(super) fn list_y() -> i32 { if crate::opt(crate::Opt::NoStore) != 0 { 66 } else { 128 } }

/// Start's height in logical px: 640, less when that does not fit next to the bar. On 1600x1200 at 175 % (or a bigger
/// scale) the panel began above the top of the screen and the search field was gone (#474). Never under three rows.
pub(super) fn start_h() -> i32 {
    let room = (unsafe { pop_room() } as f32 / SCALE.get()) as i32;
    room.min(640).max(list_y() + 40 * 3 + START_FOOT)
}

/// App rows that fit in Start; in the grid, the tiles that fit.
pub(super) fn start_rows() -> usize {
    if grid() {
        return GRID_COLS * ((start_h() - list_y() - START_FOOT) / GRID_H).max(1) as usize;
    }
    rows_in(start_h(), list_y())
}

/// Start as a grid of tiles, like Windows 11's (Settings), while nothing is typed: search results stay a list.
pub(super) fn grid() -> bool {
    crate::opt(crate::Opt::StartGrid) != 0 && QUERY.with_borrow(|q| q.is_empty())
}

/// Apps per step of the arrow keys and the wheel: a row of tiles in the grid, one row of the list.
pub(super) fn start_step() -> usize {
    if grid() { GRID_COLS } else { 1 }
}

/// Where the `i`th visible app of Start sits.
pub(super) fn app_rect(w: i32, i: usize) -> RECT {
    if grid() {
        let (c, row, cw) = ((i % GRID_COLS) as i32, (i / GRID_COLS) as i32, (w - 24) / GRID_COLS as i32);
        return r(12 + c * cw, list_y() + row * GRID_H, 12 + (c + 1) * cw, list_y() + (row + 1) * GRID_H);
    }
    r(12, list_y() + 40 * i as i32, w - 12, list_y() + 40 * (i as i32 + 1))
}

/// The furthest Start can scroll: whole rows of tiles in the grid.
pub(super) fn scroll_max() -> usize {
    let st = start_step();
    filtered().len().saturating_sub(start_rows()).div_ceil(st) * st
}

pub(super) fn rows_in(h: i32, top: i32) -> usize {
    ((h - top - START_FOOT) / 40).clamp(0, ROWS as i32) as usize
}

// Search results include folders and documents. The last four bytes may start inside a UTF-8 character.
pub(super) fn has_exe_suffix(path: &str) -> bool {
    path.as_bytes().last_chunk::<4>().is_some_and(|tail| tail.eq_ignore_ascii_case(b".exe"))
}

/// Background: collects the Start menu shortcuts and precomputes search keys.
pub fn load_apps() {
    if APPS_LOADING.swap(true, Acquire) {
        return;
    }
    fn walk(dir: &std::path::Path, depth: u8, out: &mut Vec<AppEntry>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && depth < 4 {
                walk(&p, depth + 1, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("appref-ms")) {
                // .appref-ms: a ClickOnce app's Start entry (it has no .lnk, and the Apps folder ids below skip it)
                let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
                let entry = AppEntry::new(name, wide(&p.to_string_lossy()), false);
                if !entry.lower.contains("uninstall") {
                    out.push(entry);
                }
            }
        }
    }
    let mut v = Vec::new();
    for (var, sub) in [("ProgramData", r"Microsoft\Windows\Start Menu\Programs"), ("APPDATA", r"Microsoft\Windows\Start Menu\Programs")] {
        if let Some(b) = std::env::var_os(var) {
            walk(&PathBuf::from(b).join(sub), 0, &mut v);
        }
    }
    // Store apps (Settings, Calculator, Terminal, Photos...) have no .lnk: the shell's Apps folder lists them
    let have: HashSet<String> = v.iter().map(|a| a.lower.clone()).collect();
    for (name, id) in apps_folder() {
        let ok = id.contains('!') || has_exe_suffix(&id) || id.starts_with("Microsoft.Windows."); // apps, not docs / web links
        if ok {
            let entry = AppEntry::new(name, wide(&format!(r"shell:AppsFolder\{id}")), false);
            if !have.contains(&entry.lower) && !entry.lower.contains("uninstall") {
                v.push(entry);
            }
        }
    }
    // the classic panels Windows' own search finds and neither list above has (#307)
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for (name, file) in [
        (t!("Программы и компоненты", "Programs and Features", ja: "プログラムと機能", pt: "Programas e Recursos", zh: "程序和功能", es: "Programas y características", de: "Programme und Features", fr: "Programmes et fonctionnalités", tr: "Programlar ve Özellikler", tw: "程式和功能"), "appwiz.cpl"),
        (t!("Диспетчер устройств", "Device Manager", ja: "デバイス マネージャー", pt: "Gerenciador de Dispositivos", zh: "设备管理器", es: "Administrador de dispositivos", de: "Geräte-Manager", fr: "Gestionnaire de périphériques", tr: "Aygıt Yöneticisi", tw: "裝置管理員"), "devmgmt.msc"),
        (t!("Управление дисками", "Disk Management", ja: "ディスクの管理", pt: "Gerenciamento de Disco", zh: "磁盘管理", es: "Administración de discos", de: "Datenträgerverwaltung", fr: "Gestion des disques", tr: "Disk Yönetimi", tw: "磁碟管理"), "diskmgmt.msc"),
        (t!("Сетевые подключения", "Network Connections", ja: "ネットワーク接続", pt: "Conexões de Rede", zh: "网络连接", es: "Conexiones de red", de: "Netzwerkverbindungen", fr: "Connexions réseau", tr: "Ağ Bağlantıları", tw: "網路連線"), "ncpa.cpl"),
        (t!("Свойства системы", "System Properties", ja: "システムのプロパティ", pt: "Propriedades do Sistema", zh: "系统属性", es: "Propiedades del sistema", de: "Systemeigenschaften", fr: "Propriétés système", tr: "Sistem Özellikleri", tw: "系統內容"), "sysdm.cpl"),
    ] {
        v.push(AppEntry::new(name.to_string(), wide(&format!(r"{sys}\System32\{file}")), false));
    }
    // with wintools installed, list its programs instead of the ones it replaces
    if std::env::var_os("ProgramFiles").is_some_and(|p| PathBuf::from(p).join(r"wintools\wintools.exe").is_file()) {
        v.retain(|a| !replaced_by_wintools(&a.path_str));
    }
    v.sort_unstable_by(|a, b| a.lower.cmp(&b.lower));
    v.dedup_by(|a, b| a.lower == b.lower);
    // a row for every Start menu folder with several apps in it (#273): "group:<folder>" opens and closes it
    let mut count = std::collections::BTreeMap::<String, u32>::new();
    v.iter().filter_map(|a| group_of(&a.path_str).map(str::to_string)).for_each(|g| *count.entry(g).or_default() += 1);
    v.extend(count.into_iter().filter(|c| c.1 > 1).map(|(g, _)| { let id = wide(&format!("{GROUP}{g}")); AppEntry::new(g, id, false) }));
    v.sort_unstable_by(|a, b| a.lower.cmp(&b.lower));
    // Pre-warm every app icon so opening Start and scrolling down shows icons at once: warming only the first
    // screenful left the rows below it iconless until the worker caught up (a screenshot taken right after
    // scrolling caught blank rows).
    let px = icon_px().max(16);
    let warm: Vec<Vec<u16>> = v.iter().filter(|a| !a.is_group).map(|a| a.path.clone()).collect();
    *APPS.lock().unwrap() = v;
    APPS_GEN.fetch_add(1, Release);
    LAST_APPS_LOAD.store(unsafe { now_ms() }, Relaxed);
    APPS_LOADING.store(false, Release);
    for path in warm {
        enqueue_icon(path, px);
    }
    let hw = START_HW.load(Relaxed);
    if hw != 0 {
        unsafe { PostMessageW(hw as HWND, WM_APP_APPS, 0, 0) };
    }
}

/// A Start entry of a Microsoft program that wintools stands in for.
pub(super) fn replaced_by_wintools(path: &str) -> bool {
    let p = path.to_lowercase();
    ["microsoft.windowscalculator_", "microsoft.windowsnotepad_", "microsoft.zunemusic_", r"\devmgmt.msc", r"\diskmgmt.msc", r"\notepad.lnk", r"\calculator.lnk", r"\registry editor.lnk", r"\event viewer.lnk", r"\windows media player legacy.lnk"]
        .iter()
        .any(|x| p.contains(x))
}

/// The Start menu folder a shortcut sits in (the first one below "Programs").
pub(super) fn group_of(path: &str) -> Option<&str> {
    path.split_once(r"\Start Menu\Programs\")?.1.split_once('\\').map(|p| p.0)
}

/// The list with nothing typed: `first` (the pinned apps), then loose apps and folders A to Z; the open folder's apps under it.
pub(super) fn grouped(paths: &[String], first: Vec<usize>, open: &str) -> Vec<usize> {
    let has_row = |g: &str| paths.iter().any(|p| p.strip_prefix(GROUP) == Some(g));
    let mut v = first;
    let pinned = v.len();
    for i in 0..paths.len() {
        if v[..pinned].contains(&i) || group_of(&paths[i]).is_some_and(has_row) {
            continue;
        }
        v.push(i);
        if let Some(g) = paths[i].strip_prefix(GROUP).filter(|g| *g == open) {
            let own: Vec<usize> = (0..paths.len()).filter(|&k| group_of(&paths[k]) == Some(g) && !v[..pinned].contains(&k)).collect();
            v.extend(own);
        }
    }
    v
}

/// (display name, app id) of everything in the shell's Apps folder (what the Windows Start menu lists).
pub fn apps_folder() -> Vec<(String, String)> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING},
    };
    let mut out = vec![];
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); // this runs on its own thread
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return out };
        let Ok(en) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut items = [None];
            let mut got = 0u32;
            if en.Next(&mut items, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(it) = items[0].take() else { break };
            let name = |k: SIGDN| {
                it.GetDisplayName(k).ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            };
            if let (Some(n), Some(id)) = (name(SIGDN_NORMALDISPLAY), name(SIGDN_PARENTRELATIVEPARSING)) {
                out.push((n, id));
            }
        }
    }
    out
}

/// Zero-allocation scorer on precomputed lowercase name and word initials.
pub(super) fn score_pre(lower: &str, initials: &str, q: &str, q_chars: usize) -> Option<u8> {
    if q.is_empty() {
        return None;
    }
    if lower.starts_with(q) {
        Some(0)
    } else if lower.split(|c: char| !c.is_alphanumeric()).any(|w| !w.is_empty() && w.starts_with(q)) {
        Some(1)
    } else if q_chars >= 2 && initials.starts_with(q) {
        Some(2)
    } else if lower.contains(q) {
        Some(3)
    } else {
        None
    }
}

/// How well an app name matches the query (both lower-case): 0 the name starts with it, 1 a word does, 2 the word
/// initials do ("vsc" = Visual Studio Code), 3 it is somewhere inside; None = no match.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn score(name: &str, q: &str) -> Option<u8> {
    let initials: String = name.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect();
    score_pre(name, &initials, q, q.chars().count())
}

pub(super) fn pin_file() -> PathBuf {
    appdata_file("topbar-start.txt")
}

pub(super) fn pinned_load() {
    let next: Vec<String> = std::fs::read_to_string(pin_file()).map(|s| s.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()).unwrap_or_default();
    let mut g = PINNED.lock().unwrap();
    if *g != next {
        *g = next;
        PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
    }
}

pub fn start_pinned(path: &str) -> bool {
    PINNED.lock().unwrap().iter().any(|p| p.eq_ignore_ascii_case(path))
}

/// Files dropped on the open Start panel are added to it; the panel stays open and the new row pulses.
pub(super) unsafe fn on_files(hw: HWND, hd: HDROP) {
    let n = DragQueryFileW(hd, u32::MAX, null_mut(), 0);
    let mut added = vec![];
    for i in 0..n {
        let len = DragQueryFileW(hd, i, null_mut(), 0) as usize;
        let mut b = vec![0u16; len + 1];
        DragQueryFileW(hd, i, b.as_mut_ptr(), b.len() as u32);
        let path = String::from_utf16_lossy(&b[..len]);
        if start_pin(&path) {
            added.push(std::path::Path::new(&path).file_stem().unwrap_or_default().to_string_lossy().to_string());
        }
    }
    DragFinish(hd);
    note(&match added.len() {
        0 => t!("Уже в Пуске", "Already in Start", ja: "すでにスタートにあります", pt: "Já está no Iniciar", zh: "已在开始菜单中", es: "Ya está en Inicio", de: "Bereits im Start", fr: "Déjà dans Démarrer", tr: "Zaten Başlat'ta", tw: "已在開始功能表中").to_string(),
        1 => format!("Added to Start: {}", added[0]),
        n => format!("Added {n} items to Start"),
    });
    KillTimer(hw, 6);
    InvalidateRect(hw, null(), 0);
    force_fg(hw); // active again, so a later click elsewhere closes it as usual
}

/// Adds the app to the Start panel unless it is already there (a drop on the Start button). true = it was added.
pub fn start_pin(path: &str) -> bool {
    if start_pinned(path) {
        return false;
    }
    start_toggle(path);
    JUST.set((path.to_string(), unsafe { now_ms() }));
    true
}

/// Adds the app to the Start panel, or removes it when it is already there.
pub fn start_toggle(path: &str) {
    let mut p = PINNED.lock().unwrap();
    match p.iter().position(|x| x.eq_ignore_ascii_case(path)) {
        Some(i) => drop(p.remove(i)),
        None => p.push(path.to_string()),
    }
    PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
    let _ = std::fs::write(pin_file(), p.join("\n"));
}

pub(super) fn loose_worker() -> &'static (Mutex<Option<(u64, String, isize)>>, Condvar) {
    LOOSE_WORK.get_or_init(|| {
        let pair = (Mutex::new(None), Condvar::new());
        std::thread::spawn(|| {
            let rs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"rs-search\rs.exe");
            let (lock, cvar) = LOOSE_WORK.get().unwrap();
            let mut last_done = 0u64;
            loop {
                let (gen_, q, hw) = {
                    let mut g = lock.lock().unwrap();
                    loop {
                        if let Some((gn, ref qs, h)) = *g {
                            if gn != last_done {
                                break (gn, qs.clone(), h);
                            }
                        }
                        g = cvar.wait(g).unwrap();
                    }
                };
                // Debounce 150ms: if another keystroke arrives during the wait, wake up and restart on the newer query.
                let (g, _) = cvar.wait_timeout_while(lock.lock().unwrap(), std::time::Duration::from_millis(150), |req| {
                    req.as_ref().is_none_or(|(gn, ..)| *gn == gen_)
                }).unwrap();
                if g.as_ref().is_some_and(|(gn, ..)| *gn != gen_) {
                    continue;
                }
                drop(g);
                last_done = gen_;
                if q.chars().count() < 2 || !rs.is_file() {
                    continue;
                }
                // straight to the service's pipe: no rs.exe process per query (and no full disk scan when the service is down)
                let found = winrust_common::search::ask_all(&q);
                if EXE_GEN.load(Relaxed) != gen_ {
                    continue;
                }
                let mut apps = APPS.lock().unwrap();
                apps.retain(|a| !a.loose);
                // one row per name, no build output or temp copies, nothing Start already lists under that name
                let listed: Vec<&str> = apps.iter().map(|a| a.lower.as_str()).collect();
                let picked: Vec<(String, Vec<u16>)> = crate::loose::pick(&found, &listed, 12).into_iter().map(|(n, p)| (n, wide(p))).collect();
                let added = !picked.is_empty();
                for (name, w) in picked {
                    apps.push(AppEntry::new(name, w, true));
                }
                drop(apps);
                if added {
                    APPS_GEN.fetch_add(1, Release);
                    if START_HW.load(Relaxed) == hw {
                        unsafe { PostMessageW(hw as HWND, WM_APP_APPS, 0, 0) };
                    }
                }
            }
        });
        pair
    })
}

/// Programs that have no Start menu shortcut (a loose loliland.exe): asks rust-search for .exe files matching what is typed
/// and adds them to the app list, where the normal ranking picks them up. Debounced on a single worker thread; never blocks UI.
pub(super) fn find_loose_exes(hw: HWND) {
    let q = QUERY.with_borrow(|q| q.trim().to_string());
    let gen_ = EXE_GEN.fetch_add(1, Relaxed) + 1;
    if q.chars().count() < 2 {
        return;
    }
    let (lock, cvar) = loose_worker();
    *lock.lock().unwrap() = Some((gen_, q, hw as isize));
    cvar.notify_one();
}

pub(super) fn filtered() -> Vec<usize> {
    let key = (QUERY_GEN.get(), APPS_GEN.load(Acquire), PINNED_GEN.get(), OPEN_GROUP_GEN.get());
    if let Some(cached) = FILTER_CACHE.with_borrow(|c| c.as_ref().filter(|(k, _)| *k == key).map(|(_, v)| v.clone())) {
        return cached;
    }
    let q = QUERY.with_borrow(|q| q.to_lowercase());
    let mut apps = APPS.lock().unwrap();
    let res: Vec<usize> = if q.is_empty() {
        let pinned = PINNED.lock().unwrap();
        // nothing typed: what the user pinned (an app that is not a Start menu shortcut joins the list on demand), then the
        // rest, so one pinned app does not hide all the others (#273)
        let v: Vec<usize> = pinned
            .iter()
            .map(|p| {
                let w = wide(p);
                apps.iter().position(|a| a.path == w).unwrap_or_else(|| {
                    let stem = std::path::Path::new(p).file_stem().unwrap_or_default().to_string_lossy().to_string();
                    let name: String = stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect();
                    apps.push(AppEntry::new(name, w, false));
                    apps.len() - 1
                })
            })
            .collect();
        let paths: Vec<String> = apps.iter().map(|a| a.path_str.clone()).collect();
        grouped(&paths, v, &OPEN_GROUP.lock().unwrap())
    } else {
        // typed in the wrong layout: those matches come after the direct ones
        let fq = flip_layout(&q);
        let q_chars = q.chars().count();
        let fq_chars = fq.chars().count();
        let same_layout = fq == q;
        let mut usage_guard = USAGE.lock().unwrap();
        let usage_map = usage_guard.get_or_insert_with(|| {
            std::fs::read_to_string(appdata_file("topbar-usage.txt"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.rsplit_once('\t'))
                .filter_map(|(k, n)| Some((k.to_string(), n.parse().ok()?)))
                .collect()
        });
        let mut v: Vec<(u8, u32, usize)> = apps
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.is_group)
            .filter_map(|(i, a)| {
                let s = score_pre(&a.lower, &a.initials, &q, q_chars)
                    .or_else(|| if same_layout { None } else { score_pre(&a.lower, &a.initials, &fq, fq_chars).map(|s| s + 4) })?;
                let u = usage_map.get(&a.lower).copied().unwrap_or(0);
                Some((s, u32::MAX - u, i))
            })
            .collect();
        drop(usage_guard);
        v.sort_unstable(); // best match, then most launched, then alphabetical (the list is sorted by name)
        v.into_iter().map(|x| x.2).collect()
    };
    FILTER_CACHE.set(Some((key, res.clone())));
    res
}
