//! One place for every configurable keyboard shortcut of the WinRust programs.
//!
//! The choices live in %APPDATA%\WinRust\shortcuts.txt (`id = Ctrl+Alt+T`, only the lines that differ from the defaults;
//! `none` disables a shortcut). Programs read them through `get` (re-reads the file at most once a second) or, inside a
//! low-level keyboard hook where no file access is allowed, through `cached`. A change broadcasts `msg()`: every program
//! calls `reload()` and re-registers what it registered.
use crate::t;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT},
    WindowsAndMessaging::{ChangeWindowMessageFilterEx, HWND_BROADCAST, MSGFLT_ALLOW, PostMessageW, RegisterWindowMessageW},
};

/// RegisterHotKey modifier bits.
pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Shortcut {
    pub mods: u32,
    pub vk: u32,
}

/// A disabled shortcut.
pub const NONE: Shortcut = Shortcut { mods: 0, vk: 0 };

const fn sc(mods: u32, vk: u32) -> Shortcut {
    Shortcut { mods, vk }
}

/// (name, virtual key) of the keys that are not a letter, a digit or F1..F24.
const KEYS: [(&str, u32); 36] = [
    ("Space", 0x20), ("Enter", 0x0D), ("Tab", 0x09), ("Esc", 0x1B), ("Backspace", 0x08), ("Delete", 0x2E), ("Insert", 0x2D),
    ("Home", 0x24), ("End", 0x23), ("PgUp", 0x21), ("PgDn", 0x22), ("Up", 0x26), ("Down", 0x28), ("Left", 0x25), ("Right", 0x27),
    ("Apps", 0x5D), ("PrtSc", 0x2C), ("Num*", 0x6A), ("Num+", 0x6B), ("Num-", 0x6D), ("Num.", 0x6E), ("Num/", 0x6F),
    ("`", 0xC0), ("-", 0xBD), ("=", 0xBB), ("[", 0xDB), ("]", 0xDD), ("\\", 0xDC), (";", 0xBA), ("'", 0xDE), (",", 0xBC), (".", 0xBE),
    ("/", 0xBF), ("Menu", 0x5D), ("Escape", 0x1B), ("Del", 0x2E),
];

fn key_vk(k: &str) -> Option<u32> {
    let l = k.to_ascii_lowercase();
    let b = l.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = l.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x6F + n);
    }
    if let Some(n) = l.strip_prefix("num").and_then(|n| n.parse::<u32>().ok()).filter(|n| *n <= 9) {
        return Some(0x60 + n);
    }
    match l.as_str() {
        "bksp" => return Some(0x08),
        "ins" => return Some(0x2D),
        "pageup" => return Some(0x21),
        "pagedown" => return Some(0x22),
        "printscreen" => return Some(0x2C),
        _ => {}
    }
    KEYS.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|&(_, v)| v)
}

fn vk_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        _ => KEYS.iter().find(|&&(_, v)| v == vk).map_or_else(|| format!("0x{vk:X}"), |&(n, _)| n.to_string()),
    }
}

pub fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

impl Shortcut {
    pub const fn new(mods: u32, vk: u32) -> Self {
        Shortcut { mods: mods & 0xF, vk }
    }
    pub const fn is_none(self) -> bool {
        self.vk == 0
    }
    pub const fn pack(self) -> u32 {
        ((self.mods & 0xF) << 16) | (self.vk & 0xFFFF)
    }
    pub const fn unpack(v: u32) -> Self {
        Shortcut { mods: (v >> 16) & 0xF, vk: v & 0xFFFF }
    }
    pub fn matches(self, mods: u32, vk: u32) -> bool {
        !self.is_none() && self.mods == (mods & 0xF) && self.vk == vk
    }
    /// Whether a global hotkey may be this: a bare letter would be taken from every program.
    pub fn valid_global(self) -> bool {
        self.is_none() || self.mods != 0 || matches!(self.vk, 0x2C | 0x70..=0x87)
    }
    /// "Win+Shift+S" -> Some; "none" -> Some(NONE). A bare key is refused when `global`.
    pub fn parse(s: &str, global: bool) -> Option<Shortcut> {
        let s = s.trim();
        if matches!(s.to_ascii_lowercase().as_str(), "none" | "off" | "-") {
            return Some(NONE);
        }
        let (mut mods, mut vk) = (0, None);
        let mut rest = s;
        loop {
            // split at the next '+' that is not the key itself ("Num+", "Ctrl++")
            let cut = rest.char_indices().find(|&(i, c)| c == '+' && i > 0 && !rest[..i].eq_ignore_ascii_case("num"));
            let (part, tail) = match cut {
                Some((i, _)) if i + 1 < rest.len() => (rest[..i].trim(), Some(&rest[i + 1..])),
                _ => (rest.trim(), None),
            };
            match part.to_ascii_lowercase().as_str() {
                "win" => mods |= MOD_WIN,
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "alt" => mods |= MOD_ALT,
                "shift" => mods |= MOD_SHIFT,
                _ if vk.is_none() => vk = Some(key_vk(part)?),
                _ => return None,
            }
            match tail {
                Some(t) => rest = t,
                None => break,
            }
        }
        let r = Shortcut::new(mods, vk?);
        (!global || r.valid_global()).then_some(r)
    }
    /// Key names in order: `["Win", "Shift", "S"]`.
    pub fn parts(self) -> Vec<String> {
        if self.is_none() {
            return vec![];
        }
        let mut v = vec![];
        for (m, n) in [(MOD_WIN, "Win"), (MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift")] {
            if self.mods & m != 0 {
                v.push(n.to_string());
            }
        }
        v.push(vk_name(self.vk));
        v
    }
    /// The file form: "Win+Shift+S", or "none".
    pub fn format(self) -> String {
        if self.is_none() { "none".into() } else { self.parts().join("+") }
    }
    pub fn display(self) -> String {
        if self.is_none() { t!("Отключено", "Disabled", zh: "已禁用").to_string() } else { self.format() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Search,
    Topbar,
    Explorer,
    TaskMgr,
    PhotoView,
    WizTree,
}

pub const TOOLS: [Tool; 6] = [Tool::Search, Tool::Topbar, Tool::Explorer, Tool::TaskMgr, Tool::PhotoView, Tool::WizTree];

fn pf(rel: &str) -> bool {
    std::env::var_os("ProgramFiles").is_some_and(|p| PathBuf::from(p).join(rel).is_file())
}

fn user_bin(exe: &str) -> bool {
    std::env::var_os("LOCALAPPDATA").is_some_and(|p| PathBuf::from(p).join(r"plugin-launcher\bin").join(exe).is_file())
}

impl Tool {
    pub fn id(self) -> &'static str {
        match self {
            Tool::Search => "rust-search",
            Tool::Topbar => "topbar",
            Tool::Explorer => "rust-explorer",
            Tool::TaskMgr => "rtaskmgr-win32",
            Tool::PhotoView => "photoview",
            Tool::WizTree => "wiztree",
        }
    }
    pub fn from_id(s: &str) -> Option<Tool> {
        TOOLS.into_iter().find(|t| t.id().eq_ignore_ascii_case(s.trim()))
    }
    pub fn name(self) -> &'static str {
        match self {
            Tool::Search => t!("Поиск (rust-search)", "Search (rust-search)", zh: "文件搜索 (rust-search)"),
            Tool::Topbar => t!("Панель и рабочий стол (topbar)", "Bar and desktop (topbar)", zh: "任务栏与桌面 (topbar)"),
            Tool::Explorer => t!("Файловый менеджер (rust-explorer)", "File manager (rust-explorer)", zh: "文件管理器 (rust-explorer)"),
            Tool::TaskMgr => t!("Диспетчер задач (rtaskmgr)", "Task manager (rtaskmgr)", zh: "任务管理器 (rtaskmgr)"),
            Tool::PhotoView => t!("Просмотр фото (photoview)", "Photo viewer (photoview)", zh: "图片查看器 (photoview)"),
            Tool::WizTree => t!("Анализ диска (wiztree)", "Disk analysis (wiztree)", zh: "磁盘分析 (wiztree)"),
        }
    }
    pub fn glyph(self) -> &'static str {
        match self {
            Tool::Search => "\u{E721}",
            Tool::Topbar => "\u{E700}",
            Tool::Explorer => "\u{E8B7}",
            Tool::TaskMgr => "\u{E9D9}",
            Tool::PhotoView => "\u{E91B}",
            Tool::WizTree => "\u{EDA2}",
        }
    }
    /// COLORREF, the same as the installer's tiles.
    pub fn color(self) -> u32 {
        let c = |r: u32, g: u32, b: u32| r | g << 8 | b << 16;
        match self {
            Tool::Search => c(10, 132, 255),
            Tool::Topbar => c(94, 92, 230),
            Tool::Explorer => c(255, 159, 10),
            Tool::TaskMgr => c(48, 209, 88),
            Tool::PhotoView => c(255, 55, 95),
            Tool::WizTree => c(191, 90, 242),
        }
    }
    pub fn is_installed(self) -> bool {
        match self {
            Tool::Search => pf(r"rs-search\rs.exe") || pf(r"rs-search\rs-launcher.exe"),
            Tool::Topbar => pf(r"topbar\topbar.exe") || user_bin("topbar.exe") || !crate::proc::pids("topbar.exe").is_empty(),
            Tool::Explorer => pf(r"rust-explorer\rust-explorer.exe") || pf(r"winrust-files\rs-files.exe") || user_bin("rust-explorer.exe"),
            Tool::TaskMgr => pf(r"rtaskmgr\rtaskmgr-win32.exe"),
            Tool::PhotoView => pf(r"photoview\photoview.exe"),
            Tool::WizTree => pf(r"winrust-disk\wiztree.exe") || pf(r"wiztree\wiztree.exe"),
        }
    }
}

macro_rules! actions {
    ($( $v:ident, $id:literal, $tool:ident, $global:literal, ($m:expr, $k:expr), ($ru:literal, $en:literal, $zh:literal); )*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(usize)]
        pub enum Action { $($v),* }
        pub const ALL: [Action; [$(Action::$v),*].len()] = [$(Action::$v),*];
        impl Action {
            pub fn id(self) -> &'static str { match self { $(Action::$v => $id),* } }
            pub fn tool(self) -> Tool { match self { $(Action::$v => Tool::$tool),* } }
            /// A system-wide hotkey (else it works in the program's window only).
            pub fn global(self) -> bool { match self { $(Action::$v => $global),* } }
            pub fn default(self) -> Shortcut { match self { $(Action::$v => sc($m, $k)),* } }
            pub fn label(self) -> &'static str { match self { $(Action::$v => t!($ru, $en, zh: $zh)),* } }
        }
    };
}

use {MOD_ALT as A, MOD_CONTROL as C, MOD_SHIFT as S, MOD_WIN as W};

actions! {
    SearchOpen, "search.open", Search, true, (A, 0x20), ("Открыть поиск", "Open search", "打开文件搜索");
    SearchWinS, "search.win_s", Search, true, (W, 0x53), ("Поиск (второй вариант)", "Open search (alternative)", "打开搜索（备用）");
    SearchRun, "search.run", Search, true, (W, 0x52), ("Окно «Выполнить»", "Open Run", "打开运行框");
    ShellOpenFiles, "shell.open_files", Topbar, true, (W, 0x45), ("Открыть файловый менеджер", "Open the file manager", "打开文件管理器");
    ShellShowDesktop, "shell.show_desktop", Topbar, true, (W, 0x44), ("Показать рабочий стол", "Show the desktop", "显示桌面");
    ShellOpenSettings, "shell.open_settings", Topbar, true, (W, 0x49), ("Открыть параметры", "Open settings", "打开设置");
    BarSnip, "topbar.snip", Topbar, true, (W | S, 0x53), ("Снимок области экрана", "Screen region snip", "区域截图");
    BarClip, "topbar.clipboard", Topbar, true, (W, 0x56), ("История буфера обмена", "Clipboard history", "剪贴板历史");
    BarPowerMenu, "topbar.power_menu", Topbar, true, (W, 0x58), ("Меню опытного пользователя", "Power-user menu", "高级用户菜单");
    BarTile, "topbar.tile", Topbar, true, (C | A, 0x54), ("Разложить окна плиткой", "Tile the open windows", "平铺打开的窗口");
    Desktop1, "shell.desktop_1", Topbar, true, (W | C, 0x31), ("Рабочий стол 1", "Switch to desktop 1", "切换到桌面 1");
    Desktop2, "shell.desktop_2", Topbar, true, (W | C, 0x32), ("Рабочий стол 2", "Switch to desktop 2", "切换到桌面 2");
    Desktop3, "shell.desktop_3", Topbar, true, (W | C, 0x33), ("Рабочий стол 3", "Switch to desktop 3", "切换到桌面 3");
    DesktopPrev, "shell.desktop_prev", Topbar, true, (W, 0xC0), ("Предыдущий рабочий стол", "Previous desktop", "上一个桌面");
    ExplorerNewTab, "explorer.new_tab", Explorer, false, (C, 0x54), ("Новая вкладка", "New tab", "新建标签页");
    ExplorerCloseTab, "explorer.close_tab", Explorer, false, (C, 0x57), ("Закрыть вкладку", "Close tab", "关闭标签页");
    ExplorerNextTab, "explorer.next_tab", Explorer, false, (C, 0x09), ("Следующая вкладка", "Next tab", "下一个标签页");
    ExplorerNewFolder, "explorer.new_folder", Explorer, false, (C, 0x4E), ("Новая папка", "New folder", "新建文件夹");
    ExplorerSearch, "explorer.search", Explorer, false, (C, 0x46), ("Поиск в папке", "Search", "搜索");
    ExplorerAddress, "explorer.address", Explorer, false, (C, 0x4C), ("Адресная строка", "Address bar", "地址栏");
    ExplorerToggleHidden, "explorer.toggle_hidden", Explorer, false, (C, 0x48), ("Скрытые файлы", "Hidden files", "显示/隐藏隐藏文件");
    ExplorerToggleView, "explorer.toggle_view", Explorer, false, (C, 0x4D), ("Список / эскизы", "List / thumbnails", "列表/缩略图视图");
    ExplorerRename, "explorer.rename", Explorer, false, (0, 0x71), ("Переименовать", "Rename", "重命名");
    ExplorerRefresh, "explorer.refresh", Explorer, false, (0, 0x74), ("Обновить", "Refresh", "刷新");
    ExplorerQuickLook, "explorer.quick_look", Explorer, false, (0, 0x20), ("Быстрый просмотр", "Quick look", "快速预览");
    ExplorerParent, "explorer.parent", Explorer, false, (0, 0x08), ("На уровень вверх", "Up one folder", "返回上级文件夹");
    ExplorerBack, "explorer.back", Explorer, false, (A, 0x25), ("Назад", "Back", "后退");
    ExplorerForward, "explorer.forward", Explorer, false, (A, 0x27), ("Вперёд", "Forward", "前进");
    ExplorerProperties, "explorer.properties", Explorer, false, (A, 0x0D), ("Свойства", "Properties", "属性");
    TaskmgrToggle, "taskmgr.toggle", TaskMgr, true, (C | A, 0x54), ("Показать диспетчер задач", "Show the task manager", "唤起任务管理器");
    TaskmgrSearch, "taskmgr.search", TaskMgr, false, (C, 0x46), ("Поиск процесса", "Search", "搜索进程");
    TaskmgrEndTask, "taskmgr.end_task", TaskMgr, false, (0, 0x2E), ("Снять задачу", "End task", "结束任务");
    TaskmgrRefresh, "taskmgr.refresh", TaskMgr, false, (0, 0x74), ("Обновить", "Refresh", "刷新");
    PhotoNext, "photoview.next", PhotoView, false, (0, 0x27), ("Следующее фото", "Next picture", "下一张");
    PhotoPrev, "photoview.prev", PhotoView, false, (0, 0x25), ("Предыдущее фото", "Previous picture", "上一张");
    PhotoActualSize, "photoview.actual_size", PhotoView, false, (0, 0x31), ("Реальный размер", "Actual size", "实际大小");
    PhotoFit, "photoview.fit", PhotoView, false, (0, 0x46), ("По размеру окна", "Fit to window", "适应窗口");
    PhotoDelete, "photoview.delete", PhotoView, false, (0, 0x2E), ("Удалить фото", "Delete the picture", "删除图片");
    DiskUp, "wiztree.up", WizTree, false, (0, 0x08), ("На уровень вверх", "Up one level", "返回上级");
    DiskRefresh, "wiztree.refresh", WizTree, false, (0, 0x74), ("Сканировать заново", "Rescan", "重新扫描");
    DiskNextDrive, "wiztree.next_drive", WizTree, false, (0, 0x09), ("Следующий диск", "Next drive", "下一个驱动器");
}

pub type Table = [Shortcut; ALL.len()];

pub fn defaults() -> Table {
    ALL.map(Action::default)
}

/// The defaults with the lines of `text` laid over them. Junk lines and impossible combinations are skipped.
pub fn parse_table(text: &str) -> Table {
    let mut t = defaults();
    for l in text.lines() {
        let l = l.trim().trim_start_matches('\u{FEFF}');
        if l.starts_with('#') {
            continue;
        }
        let Some((id, v)) = l.split_once('=') else { continue };
        if let Some(a) = ALL.into_iter().find(|a| a.id() == id.trim()) {
            if let Some(s) = Shortcut::parse(v, a.global()) {
                t[a as usize] = s;
            }
        }
    }
    t
}

/// Only what differs from the defaults.
pub fn format_table(t: &Table) -> String {
    ALL.into_iter().filter(|a| t[*a as usize] != a.default()).map(|a| format!("{} = {}\n", a.id(), t[a as usize].format())).collect()
}

/// The shortcut that `sc` for `act` would collide with: another one on the same key that can fire at the same time
/// (a global one, or one of the same program).
pub fn conflict_for(act: Action, s: Shortcut, t: &Table, only_installed: bool) -> Option<Action> {
    if s.is_none() {
        return None;
    }
    ALL.into_iter().find(|&o| o != act && t[o as usize] == s && (act.global() || o.global() || act.tool() == o.tool()) && (!only_installed || o.tool().is_installed()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn file() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WINRUST_SHORTCUTS") {
        return Some(p.into());
    }
    std::env::var_os("APPDATA").or_else(|| std::env::var_os("ProgramData")).map(|p| PathBuf::from(p).join("WinRust").join("shortcuts.txt"))
}

static TABLE: [AtomicU32; ALL.len()] = [const { AtomicU32::new(u32::MAX) }; ALL.len()];
static READ_AT: AtomicU64 = AtomicU64::new(0);

fn store(t: &Table) {
    for (a, s) in TABLE.iter().zip(t) {
        a.store(s.pack(), Relaxed);
    }
    READ_AT.store(now_ms(), Relaxed);
}

/// Reads the file again now.
pub fn reload() {
    store(&parse_table(&file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default()));
}

/// No file access: for hook callbacks. The defaults until the first `reload`/`get`.
pub fn cached(a: Action) -> Shortcut {
    match TABLE[a as usize].load(Relaxed) {
        u32::MAX => a.default(),
        v => Shortcut::unpack(v),
    }
}

/// The current shortcut; the file is read again at most once a second, so a program that missed the broadcast follows too.
pub fn get(a: Action) -> Shortcut {
    if TABLE[0].load(Relaxed) == u32::MAX || now_ms().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        reload();
    }
    cached(a)
}

pub fn snapshot() -> Table {
    get(ALL[0]);
    ALL.map(cached)
}

/// The "shortcuts changed" broadcast message.
pub fn msg() -> u32 {
    static M: AtomicU32 = AtomicU32::new(0);
    match M.load(Relaxed) {
        0 => {
            let n: Vec<u16> = "WinRustShortcutsChanged\0".encode_utf16().collect();
            let m = unsafe { RegisterWindowMessageW(n.as_ptr()) };
            M.store(m, Relaxed);
            m
        }
        m => m,
    }
}

/// Lets an elevated window receive the broadcast of an unelevated settings program (UIPI would drop it).
pub fn allow_broadcast(hwnd: *mut core::ffi::c_void) {
    if !hwnd.is_null() {
        unsafe { ChangeWindowMessageFilterEx(hwnd, msg(), MSGFLT_ALLOW, std::ptr::null_mut()) };
    }
}

fn save(t: &Table) -> Result<(), String> {
    let f = file().ok_or("no APPDATA")?;
    let text = format_table(t);
    if text.is_empty() {
        let _ = std::fs::remove_file(&f);
    } else {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        std::fs::write(&f, text).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    store(t);
    unsafe { PostMessageW(HWND_BROADCAST, msg(), 0, 0) };
    Ok(())
}

pub fn set(a: Action, s: Shortcut) -> Result<(), String> {
    let mut t = snapshot();
    t[a as usize] = s;
    save(&t)
}

pub fn reset_tool(tool: Tool) -> Result<(), String> {
    let mut t = snapshot();
    ALL.into_iter().filter(|a| a.tool() == tool).for_each(|a| t[a as usize] = a.default());
    save(&t)
}

pub fn reset_all() -> Result<(), String> {
    save(&defaults())
}

/// Win / Ctrl / Alt / Shift held now, as seen by the thread's message queue (for a window's key messages).
pub fn current_mods() -> u32 {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    (if down(VK_MENU) { MOD_ALT } else { 0 })
        | (if down(VK_CONTROL) { MOD_CONTROL } else { 0 })
        | (if down(VK_SHIFT) { MOD_SHIFT } else { 0 })
        | (if down(VK_LWIN) || down(VK_RWIN) { MOD_WIN } else { 0 })
}

/// rust-shortcuts.exe: where the installer puts it, else next to this program (a development build).
pub fn tool_exe() -> Option<PathBuf> {
    let installed = std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"rust-shortcuts\rust-shortcuts.exe"));
    let beside = std::env::current_exe().ok().map(|e| e.with_file_name("rust-shortcuts.exe"));
    [installed, beside].into_iter().flatten().find(|p| p.is_file())
}

/// Opens the shortcut settings, on the page of `tool` (a tool id) when given. With the user's normal rights.
pub fn open_tool(tool: Option<&str>) -> bool {
    use std::os::windows::process::CommandExt;
    let Some(exe) = tool_exe() else { return false };
    match tool {
        None => crate::launch::program(&exe.to_string_lossy()),
        Some(t) => std::process::Command::new(exe).arg(t).creation_flags(0x0800_0000).spawn().is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        assert_eq!(Shortcut::parse("Win+Shift+S", true), Some(sc(W | S, 0x53)));
        assert_eq!(Shortcut::parse("ctrl+alt+t", true), Some(sc(C | A, 0x54)));
        assert_eq!(Shortcut::parse("Win+`", true), Some(sc(W, 0xC0)));
        assert_eq!(Shortcut::parse("Ctrl+Num+", false), Some(sc(C, 0x6B)));
        assert_eq!(Shortcut::parse("F5", false), Some(sc(0, 0x74)));
        assert_eq!(Shortcut::parse("none", true), Some(NONE));
        assert_eq!(Shortcut::parse("Q", true), None, "a bare letter cannot be global");
        assert_eq!(Shortcut::parse("Q", false), Some(sc(0, 0x51)));
        assert_eq!(Shortcut::parse("Ctrl+Shift", false), None);
        assert_eq!(Shortcut::parse("A+B", false), None);
        for a in ALL {
            let d = a.default();
            assert_eq!(Shortcut::parse(&d.format(), a.global()), Some(d), "{}", a.id());
            assert_eq!(Shortcut::unpack(d.pack()), d);
        }
        assert_eq!(sc(W | S, 0x53).format(), "Win+Shift+S");
    }

    #[test]
    fn table_keeps_only_changes() {
        assert_eq!(format_table(&defaults()), "");
        let mut t = defaults();
        t[Action::BarTile as usize] = sc(C | S, 0x54);
        t[Action::DiskUp as usize] = NONE;
        let text = format_table(&t);
        assert_eq!(text, "topbar.tile = Ctrl+Shift+T\nwiztree.up = none\n");
        assert_eq!(parse_table(&text), t);
        assert_eq!(parse_table("# c\nbogus = x\ntopbar.tile = Q\nwiztree.up = F9\n")[Action::DiskUp as usize], sc(0, 0x78));
        assert_eq!(parse_table("topbar.tile = Q")[Action::BarTile as usize], Action::BarTile.default(), "bare letter refused for a global one");
    }

    #[test]
    fn ids_are_unique_and_conflicts_are_scoped() {
        let mut ids: Vec<_> = ALL.iter().map(|a| a.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ALL.len());
        let t = defaults();
        // F5 is refresh in three programs, which never run in one window
        assert_eq!(conflict_for(Action::DiskRefresh, sc(0, 0x74), &t, false), None);
        // Ctrl+Alt+T is both the tiling and the task manager hotkey: both global
        assert_eq!(conflict_for(Action::TaskmgrToggle, sc(C | A, 0x54), &t, false), Some(Action::BarTile));
        assert_eq!(conflict_for(Action::ExplorerRename, sc(0, 0x74), &t, false), Some(Action::ExplorerRefresh));
    }
}
