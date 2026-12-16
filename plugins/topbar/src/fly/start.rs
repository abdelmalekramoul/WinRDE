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

pub(super) const START_HEADER_H: i32 = 34;
pub(super) const PIN_H: i32 = 86;
pub(super) const LIST_H: i32 = 40;
pub(super) const LETTER_H: i32 = 24;
pub(super) const SECTION_GAP: i32 = 20;
pub(super) const WHEEL_STEP: i32 = 80;
pub(super) const GROUP_COLS: usize = 4;
pub(super) const GROUP_CARD_W: i32 = 400;
pub(super) const GROUP_TITLE_H: i32 = 48;
pub(super) const GROUP_ANIM_MS: f32 = 140.0;
pub(super) const TILE_GLIDE_MS: f32 = 220.0;

pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

#[derive(Clone)]
pub(super) enum StartNode {
    SectionHeader { text: &'static str, top: i32, bottom: i32 },
    LetterHeader { label: String, top: i32, bottom: i32 },
    PinTile { idx: usize, left: i32, top: i32, right: i32, bottom: i32 },
    AppRow { idx: usize, left: i32, top: i32, right: i32, bottom: i32, tile: bool },
}

pub(super) struct StartLayout {
    pub(super) nodes: Vec<StartNode>,
    pub(super) filtered: Vec<usize>,
    pub(super) content_h: i32,
    pub(super) pin_count: usize,
    pub(super) app_count: usize,
    pub(super) all_grid: bool,
}

/// Top of Start's single scrollable viewport under the search bar (and optional store banner) (#352).
pub(super) fn list_y() -> i32 {
    if crate::opt(crate::Opt::NoStore) != 0 { 66 } else { 128 }
}

/// Start's height in logical px: 640, less when that does not fit next to the bar. On 1600x1200 at 175 % (or a bigger
/// scale) the panel began above the top of the screen and the search field was gone (#474). Never under three rows.
pub(super) fn start_h() -> i32 {
    let room = (unsafe { pop_room() } as f32 / SCALE.get()) as i32;
    room.min(640).max(list_y() + LIST_H * 3 + START_FOOT)
}

pub(super) fn start_vp_bottom() -> i32 {
    start_h() - START_FOOT
}

pub(super) fn start_vp_h() -> i32 {
    (start_vp_bottom() - list_y()).max(1)
}

pub(super) fn max_scroll_y(content_h: i32) -> i32 {
    (content_h - start_vp_h()).max(0)
}

/// True when the All section renders as a 6-column tile grid (search results always stay a list).
pub(super) fn all_grid() -> bool {
    crate::opt(crate::Opt::StartGrid) != 0 && QUERY.with_borrow(|q| q.is_empty())
}

pub(super) fn letter_bucket(name: &str) -> String {
    match name.trim_start().chars().next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().to_string(),
        _ => "#".to_string(),
    }
}

/// Unified vertical layout for Start's single scrollable page in logical px relative to `list_y()`.
pub(super) fn start_layout(w: i32) -> StartLayout {
    let query_empty = QUERY.with_borrow(|q| q.is_empty());
    let grid_all = all_grid();
    let pin_count = if query_empty { PIN_LAYOUT.lock().unwrap().items.len() } else { 0 };
    let f = filtered();
    let app_count = f.len();
    let mut nodes = Vec::with_capacity(pin_count + app_count + 32);
    let mut y = 0;

    if query_empty && pin_count > 0 {
        nodes.push(StartNode::SectionHeader {
            text: t!("Закреплённые", "Pinned", ja: "ピン留め済み", pt: "Fixados", zh: "已固定", es: "Anclados", de: "Angeheftet", fr: "Épinglés", tr: "Sabitlenenler", tw: "已釘選"),
            top: y,
            bottom: y + START_HEADER_H,
        });
        y += START_HEADER_H;
        let cw = (w - 24) / GRID_COLS as i32;
        for idx in 0..pin_count {
            let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
            nodes.push(StartNode::PinTile {
                idx,
                left: 12 + c * cw,
                top: y + row * PIN_H,
                right: 12 + (c + 1) * cw,
                bottom: y + (row + 1) * PIN_H,
            });
        }
        let pin_rows = pin_count.div_ceil(GRID_COLS) as i32;
        y += pin_rows * PIN_H;
        y += SECTION_GAP;
    }

    if query_empty {
        nodes.push(StartNode::SectionHeader {
            text: t!("Все", "All", ja: "すべて", pt: "Todos", zh: "全部", es: "Todo", de: "Alle", fr: "Tout", tr: "Tümü", tw: "全部"),
            top: y,
            bottom: y + START_HEADER_H,
        });
        y += START_HEADER_H;
    }

    if grid_all {
        let cw = (w - 24) / GRID_COLS as i32;
        for idx in 0..app_count {
            let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
            nodes.push(StartNode::AppRow {
                idx,
                left: 12 + c * cw,
                top: y + row * GRID_H,
                right: 12 + (c + 1) * cw,
                bottom: y + (row + 1) * GRID_H,
                tile: true,
            });
        }
        y += app_count.div_ceil(GRID_COLS) as i32 * GRID_H;
    } else if query_empty {
        let apps = APPS.lock().unwrap();
        let open_folder = OPEN_GROUP.lock().unwrap().clone();
        let mut last_bucket: Option<String> = None;
        for (idx, &ai) in f.iter().enumerate() {
            if let Some(app) = apps.get(ai) {
                let is_folder_child = !app.is_group && !open_folder.is_empty() && group_of(&app.path_str) == Some(open_folder.as_str());
                if !is_folder_child {
                    let bucket = letter_bucket(&app.name);
                    if last_bucket.as_deref() != Some(bucket.as_str()) {
                        nodes.push(StartNode::LetterHeader { label: bucket.clone(), top: y, bottom: y + LETTER_H });
                        y += LETTER_H;
                        last_bucket = Some(bucket);
                    }
                }
            }
            nodes.push(StartNode::AppRow { idx, left: 12, top: y, right: w - 12, bottom: y + LIST_H, tile: false });
            y += LIST_H;
        }
    } else {
        for idx in 0..app_count {
            nodes.push(StartNode::AppRow { idx, left: 12, top: y, right: w - 12, bottom: y + LIST_H, tile: false });
            y += LIST_H;
        }
    }

    StartLayout { nodes, filtered: f, content_h: y, pin_count, app_count, all_grid: grid_all }
}

/// Physical client RECT for a layout node at the given logical pixel scroll offset.
pub(super) fn start_node_rect(left: i32, top: i32, right: i32, bottom: i32, scroll_y: i32) -> RECT {
    let dy = list_y() - scroll_y;
    r(left, top + dy, right, bottom + dy)
}

/// Clips a physical client RECT vertically to Start's scroll viewport.
pub(super) fn clip_to_vp(rc: RECT) -> Option<RECT> {
    let top = rc.top.max(sc(list_y()));
    let bottom = rc.bottom.min(sc(start_vp_bottom()));
    if bottom > top { Some(RECT { top, bottom, ..rc }) } else { None }
}

pub(super) fn pin_tile_rect(w: i32, idx: usize) -> Option<RECT> {
    let sy = SCROLL_Y.get();
    start_layout(w).nodes.into_iter().find_map(|n| match n {
        StartNode::PinTile { idx: i, left, top, right, bottom } if i == idx => Some(start_node_rect(left, top, right, bottom, sy)),
        _ => None,
    })
}

pub(super) fn clamp_start_scroll(w: i32) {
    let layout = start_layout(w);
    let max_y = max_scroll_y(layout.content_h);
    SCROLL_Y.set(SCROLL_Y.get().clamp(0, max_y));
    let total = layout.pin_count + layout.app_count;
    SEL.set(SEL.get().min(total.saturating_sub(1)));
}

/// Moves Start's keyboard selection across Pinned and All (skipping headers) and scrolls it into view.
pub(super) fn move_start_sel(w: i32, wp: usize) -> bool {
    let layout = start_layout(w);
    let total = layout.pin_count + layout.app_count;
    if total == 0 {
        return false;
    }
    let cur = SEL.get().min(total - 1);
    let in_pin = cur < layout.pin_count;
    let is_lr = wp == VK_LEFT as usize || wp == VK_RIGHT as usize;
    if is_lr && !in_pin && !layout.all_grid {
        return false;
    }
    let next = if in_pin {
        match wp as u16 {
            VK_LEFT => cur.saturating_sub(1),
            VK_RIGHT => (cur + 1).min(total - 1),
            VK_UP => cur.saturating_sub(GRID_COLS),
            VK_DOWN => {
                if cur + GRID_COLS < layout.pin_count {
                    cur + GRID_COLS
                } else if cur / GRID_COLS < (layout.pin_count - 1) / GRID_COLS {
                    layout.pin_count - 1
                } else if layout.app_count > 0 {
                    if layout.all_grid {
                        layout.pin_count + (cur % GRID_COLS).min(layout.app_count - 1)
                    } else {
                        layout.pin_count
                    }
                } else {
                    cur
                }
            }
            _ => cur,
        }
    } else {
        let ai = cur - layout.pin_count;
        if layout.all_grid {
            match wp as u16 {
                VK_LEFT => cur.saturating_sub(1),
                VK_RIGHT => (cur + 1).min(total - 1),
                VK_DOWN => (cur + GRID_COLS).min(total - 1),
                VK_UP => {
                    if ai >= GRID_COLS {
                        cur - GRID_COLS
                    } else if layout.pin_count > 0 {
                        let last_row_start = ((layout.pin_count - 1) / GRID_COLS) * GRID_COLS;
                        (last_row_start + ai).min(layout.pin_count - 1)
                    } else {
                        0
                    }
                }
                _ => cur,
            }
        } else {
            match wp as u16 {
                VK_DOWN => (cur + 1).min(total - 1),
                VK_UP => cur.saturating_sub(1),
                _ => cur,
            }
        }
    };
    SEL.set(next);
    let bounds = layout.nodes.iter().find_map(|n| match *n {
        StartNode::PinTile { idx, top, bottom, .. } if next < layout.pin_count && idx == next => Some((top, bottom)),
        StartNode::AppRow { idx, top, bottom, .. } if next >= layout.pin_count && idx == next - layout.pin_count => Some((top, bottom)),
        _ => None,
    });
    if let Some((top, bottom)) = bounds {
        let vp_h = start_vp_h();
        let mut sy = SCROLL_Y.get();
        if next == 0 {
            sy = 0;
        } else if top < sy {
            sy = top;
        } else if bottom > sy + vp_h {
            sy = bottom - vp_h;
        }
        SCROLL_Y.set(sy.clamp(0, max_scroll_y(layout.content_h)));
    }
    true
}

/// Activates the currently selected Start item on Enter (Pinned app/group or All app/folder).
pub(super) unsafe fn activate_start_sel(w: i32) -> bool {
    let query_empty = QUERY.with_borrow(|q| q.is_empty());
    let pin_count = if query_empty { PIN_LAYOUT.lock().unwrap().items.len() } else { 0 };
    let sel = SEL.get();
    if sel < pin_count {
        activate_pin_item(w, sel)
    } else {
        launch(sel - pin_count)
    }
}

#[cfg(test)]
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
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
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

pub(super) fn default_group_name() -> &'static str {
    t!("Новая группа", "New group", ja: "新しいグループ", pt: "Novo grupo", zh: "新建分组", es: "Nuevo grupo", de: "Neue Gruppe", fr: "Nouveau groupe", tr: "Yeni grup", tw: "新群組")
}

pub(super) fn pinned_load() {
    let next = std::fs::read_to_string(pin_file())
        .map(|s| crate::start_pins::PinLayout::parse_with_default(&s, default_group_name()))
        .unwrap_or_default();
    let mut g = PIN_LAYOUT.lock().unwrap();
    if *g != next {
        *g = next;
        PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
    }
}

pub(super) fn save_pins(layout: &crate::start_pins::PinLayout) {
    PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
    let _ = std::fs::write(pin_file(), layout.serialize());
}

pub(super) fn sync_start_after_pin_change(empty_now: bool) {
    if empty_now {
        OPEN_PIN_GROUP.set(None);
        GROUP_RENAME.set(None);
        PIN_DRAG.set(None);
    } else if let Some(og) = OPEN_PIN_GROUP.get() {
        let still_group = matches!(PIN_LAYOUT.lock().unwrap().items.get(og.idx), Some(crate::start_pins::StartItem::Group { .. }));
        if !still_group {
            OPEN_PIN_GROUP.set(None);
            GROUP_RENAME.set(None);
        }
    }
    clamp_start_scroll(size(Kind::Start).0);
}

pub fn start_pinned(path: &str) -> bool {
    PIN_LAYOUT.lock().unwrap().contains(path)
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
    let added = {
        let mut layout = PIN_LAYOUT.lock().unwrap();
        let added = layout.pin(path);
        if added {
            save_pins(&layout);
        }
        added
    };
    if added {
        JUST.set((path.to_string(), unsafe { now_ms() }));
    }
    added
}

/// Adds the app to the Start panel, or removes it when it is already there.
pub fn start_toggle(path: &str) {
    let empty_now = {
        let mut layout = PIN_LAYOUT.lock().unwrap();
        layout.toggle(path);
        save_pins(&layout);
        layout.is_empty()
    };
    sync_start_after_pin_change(empty_now);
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
                let mut added = false;
                for line in found.iter().filter(|l| has_exe_suffix(l)).take(12) {
                    let w = wide(line);
                    if apps.iter().any(|a| a.path == w) {
                        continue;
                    }
                    let name = std::path::Path::new(line).file_stem().unwrap_or_default().to_string_lossy().to_string();
                    apps.push(AppEntry::new(name, w, true));
                    added = true;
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
    let apps = APPS.lock().unwrap();
    let res: Vec<usize> = if q.is_empty() {
        let paths: Vec<String> = apps.iter().map(|a| a.path_str.clone()).collect();
        grouped(&paths, vec![], &OPEN_GROUP.lock().unwrap())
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

/// Display name for a pinned path: matches an installed Start app when known, else the capitalized file stem.
pub(super) fn app_name_for_path(apps: &[AppEntry], path: &str) -> String {
    if let Some(a) = apps.iter().find(|a| a.path_str.eq_ignore_ascii_case(path)) {
        return a.name.clone();
    }
    let stem = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().to_string();
    stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect()
}

/// Launches an app by path (updating search launch counts for Store apps).
pub(super) unsafe fn launch_path(path: &str) {
    let store_name = APPS.lock().unwrap().iter().find(|a| a.path_str.eq_ignore_ascii_case(path) && a.is_store).map(|a| a.name.clone());
    if let Some(name) = store_name {
        bump_name(&name);
    }
    open(&wide(path));
}

/// Activates a top-level item on the Pinned page: launches an app (returning true) or opens a Pinned Group card (false).
pub(super) unsafe fn activate_pin_item(w: i32, idx: usize) -> bool {
    let item = PIN_LAYOUT.lock().unwrap().items.get(idx).cloned();
    match item {
        Some(crate::start_pins::StartItem::App(path)) => {
            launch_path(&path);
            true
        }
        Some(crate::start_pins::StartItem::Group { .. }) => {
            let from = pin_tile_rect(w, idx).unwrap_or_else(|| r(w / 2 - 44, list_y(), w / 2 + 44, list_y() + PIN_H));
            OPEN_PIN_GROUP.set(Some(OpenPinGroup { idx, from, t0: std::time::Instant::now() }));
            GROUP_RENAME.set(None);
            false
        }
        None => false,
    }
}

pub(super) fn pt_in_rect(rc: RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

/// Centered 4-column card rect for an open Pinned Group (in physical client px).
pub(super) fn group_card_rect(w: i32, h: i32, member_count: usize) -> RECT {
    let rows = member_count.div_ceil(GROUP_COLS).clamp(1, 4) as i32;
    let card_h = GROUP_TITLE_H + rows * GRID_H + 16;
    let left = (w - GROUP_CARD_W) / 2;
    let top = ((h - card_h) / 2).max(24);
    r(left, top, left + GROUP_CARD_W, top + card_h)
}

/// Group title bar rect inside the open Pinned Group card.
pub(super) fn group_title_rect(card: RECT) -> RECT {
    RECT { left: card.left + sc(16), top: card.top + sc(10), right: card.right - sc(16), bottom: card.top + sc(42) }
}

/// Rect of member `j` inside the open Pinned Group card's 4-column grid.
pub(super) fn group_member_rect(card: RECT, j: usize) -> RECT {
    let (col, row) = ((j % GROUP_COLS) as i32, (j / GROUP_COLS) as i32);
    let cw = (card.right - card.left - sc(32)) / GROUP_COLS as i32;
    let left = card.left + sc(16) + col * cw;
    let top = card.top + sc(GROUP_TITLE_H) + row * sc(GRID_H);
    RECT { left, top, right: left + cw, bottom: top + sc(GRID_H) }
}

/// Returns (group_name, member_paths) if a Pinned Group card is currently open and still valid.
pub(super) fn open_group_snapshot() -> Option<(OpenPinGroup, String, Vec<String>)> {
    let og = OPEN_PIN_GROUP.get()?;
    let layout = PIN_LAYOUT.lock().unwrap();
    match layout.items.get(og.idx) {
        Some(crate::start_pins::StartItem::Group { name, apps }) => Some((og, name.clone(), apps.clone())),
        _ => None,
    }
}

pub(super) unsafe fn start_group_rename(hw: HWND, title_rc: RECT, x: i32) {
    let existing = GROUP_RENAME.with_borrow(|slot| slot.as_ref().map(|r| r.buf.clone()));
    if let Some(buf) = existing {
        let hit = group_rename_hit_char(hw, title_rc, &buf, x);
        GROUP_RENAME.with_borrow_mut(|slot| if let Some(r) = slot.as_mut() {
            r.cursor = hit;
            r.anchor = hit;
            r.dragging = true;
        });
        return;
    }
    if let Some((_, name, _)) = open_group_snapshot() {
        let hit = group_rename_hit_char(hw, title_rc, &name, x);
        GROUP_RENAME.set(Some(GroupRename { buf: name, cursor: hit, anchor: hit, dragging: true }));
    }
}

pub(super) fn commit_group_rename() {
    let Some(r) = GROUP_RENAME.take() else { return };
    let Some(og) = OPEN_PIN_GROUP.get() else { return };
    let mut layout = PIN_LAYOUT.lock().unwrap();
    if layout.rename_group(og.idx, &r.buf) {
        save_pins(&layout);
    }
}

/// True once the pointer has moved at least 6 logical px from where the mouse button went down.
pub(super) fn drag_crossed(down: (i32, i32), cur: (i32, i32)) -> bool {
    let (dx, dy) = (cur.0 - down.0, cur.1 - down.1);
    let lim = sc(6);
    dx * dx + dy * dy >= lim * lim
}

fn top_drop_hit(pin_layout: &crate::start_pins::PinLayout, w: i32, from: usize, pt: (i32, i32)) -> Option<(usize, crate::start_pins::DropAction, RECT)> {
    if pt.1 < sc(list_y()) || pt.1 >= sc(start_vp_bottom()) {
        return None;
    }
    let dragged_is_group = matches!(pin_layout.items.get(from), Some(crate::start_pins::StartItem::Group { .. }));
    let sy = SCROLL_Y.get();
    let cw = (w - 24) / GRID_COLS as i32;
    let pin_top = START_HEADER_H;
    for idx in 0..pin_layout.items.len() {
        let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
        let rc = start_node_rect(12 + c * cw, pin_top + row * PIN_H, 12 + (c + 1) * cw, pin_top + (row + 1) * PIN_H, sy);
        if pt_in_rect(rc, pt.0, pt.1) {
            let action = crate::start_pins::classify_drop(dragged_is_group, from, idx, pt.0 - rc.left, rc.right - rc.left);
            return Some((idx, action, rc));
        }
    }
    None
}

pub(super) fn clear_tile_glide() {
    TILE_GLIDE.with_borrow_mut(HashMap::clear);
}

pub(super) fn pin_item_glide_key(item: &crate::start_pins::StartItem) -> String {
    match item {
        crate::start_pins::StartItem::App(p) => format!("a:{}", p.to_lowercase()),
        crate::start_pins::StartItem::Group { name, apps } => {
            format!("g:{}:{}", name, apps.first().map(|s| s.to_lowercase()).unwrap_or_default())
        }
    }
}

pub(super) fn group_member_glide_key(path: &str) -> String {
    format!("m:{}", path.to_lowercase())
}

fn tile_glide_current(key: &str, now: std::time::Instant) -> (f32, f32) {
    TILE_GLIDE.with_borrow(|m| {
        let Some(&(dx, dy, t0)) = m.get(key) else { return (0.0, 0.0) };
        let elapsed = now.saturating_duration_since(t0).as_secs_f32() * 1000.0;
        if elapsed >= TILE_GLIDE_MS {
            return (0.0, 0.0);
        }
        let rem = 1.0 - ease(elapsed / TILE_GLIDE_MS);
        (dx * rem, dy * rem)
    })
}

pub(super) fn tile_glide_offset(key: &str, now: std::time::Instant) -> (i32, i32) {
    let (off, active) = TILE_GLIDE.with_borrow_mut(|m| {
        let Some(&(dx, dy, t0)) = m.get(key) else { return ((0, 0), false) };
        let elapsed = now.saturating_duration_since(t0).as_secs_f32() * 1000.0;
        if elapsed >= TILE_GLIDE_MS {
            m.remove(key);
            return ((0, 0), false);
        }
        let rem = 1.0 - ease(elapsed / TILE_GLIDE_MS);
        (((dx * rem).round() as i32, (dy * rem).round() as i32), true)
    });
    if active {
        BUSY.set(true);
    }
    off
}

/// Live-reorders Pinned tiles in memory during WM_MOUSEMOVE and seeds TILE_GLIDE offsets for displaced tiles.
pub(super) unsafe fn live_pin_drag(d: &mut PinDrag) {
    let (w, h) = size(Kind::Start);
    match d.src {
        PinDragSrc::Top(from) => {
            let mut layout = PIN_LAYOUT.lock().unwrap();
            let Some((_, crate::start_pins::DropAction::Reorder(to), _)) = top_drop_hit(&layout, w, from, d.cur) else {
                return;
            };
            if to == from {
                return;
            }
            let now = std::time::Instant::now();
            let sy = SCROLL_Y.get();
            let cw = (w - 24) / GRID_COLS as i32;
            let slot_xy = |idx: usize| -> (i32, i32) {
                let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
                let rc = start_node_rect(12 + c * cw, START_HEADER_H + row * PIN_H, 12 + (c + 1) * cw, START_HEADER_H + (row + 1) * PIN_H, sy);
                (rc.left, rc.top)
            };
            let old_pos: Vec<(String, f32, f32)> = layout.items.iter().enumerate().map(|(i, item)| {
                let key = pin_item_glide_key(item);
                let (bx, by) = slot_xy(i);
                let (gx, gy) = tile_glide_current(&key, now);
                (key, bx as f32 + gx, by as f32 + gy)
            }).collect();
            if !layout.reorder_top(from, to) {
                return;
            }
            d.src = PinDragSrc::Top(to);
            d.dirty = true;
            PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
            let old_map: HashMap<&str, (f32, f32)> = old_pos.iter().map(|(k, x, y)| (k.as_str(), (*x, *y))).collect();
            TILE_GLIDE.with_borrow_mut(|m| {
                for (i, item) in layout.items.iter().enumerate() {
                    if i == to {
                        continue;
                    }
                    let key = pin_item_glide_key(item);
                    if let Some(&(ox, oy)) = old_map.get(key.as_str()) {
                        let (nx, ny) = slot_xy(i);
                        let (dx, dy) = (ox - nx as f32, oy - ny as f32);
                        if dx.abs() > 0.5 || dy.abs() > 0.5 {
                            m.insert(key, (dx, dy, now));
                        } else {
                            m.remove(&key);
                        }
                    }
                }
            });
        }
        PinDragSrc::Member { group, member } => {
            let mut layout = PIN_LAYOUT.lock().unwrap();
            let member_count = match layout.items.get(group) {
                Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.len(),
                _ => return,
            };
            if member_count == 0 {
                return;
            }
            let card = group_card_rect(w, h, member_count);
            if !pt_in_rect(card, d.cur.0, d.cur.1) {
                return;
            }
            let mut to = None;
            for j in 0..member_count {
                let mrc = group_member_rect(card, j);
                if mrc.bottom <= card.bottom && pt_in_rect(mrc, d.cur.0, d.cur.1) {
                    to = Some(crate::start_pins::reorder_index(member, j, d.cur.0 - mrc.left, mrc.right - mrc.left));
                    break;
                }
            }
            let Some(to) = to else { return };
            if to == member {
                return;
            }
            let now = std::time::Instant::now();
            let old_pos: Vec<(String, f32, f32)> = match layout.items.get(group) {
                Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.iter().enumerate().map(|(j, path)| {
                    let key = group_member_glide_key(path);
                    let mrc = group_member_rect(card, j);
                    let (gx, gy) = tile_glide_current(&key, now);
                    (key, mrc.left as f32 + gx, mrc.top as f32 + gy)
                }).collect(),
                _ => return,
            };
            if !layout.reorder_in_group(group, member, to) {
                return;
            }
            d.src = PinDragSrc::Member { group, member: to };
            d.dirty = true;
            PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
            let old_map: HashMap<&str, (f32, f32)> = old_pos.iter().map(|(k, x, y)| (k.as_str(), (*x, *y))).collect();
            if let Some(crate::start_pins::StartItem::Group { apps, .. }) = layout.items.get(group) {
                TILE_GLIDE.with_borrow_mut(|m| {
                    for (j, path) in apps.iter().enumerate() {
                        if j == to {
                            continue;
                        }
                        let key = group_member_glide_key(path);
                        if let Some(&(ox, oy)) = old_map.get(key.as_str()) {
                            let mrc = group_member_rect(card, j);
                            let (dx, dy) = (ox - mrc.left as f32, oy - mrc.top as f32);
                            if dx.abs() > 0.5 || dy.abs() > 0.5 {
                                m.insert(key, (dx, dy, now));
                            } else {
                                m.remove(&key);
                            }
                        }
                    }
                });
            }
        }
    }
}

/// Drop preview for an active top-level Pinned tile drag: (hovered_idx, DropAction, target_rect).
pub(super) fn pin_drop_preview(w: i32, d: PinDrag) -> Option<(usize, crate::start_pins::DropAction, RECT)> {
    let PinDragSrc::Top(from) = d.src else { return None };
    if !d.active {
        return None;
    }
    let layout = PIN_LAYOUT.lock().unwrap();
    top_drop_hit(&layout, w, from, d.cur)
}

/// Finishes a Pinned tile mouse press: executes a drag-and-drop mutation if active, or a normal click otherwise.
pub(super) unsafe fn finish_pin_drag(hw: HWND, d: PinDrag, x: i32, y: i32) {
    if d.active {
        ReleaseCapture();
    }
    let (w, h) = size(Kind::Start);
    if !d.active {
        match d.src {
            PinDragSrc::Top(idx) => {
                if activate_pin_item(w, idx) {
                    close();
                    return;
                }
            }
            PinDragSrc::Member { group, member } => {
                let path = PIN_LAYOUT.lock().unwrap().items.get(group).and_then(|it| match it {
                    crate::start_pins::StartItem::Group { apps, .. } => apps.get(member).cloned(),
                    _ => None,
                });
                if let Some(path) = path {
                    launch_path(&path);
                    close();
                    return;
                }
            }
        }
        if FLY.get().is_some() {
            InvalidateRect(hw, null(), 0);
        }
        return;
    }

    let now = std::time::Instant::now();
    match d.src {
        PinDragSrc::Top(from) => {
            let mut layout = PIN_LAYOUT.lock().unwrap();
            let sy = SCROLL_Y.get();
            let cw = (w - 24) / GRID_COLS as i32;
            let slot_rect = |idx: usize| -> RECT {
                let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
                start_node_rect(12 + c * cw, START_HEADER_H + row * PIN_H, 12 + (c + 1) * cw, START_HEADER_H + (row + 1) * PIN_H, sy)
            };
            let old_pos: Vec<(String, f32, f32)> = layout.items.iter().enumerate().map(|(i, item)| {
                let key = pin_item_glide_key(item);
                let rc = slot_rect(i);
                if i == from {
                    // Align released tile center with floating ghost center so there is zero pop on drop.
                    (key, (x - (rc.right - rc.left) / 2) as f32, (y - sc(PIN_H) / 2) as f32)
                } else {
                    let (gx, gy) = tile_glide_current(&key, now);
                    (key, rc.left as f32 + gx, rc.top as f32 + gy)
                }
            }).collect();
            let hit_slot = top_drop_hit(&layout, w, from, (x, y)).map(|(_, action, _)| action);
            let changed = match hit_slot {
                Some(crate::start_pins::DropAction::StackOn(target)) => {
                    layout.drop_on_top(from, target, default_group_name()).is_some() || layout.reorder_top(from, target)
                }
                Some(crate::start_pins::DropAction::Reorder(target)) => layout.reorder_top(from, target),
                None if y >= sc(list_y()) && y < sc(start_vp_bottom()) && !layout.items.is_empty() => {
                    let pin_top = sc(list_y() + START_HEADER_H - sy);
                    let pin_bot = sc(list_y() + START_HEADER_H + layout.items.len().div_ceil(GRID_COLS) as i32 * PIN_H - sy);
                    if y >= pin_top && y < pin_bot {
                        let last = layout.items.len() - 1;
                        layout.reorder_top(from, last)
                    } else {
                        false
                    }
                }
                None => false,
            };
            let old_map: HashMap<&str, (f32, f32)> = old_pos.iter().map(|(k, ox, oy)| (k.as_str(), (*ox, *oy))).collect();
            TILE_GLIDE.with_borrow_mut(|m| {
                for (i, item) in layout.items.iter().enumerate() {
                    let key = pin_item_glide_key(item);
                    if let Some(&(ox, oy)) = old_map.get(key.as_str()) {
                        let rc = slot_rect(i);
                        let (dx, dy) = (ox - rc.left as f32, oy - rc.top as f32);
                        if dx.abs() > 0.5 || dy.abs() > 0.5 {
                            m.insert(key, (dx, dy, now));
                        } else {
                            m.remove(&key);
                        }
                    }
                }
            });
            if changed || d.dirty {
                save_pins(&layout);
            }
        }
        PinDragSrc::Member { group, member } => {
            let member_count = match PIN_LAYOUT.lock().unwrap().items.get(group) {
                Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.len(),
                _ => 0,
            };
            if member_count == 0 {
                return;
            }
            let card = group_card_rect(w, h, member_count);
            if pt_in_rect(card, x, y) {
                let mut to = None;
                for j in 0..member_count {
                    let mrc = group_member_rect(card, j);
                    if mrc.bottom <= card.bottom && pt_in_rect(mrc, x, y) {
                        to = Some(crate::start_pins::reorder_index(member, j, x - mrc.left, mrc.right - mrc.left));
                        break;
                    }
                }
                let to = to.unwrap_or(member_count - 1);
                let mut layout = PIN_LAYOUT.lock().unwrap();
                let old_pos: Vec<(String, f32, f32)> = match layout.items.get(group) {
                    Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.iter().enumerate().map(|(j, path)| {
                        let key = group_member_glide_key(path);
                        let mrc = group_member_rect(card, j);
                        if j == member {
                            (key, (x - (mrc.right - mrc.left) / 2) as f32, (y - sc(PIN_H) / 2) as f32)
                        } else {
                            let (gx, gy) = tile_glide_current(&key, now);
                            (key, mrc.left as f32 + gx, mrc.top as f32 + gy)
                        }
                    }).collect(),
                    _ => Vec::new(),
                };
                let changed = layout.reorder_in_group(group, member, to);
                let old_map: HashMap<&str, (f32, f32)> = old_pos.iter().map(|(k, ox, oy)| (k.as_str(), (*ox, *oy))).collect();
                if let Some(crate::start_pins::StartItem::Group { apps, .. }) = layout.items.get(group) {
                    TILE_GLIDE.with_borrow_mut(|m| {
                        for (j, path) in apps.iter().enumerate() {
                            let key = group_member_glide_key(path);
                            if let Some(&(ox, oy)) = old_map.get(key.as_str()) {
                                let mrc = group_member_rect(card, j);
                                let (dx, dy) = (ox - mrc.left as f32, oy - mrc.top as f32);
                                if dx.abs() > 0.5 || dy.abs() > 0.5 {
                                    m.insert(key, (dx, dy, now));
                                } else {
                                    m.remove(&key);
                                }
                            }
                        }
                    });
                }
                if changed || d.dirty {
                    save_pins(&layout);
                }
            } else {
                let dissolved = {
                    let mut layout = PIN_LAYOUT.lock().unwrap();
                    if layout.ungroup_item(group, member, None) || d.dirty {
                        save_pins(&layout);
                    }
                    !matches!(layout.items.get(group), Some(crate::start_pins::StartItem::Group { .. }))
                };
                if dissolved {
                    OPEN_PIN_GROUP.set(None);
                    GROUP_RENAME.set(None);
                }
            }
        }
    }
    if FLY.get().is_some() {
        InvalidateRect(hw, null(), 0);
    }
}
