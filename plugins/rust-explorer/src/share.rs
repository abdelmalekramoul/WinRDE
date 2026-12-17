//! Share submenu: Windows 11 ModernSharing, LAN QR transfer, auto-detected apps, and `share.txt` targets.
use std::{
    env, fs,
    mem::size_of,
    path::{Path, PathBuf},
    process::Command,
    ptr,
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::{CreatePopupMenu, HMENU, IsWindow, MB_ICONWARNING, MessageBoxW, SW_SHOWNORMAL}},
};
use winrust_common::{t, tf};
use crate::{lan_share, menu, sh, share_qr, w};

pub const MENU_SHARE_BASE: u32 = 0x9100;
const MENU_SHARE_MAX: u32 = 0x91FF;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomTarget {
    pub label: String,
    pub exe: String,
    pub args: String,
    pub exts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareConfig {
    pub targets: Vec<CustomTarget>,
}

#[derive(Clone, Debug)]
pub enum ShareKind {
    SystemShare,
    LanQr,
    Telegram(PathBuf),
    LocalSend(PathBuf),
    Custom(CustomTarget),
    OpenConfig,
}

#[derive(Clone, Debug)]
pub struct ShareEntry {
    pub id: u32,
    pub glyph: &'static str,
    pub label: String,
    pub kind: ShareKind,
    pub sep_before: bool,
}

pub fn config_path() -> Option<PathBuf> {
    env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"WinRust\share.txt"))
}

pub fn parse_config(text: &str) -> ShareConfig {
    let mut cfg = ShareConfig::default();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') { continue; }
        let Some((k, v)) = line.split_once('=') else { continue };
        if !k.trim().eq_ignore_ascii_case("target") { continue; }
        let parts: Vec<&str> = v.split('|').map(str::trim).collect();
        if parts.len() >= 2 && !parts[0].is_empty() && !parts[1].is_empty() {
            let args = parts.get(2).copied().unwrap_or("{paths}").to_string();
            let exts = parts.get(3).copied().unwrap_or("")
                .split([',', ';', ' '])
                .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            cfg.targets.push(CustomTarget {
                label: parts[0].to_string(),
                exe: parts[1].trim_matches('"').to_string(),
                args, exts,
            });
        }
    }
    cfg
}

pub fn load_config() -> ShareConfig {
    config_path().and_then(|p| fs::read_to_string(p).ok()).map(|s| parse_config(&s)).unwrap_or_default()
}

pub fn ext_matches(exts: &[String], paths: &[PathBuf]) -> bool {
    exts.is_empty() || paths.iter().all(|p| {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|want| want.eq_ignore_ascii_case(e)))
    })
}

fn quote_arg(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '\t', '"']) { format!("\"{}\"", s.replace('"', "\\\"")) } else { s.to_string() }
}

pub fn expand_placeholders(template: &str, paths: &[PathBuf]) -> String {
    let first = paths.first().map(|p| p.as_path()).unwrap_or(Path::new(""));
    let all_quoted = paths.iter().map(|p| quote_arg(&p.to_string_lossy())).collect::<Vec<_>>().join(" ");
    template
        .replace("{paths}", &all_quoted)
        .replace("{path}", &quote_arg(&first.to_string_lossy()))
        .replace("{dir}", &quote_arg(&first.parent().map(|p| p.to_string_lossy()).unwrap_or_default()))
        .replace("{name}", &first.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
        .replace("{stem}", &first.file_stem().map(|n| n.to_string_lossy()).unwrap_or_default())
        .replace("{ext}", &first.extension().map(|n| n.to_string_lossy()).unwrap_or_default())
}

pub fn extract_exe_from_command(cmd: &str) -> Option<PathBuf> {
    let s = cmd.trim();
    let exe = if let Some(rest) = s.strip_prefix('"') { rest.split('"').next()? } else { s.split_whitespace().next()? };
    (!exe.is_empty()).then(|| PathBuf::from(exe))
}

fn read_hkcr_default(subkey: &str) -> Option<String> {
    let key_w = w(subkey);
    let mut buf = [0u16; 512];
    let mut bytes = (buf.len() * 2) as u32;
    let st = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key_w.as_ptr(), ptr::null(), RRF_RT_REG_SZ, ptr::null_mut(), buf.as_mut_ptr() as _, &mut bytes) };
    if st != 0 || bytes < 2 { return None; }
    let len = (bytes as usize / 2).min(buf.len());
    let end = buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn detect_telegram() -> Option<PathBuf> {
    if let Some(exe) = read_hkcr_default(r"tg\shell\open\command").and_then(|c| extract_exe_from_command(&c)).filter(|p| p.is_file()) {
        return Some(exe);
    }
    [("APPDATA", r"Telegram Desktop\Telegram.exe"), ("LOCALAPPDATA", r"Telegram Desktop\Telegram.exe"), ("ProgramFiles", r"Telegram Desktop\Telegram.exe")]
        .into_iter().find_map(|(v, rel)| Some(PathBuf::from(env::var_os(v)?).join(rel)).filter(|p| p.is_file()))
}

fn detect_localsend() -> Option<PathBuf> {
    [("LOCALAPPDATA", r"Programs\LocalSend\localsend_app.exe"), ("ProgramFiles", r"LocalSend\localsend_app.exe"), ("ProgramFiles(x86)", r"LocalSend\localsend_app.exe")]
        .into_iter().find_map(|(v, rel)| Some(PathBuf::from(env::var_os(v)?).join(rel)).filter(|p| p.is_file()))
}

pub fn build_entries(paths: &[PathBuf]) -> Vec<ShareEntry> {
    let cfg = load_config();
    let mut out = Vec::new();
    let mut next_id = MENU_SHARE_BASE;
    let mut push = |glyph: &'static str, label: String, kind: ShareKind, sep_before: bool| {
        if next_id <= MENU_SHARE_MAX {
            out.push(ShareEntry { id: next_id, glyph, label, kind, sep_before });
            next_id += 1;
        }
    };

    push(
        "\u{E72D}",
        t!("Системный обмен", "Windows Share", ja: "Windows 共有", pt: "Compartilhar do Windows", zh: "系统分享", es: "Compartir de Windows", de: "Windows-Freigabe", fr: "Partage Windows", tr: "Windows Paylaşımı", tw: "系統分享", ko: "Windows 공유").into(),
        ShareKind::SystemShare,
        false,
    );
    push(
        "\u{ED14}",
        t!("QR-обмен по LAN", "LAN QR", ja: "LAN QR", pt: "QR LAN", zh: "局域网互传", es: "QR LAN", de: "LAN-QR", fr: "QR LAN", tr: "LAN QR", tw: "區域網路互傳", ko: "LAN QR").into(),
        ShareKind::LanQr,
        false,
    );

    if !paths.is_empty() && paths.iter().all(|p| p.is_file()) {
        if let Some(tg) = detect_telegram() { push("\u{E724}", "Telegram".into(), ShareKind::Telegram(tg), false); }
    }
    if let Some(ls) = detect_localsend() { push("\u{E701}", "LocalSend".into(), ShareKind::LocalSend(ls), false); }

    let mut first_custom = true;
    for target in cfg.targets {
        if !ext_matches(&target.exts, paths) { continue; }
        push("\u{E8A7}", target.label.clone(), ShareKind::Custom(target), first_custom);
        first_custom = false;
    }
    push(
        "\u{E713}",
        t!("Изменить…", "Edit…", ja: "編集…", pt: "Editar…", zh: "编辑…", es: "Editar…", de: "Bearbeiten…", fr: "Modifier…", tr: "Düzenle…", tw: "編輯…", ko: "편집…").into(),
        ShareKind::OpenConfig,
        true,
    );
    out
}

pub unsafe fn append_submenu(parent_menu: HMENU, paths: &[PathBuf]) -> Vec<ShareEntry> {
    let entries = build_entries(paths);
    if entries.is_empty() { return entries; }
    let sub = unsafe { CreatePopupMenu() };
    for e in &entries {
        if e.sep_before { unsafe { menu::sep(sub) }; }
        unsafe { menu::item(sub, e.id as usize, e.glyph, &e.label, false) };
    }
    let lbl = t!("Поделиться", "Share", ja: "共有", pt: "Compartilhar", zh: "分享", es: "Compartir", de: "Teilen", fr: "Partager", tr: "Paylaş", tw: "分享", ko: "공유");
    unsafe { menu::submenu(parent_menu, "\u{E72D}", lbl, sub) };
    entries
}

pub fn is_share_id(id: u32) -> bool { (MENU_SHARE_BASE..=MENU_SHARE_MAX).contains(&id) }

pub fn launch_lan_receive(h: HWND, save_dir: PathBuf) {
    launch_lan_session(h as isize, Vec::new(), save_dir);
}

fn launch_lan_session(owner_raw: isize, paths: Vec<PathBuf>, save_dir: PathBuf) {
    let _ = std::thread::Builder::new().name("rx-lan-share-init".into()).spawn(move || {
        match lan_share::start(&paths, save_dir, owner_raw) {
            Ok(running) => {
                let (payload, host) = running.into_parts();
                share_qr::open(payload, host);
            }
            Err(e) => {
                let msg = tf!("Не удалось запустить локальный QR-обмен: {}", "Couldn't start LAN QR transfer: {}", ja: "LAN QR 転送を開始できませんでした: {}", pt: "Não foi possível iniciar a transferência QR LAN: {}", zh: "无法启动局域网扫码互传：{}", es: "No se pudo iniciar la transferencia QR LAN: {}", de: "LAN-QR-Transfer konnte nicht gestartet werden: {}", fr: "Impossible de démarrer le transfert QR LAN : {}", tr: "LAN QR aktarımı başlatılamadı: {}", tw: "無法啟動區域網路掃碼互傳：{}", ko: "LAN QR 전송을 시작할 수 없습니다: {}", e);
                let owner = if owner_raw != 0 && unsafe { IsWindow(owner_raw as HWND) != 0 } { owner_raw as HWND } else { ptr::null_mut() };
                unsafe { MessageBoxW(owner, w(&msg).as_ptr(), w("WinRust Explorer").as_ptr(), MB_ICONWARNING) };
            }
        }
    });
}

pub fn execute(h: HWND, id: u32, entries: &[ShareEntry], paths: &[PathBuf], cur_dir: &Path) -> bool {
    let Some(entry) = entries.iter().find(|e| e.id == id) else { return false };
    match &entry.kind {
        ShareKind::SystemShare => {
            if let Err(e) = show_system_share(h, paths) {
                let msg = tf!("Не удалось открыть системный обмен: {}", "Couldn't open Windows Share: {}", ja: "Windows 共有を開けませんでした: {}", pt: "Não foi possível abrir o Compartilhamento do Windows: {}", zh: "无法打开系统分享面板：{}", es: "No se pudo abrir Compartir de Windows: {}", de: "Windows-Freigabe konnte nicht geöffnet werden: {}", fr: "Impossible d’ouvrir le partage Windows : {}", tr: "Windows Paylaşımı açılamadı: {}", tw: "無法開啟系統分享面板：{}", ko: "Windows 공유를 열 수 없습니다: {}", e);
                unsafe { MessageBoxW(h, w(&msg).as_ptr(), w("WinRust Explorer").as_ptr(), MB_ICONWARNING) };
            }
        }
        ShareKind::LanQr => {
            let save_dir = match paths {
                [single] if single.is_dir() => single.clone(),
                _ if cur_dir.is_dir() => cur_dir.to_path_buf(),
                _ => paths.first().and_then(|p| p.parent()).filter(|p| p.is_dir()).map(Path::to_path_buf).unwrap_or_else(|| cur_dir.to_path_buf()),
            };
            launch_lan_session(h as isize, paths.to_vec(), save_dir);
        }
        ShareKind::Telegram(exe) => {
            let mut cmd = Command::new(exe);
            cmd.arg("-sendpath");
            for p in paths { cmd.arg(p); }
            if let Some(dir) = exe.parent() { cmd.current_dir(dir); }
            let _ = cmd.spawn();
        }
        ShareKind::LocalSend(exe) => {
            let mut cmd = Command::new(exe);
            for p in paths { cmd.arg(p); }
            let _ = cmd.spawn();
        }
        ShareKind::Custom(target) => {
            let args = expand_placeholders(&target.args, paths);
            let cwd = paths.first().and_then(|p| p.parent()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let (verb_w, exe_w, args_w, cwd_w) = (w("open"), w(&target.exe), w(&args), w(&cwd));
            unsafe {
                ShellExecuteW(
                    h, verb_w.as_ptr(), exe_w.as_ptr(),
                    if args.is_empty() { ptr::null() } else { args_w.as_ptr() },
                    if cwd.is_empty() { ptr::null() } else { cwd_w.as_ptr() },
                    SW_SHOWNORMAL,
                );
            }
        }
        ShareKind::OpenConfig => open_config_file(h),
    }
    true
}

fn open_config_file(h: HWND) {
    let Some(path) = config_path() else { return };
    if !path.exists() {
        if let Some(dir) = path.parent() { let _ = fs::create_dir_all(dir); }
        let template = "\
# target = Label | Executable | Args | [ext1,ext2]
# Placeholders: {path} {paths} {dir} {name} {stem} {ext}
";
        let _ = fs::write(&path, template);
    }
    let (verb_w, path_w) = (w("open"), w(&path.to_string_lossy()));
    unsafe { ShellExecuteW(h, verb_w.as_ptr(), path_w.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL) };
}

// ---------- Native Windows 11 Share Sheet (ModernSharing COM + IOleWindow site) ----------

fn show_system_share(h: HWND, paths: &[PathBuf]) -> std::result::Result<(), String> {
    use windows::{
        Win32::{
            Foundation::{E_NOINTERFACE, HWND as WinHwnd, POINT},
            System::{Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IServiceProvider, IServiceProvider_Impl}, Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl}},
            UI::{
                Shell::{CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu, IShellExtInit},
                WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, GetCursorPos, GetMenuItemCount, GetMenuItemID, SW_SHOWNORMAL, SetForegroundWindow},
            },
        },
        core::{GUID, IUnknown, IUnknownImpl, Interface, PCSTR, Result as WinResult, implement},
    };

    #[implement(IOleWindow, IServiceProvider)]
    struct ShareSite(WinHwnd);
    impl IOleWindow_Impl for ShareSite_Impl {
        fn GetWindow(&self) -> WinResult<WinHwnd> { Ok(self.0) }
        fn ContextSensitiveHelp(&self, _: windows_core::BOOL) -> WinResult<()> { Ok(()) }
    }
    impl IServiceProvider_Impl for ShareSite_Impl {
        fn QueryService(&self, _: *const GUID, riid: *const GUID, ppv: *mut *mut std::ffi::c_void) -> WinResult<()> {
            unsafe {
                if !riid.is_null() && *riid == IOleWindow::IID {
                    let w: IOleWindow = self.to_interface();
                    *ppv = w.into_raw();
                    return Ok(());
                }
                Err(E_NOINTERFACE.into())
            }
        }
    }

    const CLSID_MODERN_SHARING: GUID = GUID::from_u128(0xe2bf9676_5f8f_435c_97eb_11607a5bedf7);
    unsafe {
        let data = sh::data_object_for(h, paths).map_err(|e| e.message())?;
        let cm: IContextMenu = CoCreateInstance(&CLSID_MODERN_SHARING, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        if let Ok(ows) = cm.cast::<IObjectWithSite>() {
            let site: IUnknown = ShareSite(WinHwnd(h)).into();
            let _ = ows.SetSite(&site);
        }
        let init: IShellExtInit = cm.cast().map_err(|e| e.message())?;
        init.Initialize(None, &data, None).map_err(|e| e.message())?;
        let menu = CreatePopupMenu().map_err(|e| e.message())?;
        let q = cm.QueryContextMenu(menu, 0, 1, 16, CMF_NORMAL);
        if q.is_err() || GetMenuItemCount(Some(menu)) <= 0 {
            let _ = DestroyMenu(menu);
            return Err(t!("Системный обмен недоступен для выбранных элементов", "Windows Share is not available for this selection", ja: "この選択では Windows 共有を利用できません", pt: "O Compartilhamento do Windows não está disponível para esta seleção", zh: "当前所选项目不支持系统分享", es: "Compartir de Windows no está disponible para esta selección", de: "Windows-Freigabe ist für diese Auswahl nicht verfügbar", fr: "Le partage Windows n’est pas disponible pour cette sélection", tr: "Windows Paylaşımı bu seçim için kullanılamıyor", tw: "目前所選項目不支援系統分享", ko: "이 선택 항목에서는 Windows 공유를 사용할 수 없습니다").into());
        }
        let cmd_offset = (0..GetMenuItemCount(Some(menu)))
            .map(|i| GetMenuItemID(menu, i))
            .find(|id| (1..=16).contains(id))
            .map_or(0, |id| (id - 1) as usize);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(WinHwnd(h));
        let ci = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: CMIC_MASK_PTINVOKE,
            hwnd: WinHwnd(h),
            lpVerb: PCSTR(cmd_offset as *const u8),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: pt,
            ..Default::default()
        };
        let res = cm.InvokeCommand(&ci as *const _ as *const CMINVOKECOMMANDINFO);
        let _ = DestroyMenu(menu);
        res.map_err(|e| e.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_share_config_and_custom_targets() {
        let txt = "\
# comment
target = Upload Script | C:\\Tools\\upload.exe | --file {paths}
target = Image Compress | C:\\bin\\opt.exe | {path} | png, .jpg
";
        let cfg = parse_config(txt);
        assert_eq!(cfg.targets.len(), 2);
        assert_eq!(cfg.targets[0].label, "Upload Script");
        assert_eq!(cfg.targets[1].exts, vec!["png", "jpg"]);
        assert!(ext_matches(&cfg.targets[1].exts, &[PathBuf::from("a.JPG")]));
        assert!(!ext_matches(&cfg.targets[1].exts, &[PathBuf::from("a.pdf")]));
    }

    #[test]
    fn extracts_exe_from_registry_command_strings() {
        assert_eq!(extract_exe_from_command(r#""D:\Telegram Desktop\Telegram.exe" -- "%1""#), Some(PathBuf::from(r"D:\Telegram Desktop\Telegram.exe")));
        assert_eq!(extract_exe_from_command(r"C:\bin\app.exe %1"), Some(PathBuf::from(r"C:\bin\app.exe")));
    }

    #[test]
    fn expands_file_placeholders_with_safe_quoting() {
        let paths = vec![PathBuf::from(r"C:\My Docs\hello world.pdf"), PathBuf::from(r"C:\My Docs\b.txt")];
        assert_eq!(expand_placeholders("--send {paths}", &paths), "--send \"C:\\My Docs\\hello world.pdf\" \"C:\\My Docs\\b.txt\"");
        assert_eq!(expand_placeholders("{name}|{stem}|{ext}", &paths), "hello world.pdf|hello world|pdf");
    }
}
