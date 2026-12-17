//! Goto submenu: bookmarks (`goto.txt`), quick access, drives, and copy/move to favorite folders.
use std::{
    env, fs,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::HWND,
    Storage::FileSystem::GetLogicalDrives,
    UI::{
        Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL},
        Shell::{SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW},
        WindowsAndMessaging::{CreatePopupMenu, HMENU, SW_SHOWNORMAL},
    },
};
use winrust_common::{t, tf};
use crate::{ST, desk, jobs, load, menu, pins, reload, sh, tab_open, tab_select, w, warn};

pub const MENU_GOTO_BASE: u32 = 0x9200;
const MENU_GOTO_MAX: u32 = 0x93FF;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind { Folder, File, App }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GotoItem {
    pub group: Option<String>,
    pub label: String,
    pub target: String,
    pub args: String,
    pub admin: bool,
    pub kind: ItemKind,
}

#[derive(Clone, Debug)]
pub enum GotoAction {
    Open(GotoItem),
    CopyTo(PathBuf),
    MoveTo(PathBuf),
    AddPath { path: PathBuf, group: Option<String> },
    OpenConfig,
}

#[derive(Clone, Debug)]
pub struct GotoEntry {
    pub id: u32,
    pub action: GotoAction,
}

pub fn config_path() -> Option<PathBuf> {
    env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"WinRust\goto.txt"))
}

pub fn infer_kind(target: &str) -> ItemKind {
    let p = Path::new(target);
    if p.is_dir() { return ItemKind::Folder; }
    let low = target.to_ascii_lowercase();
    if [".exe", ".bat", ".cmd", ".lnk", ".msc", ".com"].iter().any(|e| low.ends_with(e)) { return ItemKind::App; }
    if p.is_file() { return ItemKind::File; }
    if !target.contains(['\\', '/']) { return ItemKind::App; }
    if p.extension().is_none() { ItemKind::Folder } else { ItemKind::File }
}

fn glyph_for(kind: ItemKind) -> &'static str {
    match kind { ItemKind::Folder => "\u{E8B7}", ItemKind::File => "\u{E8A5}", ItemKind::App => "\u{E7AC}" }
}

pub fn parse_config(text: &str) -> Vec<GotoItem> {
    let mut out = Vec::new();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') { continue; }
        let (group, label, rhs) = if let Some((lhs, rhs)) = line.split_once('=') {
            let lhs = lhs.trim();
            let (g, l) = match lhs.split_once('/') {
                Some((g, l)) if !g.trim().is_empty() && !l.trim().is_empty() => (Some(g.trim().to_string()), l.trim().to_string()),
                _ => (None, lhs.to_string()),
            };
            (g, l, rhs.trim())
        } else {
            let clean = line.trim_matches('"');
            let lbl = Path::new(clean).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| clean.to_string());
            (None, lbl, clean)
        };
        let parts: Vec<&str> = rhs.split('|').map(str::trim).collect();
        let target = parts.first().copied().unwrap_or("").trim_matches('"').to_string();
        if target.is_empty() { continue; }
        let (mut args, mut admin) = (String::new(), false);
        for extra in parts.iter().skip(1) {
            if extra.eq_ignore_ascii_case("admin") || extra.eq_ignore_ascii_case("runas") { admin = true; }
            else if !extra.is_empty() && args.is_empty() { args = (*extra).to_string(); }
        }
        let kind = infer_kind(&target);
        let label = if label.is_empty() {
            Path::new(&target).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| target.clone())
        } else { label };
        out.push(GotoItem { group, label, target, args, admin, kind });
    }
    out
}

pub fn load_items() -> Vec<GotoItem> {
    config_path().and_then(|p| fs::read_to_string(p).ok()).map(|s| parse_config(&s)).unwrap_or_default()
}

fn local_drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u32).filter(|&i| (mask & (1 << i)) != 0).map(|i| PathBuf::from(format!("{}:\\", (b'A' + i as u8) as char))).collect()
}

fn can_transfer_to(selection: &[PathBuf], dest: &Path, is_move: bool) -> bool {
    if selection.iter().any(|p| dest.ancestors().any(|a| pins::same_path(a, p))) { return false; } // case-insensitive self/descendant guard
    if is_move && selection.iter().all(|p| p.parent().is_some_and(|par| pins::same_path(par, dest))) { return false; }
    true
}

fn favorite_folders(custom: &[GotoItem]) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut push_unique = |label: String, path: PathBuf| {
        if path.is_dir() && !out.iter().any(|(_, e)| pins::same_path(e, &path)) { out.push((label, path)); }
    };
    for it in custom {
        if it.kind == ItemKind::Folder {
            let lbl = match &it.group { Some(g) => format!("{g} / {}", it.label), None => it.label.clone() };
            push_unique(lbl, PathBuf::from(&it.target));
        }
    }
    let known = pins::known_folders();
    for p in pins::load(&known) {
        let lbl = known.iter().find(|k| pins::same_path(&k.path, &p)).map(|k| k.label.to_string())
            .or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| p.to_string_lossy().into_owned());
        push_unique(lbl, p);
    }
    out
}

pub unsafe fn append_submenu(parent_menu: HMENU, selection: &[PathBuf], cur_dir: Option<&Path>) -> Vec<GotoEntry> {
    let custom = load_items();
    let mut entries = Vec::new();
    let mut next_id = MENU_GOTO_BASE;
    let mut alloc = |action: GotoAction| -> Option<usize> {
        if next_id > MENU_GOTO_MAX { return None; }
        let id = next_id;
        next_id += 1;
        entries.push(GotoEntry { id, action });
        Some(id as usize)
    };

    let sub = unsafe { CreatePopupMenu() };

    // 1. Copy / Move selected files to favorite folders
    if !selection.is_empty() {
        let favs = favorite_folders(&custom);
        let copy_targets: Vec<_> = favs.iter().filter(|(_, d)| can_transfer_to(selection, d, false)).collect();
        let move_targets: Vec<_> = favs.iter().filter(|(_, d)| can_transfer_to(selection, d, true)).collect();
        if !copy_targets.is_empty() || !move_targets.is_empty() {
            if !copy_targets.is_empty() {
                let csub = unsafe { CreatePopupMenu() };
                for (lbl, dir) in copy_targets {
                    if let Some(id) = alloc(GotoAction::CopyTo(dir.clone())) { unsafe { menu::item(csub, id, "\u{E8B7}", lbl, false) }; }
                }
                let lbl = t!("Копировать в", "Copy to", ja: "コピー先", pt: "Copiar para", zh: "复制到", es: "Copiar a", de: "Kopieren nach", fr: "Copier vers", tr: "Kopyala", tw: "複製到", ko: "복사 위치");
                unsafe { menu::submenu(sub, "\u{E8C8}", lbl, csub) };
            }
            if !move_targets.is_empty() {
                let msub = unsafe { CreatePopupMenu() };
                for (lbl, dir) in move_targets {
                    if let Some(id) = alloc(GotoAction::MoveTo(dir.clone())) { unsafe { menu::item(msub, id, "\u{E8B7}", lbl, false) }; }
                }
                let lbl = t!("Переместить в", "Move to", ja: "移動先", pt: "Mover para", zh: "移动到", es: "Mover a", de: "Verschieben nach", fr: "Déplacer vers", tr: "Taşı", tw: "移動到", ko: "이동 위치");
                unsafe { menu::submenu(sub, "\u{E8DE}", lbl, msub) };
            }
            unsafe { menu::sep(sub) };
        }
    }

    let add_target: Option<(PathBuf, bool)> = match selection {
        [single] if single.is_absolute() && !sh::is_portable(single) => Some((single.clone(), false)),
        [] => cur_dir.filter(|d| d.is_dir() && d.is_absolute()).map(|d| (d.to_path_buf(), true)),
        _ => None,
    };

    // 2. User bookmarks from goto.txt (preserving group order + per-group "+ Add")
    let (mut groups, mut ungrouped): (Vec<(String, Vec<&GotoItem>)>, Vec<&GotoItem>) = (Vec::new(), Vec::new());
    for it in &custom {
        if let Some(g) = &it.group {
            if let Some((_, list)) = groups.iter_mut().find(|(name, _)| name == g) { list.push(it); }
            else { groups.push((g.clone(), vec![it])); }
        } else { ungrouped.push(it); }
    }
    for it in &ungrouped {
        if let Some(id) = alloc(GotoAction::Open((*it).clone())) { unsafe { menu::item(sub, id, glyph_for(it.kind), &it.label, false) }; }
    }
    for (gname, list) in &groups {
        let gsub = unsafe { CreatePopupMenu() };
        for it in list {
            if let Some(id) = alloc(GotoAction::Open((*it).clone())) { unsafe { menu::item(gsub, id, glyph_for(it.kind), &it.label, false) }; }
        }
        if let Some((target_path, is_cur_dir)) = &add_target {
            if let Some(id) = alloc(GotoAction::AddPath { path: target_path.clone(), group: Some(gname.clone()) }) {
                let lbl = if *is_cur_dir {
                    t!("Добавить папку", "Add folder", ja: "このフォルダーを追加", pt: "Adicionar pasta", zh: "添加当前目录", es: "Añadir carpeta", de: "Ordner hinzufügen", fr: "Ajouter ce dossier", tr: "Klasörü ekle", tw: "新增目前資料夾", ko: "현재 폴더 추가")
                } else {
                    t!("Добавить сюда", "Add here", ja: "ここに追加", pt: "Adicionar aqui", zh: "添加到此", es: "Añadir aquí", de: "Hier hinzufügen", fr: "Ajouter ici", tr: "Buraya ekle", tw: "新增至此", ko: "여기에 추가")
                };
                unsafe { menu::sep(gsub); menu::item(gsub, id, "\u{E710}", lbl, false); }
            }
        }
        unsafe { menu::submenu(sub, "\u{E838}", gname, gsub) };
    }
    if !custom.is_empty() { unsafe { menu::sep(sub) }; }

    // 3. Built-in Quick Access & Drives
    let known = pins::known_folders();
    let pinned = pins::load(&known);
    if !pinned.is_empty() {
        let qa = unsafe { CreatePopupMenu() };
        for p in pinned {
            let lbl = known.iter().find(|k| pins::same_path(&k.path, &p)).map(|k| k.label.to_string())
                .or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| p.to_string_lossy().into_owned());
            let glyph = known.iter().find(|k| pins::same_path(&k.path, &p)).map(|k| k.glyph).unwrap_or("\u{E8B7}");
            let item = GotoItem { group: None, label: lbl.clone(), target: p.to_string_lossy().into_owned(), args: String::new(), admin: false, kind: ItemKind::Folder };
            if let Some(id) = alloc(GotoAction::Open(item)) { unsafe { menu::item(qa, id, glyph, &lbl, false) }; }
        }
        let qa_lbl = t!("Быстрый доступ", "Quick access", ja: "クイック アクセス", pt: "Acesso rápido", zh: "快速访问", es: "Acceso rápido", de: "Schnellzugriff", fr: "Accès rapide", tr: "Hızlı erişim", tw: "快速存取", ko: "빠른 액세스");
        unsafe { menu::submenu(sub, "\u{E718}", qa_lbl, qa) };
    }

    let drives = local_drives();
    if !drives.is_empty() {
        let dsub = unsafe { CreatePopupMenu() };
        for d in drives {
            let lbl = d.to_string_lossy().into_owned();
            let item = GotoItem { group: None, label: lbl.clone(), target: lbl.clone(), args: String::new(), admin: false, kind: ItemKind::Folder };
            if let Some(id) = alloc(GotoAction::Open(item)) { unsafe { menu::item(dsub, id, "\u{EDA2}", &lbl, false) }; }
        }
        let drv_lbl = t!("Диски", "Drives", ja: "ドライブ", pt: "Unidades", zh: "本地磁盘", es: "Unidades", de: "Laufwerke", fr: "Lecteurs", tr: "Sürücüler", tw: "本機磁碟", ko: "드라이브");
        unsafe { menu::submenu(sub, "\u{EDA2}", drv_lbl, dsub) };
    }

    // 4. Root 1-click bookmarking & Edit goto.txt
    unsafe { menu::sep(sub) };
    if let Some((target_path, is_cur_dir)) = add_target {
        if let Some(id) = alloc(GotoAction::AddPath { path: target_path, group: None }) {
            let lbl = if is_cur_dir {
                t!("Добавить папку", "Add folder", ja: "このフォルダーを追加", pt: "Adicionar pasta", zh: "添加当前目录", es: "Añadir carpeta", de: "Ordner hinzufügen", fr: "Ajouter ce dossier", tr: "Klasörü ekle", tw: "新增目前資料夾", ko: "현재 폴더 추가")
            } else {
                t!("Добавить", "Add", ja: "追加", pt: "Adicionar", zh: "添加", es: "Añadir", de: "Hinzufügen", fr: "Ajouter", tr: "Ekle", tw: "新增", ko: "추가")
            };
            unsafe { menu::item(sub, id, "\u{E710}", lbl, false) };
        }
    }
    if let Some(id) = alloc(GotoAction::OpenConfig) {
        let lbl = t!("Изменить…", "Edit…", ja: "編集…", pt: "Editar…", zh: "编辑…", es: "Editar…", de: "Bearbeiten…", fr: "Modifier…", tr: "Düzenle…", tw: "編輯…", ko: "편집…");
        unsafe { menu::item(sub, id, "\u{E70F}", lbl, false) };
    }

    let title = t!("Перейти", "Goto", ja: "移動", pt: "Ir para", zh: "前往", es: "Ir a", de: "Gehe zu", fr: "Aller à", tr: "Git", tw: "前往", ko: "이동");
    unsafe { menu::submenu(parent_menu, "\u{E72A}", title, sub) };
    entries
}

pub fn is_goto_id(id: u32) -> bool { (MENU_GOTO_BASE..=MENU_GOTO_MAX).contains(&id) }

pub fn execute(h: HWND, id: u32, entries: &[GotoEntry], selection: &[PathBuf]) -> bool {
    let Some(entry) = entries.iter().find(|e| e.id == id) else { return false };
    match &entry.action {
        GotoAction::Open(item) => open_item(h, item),
        GotoAction::CopyTo(dest) => transfer_to(h, selection, dest, false),
        GotoAction::MoveTo(dest) => transfer_to(h, selection, dest, true),
        GotoAction::AddPath { path, group } => { let _ = append_bookmark(path, group.as_deref()); }
        GotoAction::OpenConfig => open_config_file(h),
    }
    true
}

fn open_item(h: HWND, item: &GotoItem) {
    let path = PathBuf::from(&item.target);
    if item.kind == ItemKind::Folder {
        if !path.is_dir() {
            let msg = tf!("Папка не найдена: {}", "Folder not found: {}", ja: "フォルダーが見つかりません: {}", pt: "Pasta não encontrada: {}", zh: "找不到文件夹：{}", es: "Carpeta no encontrada: {}", de: "Ordner nicht gefunden: {}", fr: "Dossier introuvable : {}", tr: "Klasör bulunamadı: {}", tw: "找不到資料夾：{}", ko: "폴더를 찾을 수 없습니다: {}", &item.target);
            warn(h, &msg);
            return;
        }
        if desk() {
            if let Ok(exe) = env::current_exe() { let _ = std::process::Command::new(exe).arg(&path).spawn(); }
        } else if unsafe { GetKeyState(VK_CONTROL as i32) } < 0 {
            tab_open(path);
            let idx = ST.with_borrow(|st| st.tabs.len().saturating_sub(1));
            tab_select(h, idx);
        } else {
            load(h, path);
        }
        return;
    }
    let verb = if item.admin { "runas" } else { "open" };
    let cwd = path.parent().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let (v, f, a, d) = (w(verb), w(&item.target), w(&item.args), w(&cwd));
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.hwnd = h;
        sei.lpVerb = v.as_ptr();
        sei.lpFile = f.as_ptr();
        sei.lpParameters = if item.args.is_empty() { ptr::null() } else { a.as_ptr() };
        sei.lpDirectory = if cwd.is_empty() { ptr::null() } else { d.as_ptr() };
        sei.nShow = SW_SHOWNORMAL;
        ShellExecuteExW(&mut sei);
    }
}

fn transfer_to(h: HWND, selection: &[PathBuf], dest: &Path, is_move: bool) {
    if selection.is_empty() || !dest.is_dir() || !can_transfer_to(selection, dest, is_move) { return; }
    let dest_buf = dest.to_path_buf();
    let fast = jobs::can_fast_copy(selection, dest)
        && !(is_move && selection.iter().all(|p| jobs::same_volume(p, dest)))
        && !jobs::clashes(selection, dest)
        && jobs::writable(dest);
    if fast && !jobs::busy() {
        jobs::copy(h as isize, selection.to_vec(), dest_buf, is_move);
    } else {
        let _ = sh::fileop(h, if is_move { sh::Op::Move } else { sh::Op::Copy }, selection, &dest_buf);
        if is_move { reload(h); }
    }
}

fn sanitize_label(s: &str) -> String {
    s.chars().map(|c| if matches!(c, '=' | '/' | '\r' | '\n') { '_' } else { c }).collect()
}

pub fn append_bookmark_to_text(existing: &str, group: Option<&str>, path: &Path) -> Option<String> {
    let target = path.to_string_lossy();
    let items = parse_config(existing);
    if items.iter().any(|it| it.group.as_deref() == group && it.target.eq_ignore_ascii_case(&target)) { return None; }
    let raw_label = path.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| target.to_string());
    let label = sanitize_label(&raw_label);
    let new_line = match group { Some(g) => format!("{g}/{label} = {target}"), None => format!("{label} = {target}") };
    if let Some(g) = group {
        let prefix = format!("{g}/");
        let lines: Vec<&str> = existing.lines().collect();
        if let Some(last_idx) = lines.iter().rposition(|l| l.trim_start().starts_with(&prefix)) {
            let mut out = Vec::with_capacity(lines.len() + 1);
            for (i, &l) in lines.iter().enumerate() {
                out.push(l.to_string());
                if i == last_idx { out.push(new_line.clone()); }
            }
            return Some(out.join("\n") + "\n");
        }
    }
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') { out.push('\n'); }
    out.push_str(&new_line);
    out.push('\n');
    Some(out)
}

fn default_template() -> &'static str {
    "\
# [Group/]Label = Path or command [| args] [| admin]
"
}

fn append_bookmark(path: &Path, group: Option<&str>) -> std::io::Result<()> {
    let Some(cfg) = config_path() else { return Ok(()) };
    if let Some(dir) = cfg.parent() { fs::create_dir_all(dir)?; }
    let existing = fs::read_to_string(&cfg).unwrap_or_else(|_| default_template().to_string());
    if let Some(updated) = append_bookmark_to_text(&existing, group, path) { fs::write(cfg, updated)?; }
    Ok(())
}

fn open_config_file(h: HWND) {
    let Some(cfg) = config_path() else { return };
    if !cfg.exists() {
        if let Some(dir) = cfg.parent() { let _ = fs::create_dir_all(dir); }
        let _ = fs::write(&cfg, default_template());
    }
    let (v, p) = (w("open"), w(&cfg.to_string_lossy()));
    unsafe { ShellExecuteW(h, v.as_ptr(), p.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_groups_folders_files_apps_and_admin_flag() {
        let txt = "\
# header
Projects/WinRust = C:\\Windows
Tools/Notepad = notepad.exe | -n | admin
Docs/Notes = C:\\demo\\notes.md
C:\\Windows\\notepad.exe
";
        let items = parse_config(txt);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].group.as_deref(), Some("Projects"));
        assert_eq!(items[0].kind, ItemKind::Folder);
        assert_eq!(items[1].group.as_deref(), Some("Tools"));
        assert_eq!(items[1].kind, ItemKind::App);
        assert_eq!(items[1].args, "-n");
        assert!(items[1].admin);
        assert_eq!(items[2].kind, ItemKind::File);
        assert_eq!(items[3].kind, ItemKind::App);
    }

    #[test]
    fn append_bookmark_skips_duplicates_sanitizes_label_and_groups_tidily() {
        let base = "Folders/WinRust = F:\\WinRust\nTools/Notepad = notepad.exe\n";
        assert!(append_bookmark_to_text(base, Some("Folders"), Path::new(r"f:\winrust")).is_none());
        let grouped = append_bookmark_to_text(base, Some("Folders"), Path::new(r"C:\Temp\a=b")).unwrap();
        let lines: Vec<&str> = grouped.lines().collect();
        assert_eq!(lines[1], r"Folders/a_b = C:\Temp\a=b");
        assert_eq!(lines[2], "Tools/Notepad = notepad.exe");
    }

    #[test]
    fn blocks_copy_or_move_into_self_or_same_parent_on_move() {
        let dir = PathBuf::from(r"C:\Work");
        let child = PathBuf::from(r"C:\Work\a.txt");
        assert!(!can_transfer_to(std::slice::from_ref(&dir), &dir, false));
        assert!(!can_transfer_to(std::slice::from_ref(&dir), Path::new(r"c:\work\sub"), false)); // case-insensitive Windows guard
        assert!(can_transfer_to(std::slice::from_ref(&child), &dir, false)); // copy to same folder -> "a - Copy"
        assert!(!can_transfer_to(std::slice::from_ref(&child), Path::new(r"c:\work"), true)); // move to same parent -> skip
    }
}
