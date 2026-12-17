#![windows_subsystem = "windows"]
#![allow(unsafe_op_in_unsafe_fn)]
//! WinRust Shortcuts: one window to view and change the shortcuts of every installed WinRust tool.
//! Follows the shared WinRust style and language live; changes are written to %APPDATA%\WinRust\shortcuts.txt and
//! broadcast (`WinRustShortcutsChanged`) so every running tool picks them up without a restart.
#[macro_use]
extern crate winrust_common;

use std::{
    cell::RefCell,
    mem::zeroed,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*, GdiPlus::*},
    System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
    UI::{HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use winrust_common::shortcuts::{self as sc, Action, Shortcut, Table, Tool, TOOLS};

const CLASS: &str = "WinRustShortcuts";
const SIDE_W: i32 = 250;
const HEAD_H: i32 = 64;
const ROW_H: i32 = 54;
const GROUP_H: i32 = 34;
const FOOT_H: i32 = 42;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_RECORDED: u32 = WM_APP + 1;
const WM_REC_MODS: u32 = WM_APP + 2;
const WM_REC_ERR: u32 = WM_APP + 3;
const WM_REC_CANCEL: u32 = WM_APP + 4;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static HOOK: AtomicIsize = AtomicIsize::new(0);
static REC_MODS: AtomicU32 = AtomicU32::new(0);
static REC_GLOBAL: AtomicBool = AtomicBool::new(false);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| ((a >> s & 255) as f32 * (1.0 - t) + ((b >> s & 255) as f32) * t) as u32;
    ch(0) | ch(8) << 8 | ch(16) << 16
}

struct Theme {
    bg: u32,
    side: u32,
    card: u32,
    sep: u32,
    hover: u32,
    sel: u32,
    accent: u32,
    fg: u32,
    dim: u32,
    warn: u32,
    bad: u32,
    square: bool,
}

fn theme() -> Theme {
    let p = winrust_common::style::pal();
    let up = |t: f32| mix(p.bg, p.text, t);
    let card = winrust_common::style::card();
    Theme {
        bg: p.bg,
        side: up(0.03),
        card,
        sep: up(0.10),
        hover: mix(card, p.text, 0.05),
        sel: up(0.10),
        accent: p.accent,
        fg: p.text,
        dim: p.dim,
        warn: winrust_common::style::WARN,
        bad: winrust_common::style::BAD,
        square: winrust_common::style::style().square(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Search,
    Nav(usize),
    ShowAll,
    ResetScope,
    Row(Action),
    RowReset(Action),
    RecDisable,
    RecCancel,
}

enum Item {
    Header(Tool),
    Action(Action),
}

struct App {
    dpi: i32,
    fonts: [isize; 6], // 0 body, 1 title, 2 icons, 3 small, 4 bold small, 5 mono/keycap
    mono: bool,
    table: Table,
    installed: [bool; TOOLS.len()],
    nav: Option<Tool>, // None = All installed (or all when show_all)
    show_all: bool,
    query: String,
    scroll: i32,
    hover: Option<Hit>,
    recording: Option<Action>,
    rec_mods: u32,
    armed_reset: bool,
    status: Option<(String, bool)>, // (message, is_error)
}

impl Default for App {
    fn default() -> Self {
        Self {
            dpi: 96,
            fonts: [0; 6],
            mono: false,
            table: sc::defaults(),
            installed: [false; TOOLS.len()],
            nav: None,
            show_all: false,
            query: String::new(),
            scroll: 0,
            hover: None,
            recording: None,
            rec_mods: 0,
            armed_reset: false,
            status: None,
        }
    }
}

thread_local! { static APP: RefCell<App> = RefCell::new(App::default()); }

fn parse_cli_arg(arg: &str) -> (Option<Tool>, bool) {
    let a = arg.trim();
    if a.eq_ignore_ascii_case("--all") {
        (None, true)
    } else {
        (Tool::from_id(a), false)
    }
}

fn tool_idx(t: Tool) -> usize {
    TOOLS.iter().position(|&x| x == t).unwrap_or(0)
}

fn any_installed(inst: &[bool; TOOLS.len()]) -> bool {
    inst.iter().any(|&x| x)
}

fn sidebar_tools(inst: &[bool; TOOLS.len()], show_all: bool) -> Vec<Tool> {
    TOOLS.iter().copied().filter(|&t| show_all || inst[tool_idx(t)]).collect()
}

fn matches_query(act: Action, sc: Shortcut, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    act.label().to_ascii_lowercase().contains(&q)
        || act.tool().name().to_ascii_lowercase().contains(&q)
        || act.tool().id().to_ascii_lowercase().contains(&q)
        || sc.display().to_ascii_lowercase().contains(&q)
        || sc.format().to_ascii_lowercase().contains(&q)
}

fn visible_items(a: &App) -> Vec<Item> {
    let mut out = vec![];
    let tools: Vec<Tool> = match a.nav {
        Some(t) => vec![t],
        None => sidebar_tools(&a.installed, a.show_all),
    };
    for t in tools {
        let acts: Vec<Action> = sc::ALL.iter().copied().filter(|&act| act.tool() == t && matches_query(act, a.table[act as usize], &a.query)).collect();
        if acts.is_empty() {
            continue;
        }
        if a.nav.is_none() {
            out.push(Item::Header(t));
        }
        for act in acts {
            out.push(Item::Action(act));
        }
    }
    out
}

fn item_height(it: &Item) -> i32 {
    match it {
        Item::Header(_) => GROUP_H,
        Item::Action(_) => ROW_H,
    }
}

fn content_height(items: &[Item]) -> i32 {
    items.iter().map(item_height).sum()
}

fn max_scroll(items: &[Item], ch_logical: i32) -> i32 {
    let view = (ch_logical - HEAD_H - FOOT_H - 16).max(0);
    (content_height(items) - view).max(0)
}

fn customized_count(t: &Table, tool: Option<Tool>) -> usize {
    sc::ALL.iter().filter(|&&a| tool.is_none_or(|x| a.tool() == x) && t[a as usize] != a.default()).count()
}

// ---------- drawing helpers ----------

unsafe fn shape(dc: HDC, r: RECT, color: u32, d: i32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    if d <= 0 {
        let b = CreateSolidBrush(color);
        FillRect(dc, &r, b);
        DeleteObject(b);
        return;
    }
    let mut g = null_mut::<GpGraphics>();
    if GdipCreateFromHDC(dc, &mut g) != 0 {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    let mut path = null_mut::<GpPath>();
    GdipCreatePath(FillModeAlternate, &mut path);
    let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let dd = (d as f32).min(w).min(h).max(1.0);
    GdipAddPathArc(path, x, y, dd, dd, 180.0, 90.0);
    GdipAddPathArc(path, x + w - dd, y, dd, dd, 270.0, 90.0);
    GdipAddPathArc(path, x + w - dd, y + h - dd, dd, dd, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - dd, dd, dd, 90.0, 90.0);
    GdipClosePathFigure(path);
    let argb = 0xFF00_0000 | (color & 0xFF) << 16 | (color & 0xFF00) | (color >> 16 & 0xFF);
    let mut br = null_mut::<GpSolidFill>();
    GdipCreateSolidFill(argb, &mut br);
    GdipFillPath(g, br as *mut GpBrush, path);
    GdipDeleteBrush(br as *mut GpBrush);
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

unsafe fn text(dc: HDC, font: isize, s: &str, r: RECT, color: u32, flags: u32) {
    let old = SelectObject(dc, font as _);
    SetTextColor(dc, color);
    SetBkMode(dc, TRANSPARENT as i32);
    let mut rr = r;
    DrawTextW(dc, wide(s).as_ptr(), -1, &mut rr, flags | DT_NOPREFIX);
    SelectObject(dc, old);
}

unsafe fn text_w(dc: HDC, font: isize, s: &str) -> i32 {
    let old = SelectObject(dc, font as _);
    let mut r: RECT = zeroed();
    DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
    SelectObject(dc, old);
    r.right - r.left
}

unsafe fn frame(hwnd: HWND) {
    let t = theme();
    let set = |attr: u32, v: u32| {
        DwmSetWindowAttribute(hwnd, attr, &v as *const u32 as *const _, 4);
    };
    set(20, !winrust_common::style::style().light() as u32);
    set(35, t.side);
    set(36, t.fg);
    set(34, t.sep);
    set(33, if t.square { 1 } else { 2 });
}

fn refresh_fonts() {
    let mono = winrust_common::style::style().mono();
    APP.with_borrow_mut(|a| {
        if a.fonts[0] != 0 && a.mono == mono {
            return;
        }
        let mk = |h: f32, w: i32, face: &str| unsafe {
            CreateFontW(-((h * a.dpi as f32 / 96.0).round() as i32), 0, 0, 0, w, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr()) as isize
        };
        let (face, icons) = (winrust_common::style::ui_face(), winrust_common::style::icon_face());
        let new = [mk(14.0, 400, face), mk(22.0, 600, face), mk(15.0, 400, icons), mk(11.5, 400, face), mk(12.0, 600, face), mk(12.5, 600, face)];
        for f in a.fonts.into_iter().filter(|&f| f != 0) {
            unsafe { DeleteObject(f as _) };
        }
        (a.fonts, a.mono) = (new, mono);
    });
}

// ---------- layout rects (logical px) ----------

fn search_rect() -> [i32; 4] {
    [14, 16, SIDE_W - 14, 48]
}

fn show_all_rect(ch_log: i32) -> [i32; 4] {
    [14, ch_log - 42, SIDE_W - 14, ch_log - 12]
}

fn nav_rect(idx: usize) -> [i32; 4] {
    let y = 62 + idx as i32 * 40;
    [10, y, SIDE_W - 10, y + 34]
}

fn reset_scope_rect(cw_log: i32) -> [i32; 4] {
    [cw_log - 184, 16, cw_log - 24, 46]
}

fn rec_cancel_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let mid = (top + bot) / 2;
    [right_x - 72, mid - 14, right_x - 8, mid + 14]
}

fn rec_disable_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let c = rec_cancel_rect(right_x, top, bot);
    [c[0] - 72, c[1], c[0] - 8, c[3]]
}

fn row_reset_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let mid = (top + bot) / 2;
    [right_x - 34, mid - 14, right_x - 6, mid + 14]
}

fn hit_test(a: &App, cw_log: i32, ch_log: i32, lx: i32, ly: i32) -> Option<Hit> {
    let inside = |r: [i32; 4]| lx >= r[0] && lx <= r[2] && ly >= r[1] && ly <= r[3];
    if inside(search_rect()) {
        return Some(Hit::Search);
    }
    if inside(show_all_rect(ch_log)) {
        return Some(Hit::ShowAll);
    }
    let tools = sidebar_tools(&a.installed, a.show_all);
    for idx in 0..=tools.len() {
        if inside(nav_rect(idx)) {
            return Some(Hit::Nav(idx));
        }
    }
    if inside(reset_scope_rect(cw_log)) {
        return Some(Hit::ResetScope);
    }
    if ly < HEAD_H || ly > ch_log - FOOT_H || lx < SIDE_W + 24 || lx > cw_log - 24 {
        return None;
    }
    let items = visible_items(a);
    let mut y = HEAD_H + 8 - a.scroll;
    let right_x = cw_log - 24;
    for it in &items {
        let h = item_height(it);
        if ly >= y && ly < y + h {
            if let Item::Action(act) = *it {
                if a.recording == Some(act) {
                    if inside(rec_cancel_rect(right_x, y, y + h)) {
                        return Some(Hit::RecCancel);
                    }
                    if inside(rec_disable_rect(right_x, y, y + h)) {
                        return Some(Hit::RecDisable);
                    }
                } else if a.table[act as usize] != act.default() && inside(row_reset_rect(right_x, y, y + h)) {
                    return Some(Hit::RowReset(act));
                }
                return Some(Hit::Row(act));
            }
            return None;
        }
        y += h;
    }
    None
}

// ---------- recording hook ----------

fn stop_recording() {
    let old = HOOK.swap(0, Relaxed);
    if old != 0 {
        unsafe { UnhookWindowsHookEx(old as _) };
    }
    REC_MODS.store(0, Relaxed);
    APP.with_borrow_mut(|a| {
        a.recording = None;
        a.rec_mods = 0;
    });
}

fn hook_mods(m: u32, vk: u32, down: bool) -> u32 {
    let bit = match vk as u16 {
        VK_LWIN => 1,
        VK_RWIN => 2,
        VK_LCONTROL => 4,
        VK_RCONTROL => 8,
        VK_LMENU => 16,
        VK_RMENU => 32,
        VK_LSHIFT => 64,
        VK_RSHIFT => 128,
        _ => return m,
    };
    if down { m | bit } else { m & !bit }
}

fn mods_flags(m: u32) -> u32 {
    (if m & 3 != 0 { sc::MOD_WIN } else { 0 })
        | (if m & 12 != 0 { sc::MOD_CONTROL } else { 0 })
        | (if m & 48 != 0 { sc::MOD_ALT } else { 0 })
        | (if m & 192 != 0 { sc::MOD_SHIFT } else { 0 })
}

unsafe extern "system" fn record_hook(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n >= 0 {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        if k.flags & LLKHF_INJECTED == 0 {
            let down = w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize;
            let m = hook_mods(REC_MODS.load(Relaxed), k.vkCode, down);
            REC_MODS.store(m, Relaxed);
            let hw = MAIN.load(Relaxed) as HWND;
            let flags = mods_flags(m);
            if sc::is_modifier_vk(k.vkCode) {
                PostMessageW(hw, WM_REC_MODS, flags as usize, 0);
                // keep Win+key from popping Start while recording
                if matches!(k.vkCode as u16, VK_LWIN | VK_RWIN) {
                    return 1;
                }
            } else if down {
                if k.vkCode == VK_ESCAPE as u32 && flags == 0 {
                    PostMessageW(hw, WM_REC_CANCEL, 0, 0);
                    return 1;
                }
                let s = Shortcut::new(flags, k.vkCode);
                if REC_GLOBAL.load(Relaxed) && !s.valid_global() {
                    PostMessageW(hw, WM_REC_ERR, 0, 0);
                    return 1;
                }
                PostMessageW(hw, WM_RECORDED, s.pack() as usize, 0);
                return 1;
            } else {
                return 1;
            }
        }
    }
    CallNextHookEx(HOOK.load(Relaxed) as _, n, w, l)
}

unsafe fn start_recording(hwnd: HWND, act: Action) {
    stop_recording();
    REC_GLOBAL.store(act.global(), Relaxed);
    APP.with_borrow_mut(|a| {
        a.recording = Some(act);
        a.rec_mods = 0;
        a.armed_reset = false;
        a.status = None;
    });
    let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(record_hook), GetModuleHandleW(null()), 0);
    if h.is_null() {
        APP.with_borrow_mut(|a| {
            a.recording = None;
            a.status = Some((t!("Не удалось перехватить клавиши", "Could not capture keys", zh: "无法捕获按键").into(), true));
        });
    } else {
        HOOK.store(h as isize, Relaxed);
    }
    InvalidateRect(hwnd, null(), 0);
}

fn apply_shortcut(hwnd: HWND, act: Action, s: Shortcut) {
    let msg = match sc::set(act, s) {
        Result::Ok(()) => {
            let t = sc::snapshot();
            let conflict = sc::conflict_for(act, s, &t, true);
            APP.with_borrow_mut(|a| a.table = t);
            match conflict {
                Some(other) => Some((tf!("Сохранено. Конфликт с: {} · {}", "Saved. Conflicts with: {} · {}", zh: "已保存。与以下快捷键冲突：{} · {}", other.tool().name(), other.label()), false)),
                None => Some((tf!("Сохранено: {} -> {}", "Saved: {} -> {}", zh: "已保存：{} -> {}", act.label(), s.display()), false)),
            }
        }
        Err(e) => Some((e, true)),
    };
    APP.with_borrow_mut(|a| a.status = msg);
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

// ---------- paint ----------

unsafe fn paint(hwnd: HWND) {
    refresh_fonts();
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = zeroed();
    GetClientRect(hwnd, &mut rc);
    let (cw, ch) = (rc.right, rc.bottom);
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, cw, ch);
    let ob = SelectObject(mem, bmp);
    let t = theme();
    let bgb = CreateSolidBrush(t.bg);
    FillRect(mem, &rc, bgb);
    DeleteObject(bgb);

    APP.with_borrow(|a| {
        let p = |v: i32| (v as f64 * a.dpi as f64 / 96.0).round() as i32;
        let pr = |r: [i32; 4]| RECT { left: p(r[0]), top: p(r[1]), right: p(r[2]), bottom: p(r[3]) };
        let rd = |v: i32| if t.square { 0 } else { p(v) };
        let cw_log = (cw as f64 * 96.0 / a.dpi as f64).round() as i32;
        let ch_log = (ch as f64 * 96.0 / a.dpi as f64).round() as i32;
        let (f_body, f_title, f_ico, f_sm, f_bold, f_cap) = (a.fonts[0], a.fonts[1], a.fonts[2], a.fonts[3], a.fonts[4], a.fonts[5]);

        // sidebar
        shape(mem, RECT { left: 0, top: 0, right: p(SIDE_W), bottom: ch }, t.side, 0);
        shape(mem, RECT { left: p(SIDE_W) - 1, top: 0, right: p(SIDE_W), bottom: ch }, t.sep, 0);

        // search box
        let sr = pr(search_rect());
        shape(mem, sr, t.sep, rd(12));
        shape(mem, RECT { left: sr.left + 1, top: sr.top + 1, right: sr.right - 1, bottom: sr.bottom - 1 }, t.card, rd(10));
        text(mem, f_ico, "\u{E721}", RECT { left: sr.left + p(10), top: sr.top, right: sr.left + p(28), bottom: sr.bottom }, t.dim, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let q_empty = a.query.is_empty();
        let q_str = if q_empty { t!("Поиск клавиш…", "Search shortcuts…", zh: "搜索快捷键…") } else { a.query.as_str() };
        text(mem, f_sm, q_str, RECT { left: sr.left + p(32), top: sr.top, right: sr.right - p(10), bottom: sr.bottom }, if q_empty { t.dim } else { t.fg }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

        // nav items
        let tools = sidebar_tools(&a.installed, a.show_all);
        for idx in 0..=tools.len() {
            let r = pr(nav_rect(idx));
            let active = match idx {
                0 => a.nav.is_none(),
                i => a.nav == Some(tools[i - 1]),
            };
            let hot = a.hover == Some(Hit::Nav(idx));
            if active || hot {
                shape(mem, r, if active { t.sel } else { t.hover }, rd(12));
            }
            if active {
                shape(mem, RECT { left: r.left + p(2), top: r.top + p(7), right: r.left + p(5), bottom: r.bottom - p(7) }, t.accent, rd(4));
            }
            let (glyph, col, label, badge) = if idx == 0 {
                let n = customized_count(&a.table, None);
                ("\u{E765}", t.accent, t!("Все установленные", "All installed", zh: "全部已安装"), n)
            } else {
                let tl = tools[idx - 1];
                (tl.glyph(), tl.color(), tl.name(), customized_count(&a.table, Some(tl)))
            };
            let tile = RECT { left: r.left + p(10), top: r.top + p(6), right: r.left + p(32), bottom: r.top + p(28) };
            shape(mem, tile, col, rd(8));
            text(mem, f_ico, glyph, tile, 0x00FFFFFF, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let mut right_lim = r.right - p(8);
            if badge > 0 {
                let bs = badge.to_string();
                let bw = text_w(mem, f_sm, &bs) + p(12);
                let br = RECT { left: right_lim - bw, top: r.top + p(8), right: right_lim, bottom: r.bottom - p(8) };
                shape(mem, br, t.accent, rd(12));
                text(mem, f_bold, &bs, br, 0x00101010, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                right_lim = br.left - p(6);
            } else if idx > 0 && !a.installed[tool_idx(tools[idx - 1])] {
                let ns = t!("нет", "off", zh: "未装");
                let nw = text_w(mem, f_sm, ns);
                text(mem, f_sm, ns, RECT { left: right_lim - nw, top: r.top, right: right_lim, bottom: r.bottom }, t.dim, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                right_lim -= nw + p(6);
            }
            text(mem, f_body, label, RECT { left: tile.right + p(10), top: r.top, right: right_lim, bottom: r.bottom }, if active { t.fg } else { t.dim }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }

        // show uninstalled toggle at bottom of sidebar
        let sar = pr(show_all_rect(ch_log));
        if a.hover == Some(Hit::ShowAll) {
            shape(mem, sar, t.hover, rd(10));
        }
        let chk = RECT { left: sar.left + p(8), top: sar.top + p(7), right: sar.left + p(24), bottom: sar.top + p(23) };
        shape(mem, chk, if a.show_all { t.accent } else { t.sep }, rd(4));
        if !a.show_all {
            shape(mem, RECT { left: chk.left + 1, top: chk.top + 1, right: chk.right - 1, bottom: chk.bottom - 1 }, t.card, rd(3));
        } else {
            text(mem, f_ico, "\u{E73E}", chk, 0x00101010, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        text(mem, f_sm, t!("Показать неустановленные", "Show uninstalled", zh: "显示未安装工具"), RECT { left: chk.right + p(8), top: sar.top, right: sar.right - p(4), bottom: sar.bottom }, t.dim, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

        // main header
        let head_l = p(SIDE_W + 24);
        let items = visible_items(a);
        let act_count = items.iter().filter(|i| matches!(i, Item::Action(_))).count();
        let htitle = match a.nav {
            None => t!("Горячие клавиши", "Keyboard shortcuts", zh: "快捷键设置"),
            Some(tl) => tl.name(),
        };
        let rr_btn = pr(reset_scope_rect(cw_log));
        text(mem, f_title, htitle, RECT { left: head_l, top: p(10), right: rr_btn.left - p(12), bottom: p(40) }, t.fg, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let sub = tf!("{} действий · кликните строку, чтобы задать клавишу", "{} shortcuts · click a row to bind a key", zh: "{} 项快捷键 · 点击行即可录制按键", act_count);
        text(mem, f_sm, &sub, RECT { left: head_l, top: p(40), right: rr_btn.left - p(12), bottom: p(58) }, t.dim, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

        let rfill = if a.armed_reset { t.bad } else if a.hover == Some(Hit::ResetScope) { t.hover } else { t.card };
        shape(mem, rr_btn, if a.armed_reset { t.bad } else { t.sep }, rd(10));
        shape(mem, RECT { left: rr_btn.left + 1, top: rr_btn.top + 1, right: rr_btn.right - 1, bottom: rr_btn.bottom - 1 }, rfill, rd(9));
        let rlbl = if a.armed_reset { t!("Нажмите ещё раз", "Click again", zh: "再次点击确认") } else { t!("Сбросить всё", "Reset defaults", zh: "恢复默认") };
        text(mem, f_bold, rlbl, rr_btn, if a.armed_reset { 0x00FFFFFF } else { t.fg }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        // scrollable list
        let clip_r = RECT { left: p(SIDE_W + 12), top: p(HEAD_H), right: cw - p(12), bottom: ch - p(FOOT_H) };
        let saved = SaveDC(mem);
        IntersectClipRect(mem, clip_r.left, clip_r.top, clip_r.right, clip_r.bottom);
        let mut y_log = HEAD_H + 8 - a.scroll;
        let row_l = SIDE_W + 24;
        let row_r = cw_log - 24;
        if items.is_empty() {
            text(mem, f_body, t!("Ничего не найдено. Установите инструменты или очистите поиск.", "Nothing matches. Install tools or clear the search.", zh: "没有匹配项。请先安装工具或清空搜索词。"), RECT { left: p(row_l), top: p(HEAD_H + 30), right: p(row_r), bottom: p(HEAD_H + 90) }, t.dim, DT_LEFT | DT_WORDBREAK);
        }
        for it in &items {
            let h_log = item_height(it);
            let top = p(y_log);
            let bot = p(y_log + h_log);
            y_log += h_log;
            if bot < clip_r.top || top > clip_r.bottom {
                continue;
            }
            match *it {
                Item::Header(tl) => {
                    let dot = RECT { left: p(row_l), top: top + p(11), right: p(row_l + 12), bottom: top + p(23) };
                    shape(mem, dot, tl.color(), rd(6));
                    text(mem, f_bold, tl.name(), RECT { left: dot.right + p(8), top, right: p(row_r), bottom: bot }, t.dim, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                }
                Item::Action(act) => {
                    let rr = RECT { left: p(row_l), top: top + p(3), right: p(row_r), bottom: bot - p(3) };
                    let is_rec = a.recording == Some(act);
                    let hot = a.hover == Some(Hit::Row(act)) || a.hover == Some(Hit::RowReset(act));
                    let fill = if is_rec { mix(t.card, t.accent, 0.14) } else if hot { t.hover } else { t.card };
                    shape(mem, rr, if is_rec { t.accent } else { t.sep }, rd(12));
                    shape(mem, RECT { left: rr.left + 1, top: rr.top + 1, right: rr.right - 1, bottom: rr.bottom - 1 }, fill, rd(10));

                    let cur = a.table[act as usize];
                    let conflict = sc::conflict_for(act, cur, &a.table, true);
                    let scope = if act.global() { t!("Глобальная", "Global", zh: "全局") } else { t!("В окне", "In window", zh: "窗口内") };
                    let left_end;

                    if is_rec {
                        let cb = pr(rec_cancel_rect(row_r, y_log - h_log, y_log));
                        let db = pr(rec_disable_rect(row_r, y_log - h_log, y_log));
                        left_end = db.left - p(160);
                        shape(mem, db, if a.hover == Some(Hit::RecDisable) { t.bad } else { t.sep }, rd(8));
                        shape(mem, RECT { left: db.left + 1, top: db.top + 1, right: db.right - 1, bottom: db.bottom - 1 }, t.card, rd(7));
                        text(mem, f_sm, t!("Откл.", "Disable", zh: "禁用"), db, t.fg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        shape(mem, cb, if a.hover == Some(Hit::RecCancel) { t.accent } else { t.sep }, rd(8));
                        shape(mem, RECT { left: cb.left + 1, top: cb.top + 1, right: cb.right - 1, bottom: cb.bottom - 1 }, t.card, rd(7));
                        text(mem, f_sm, t!("Отмена", "Cancel", zh: "取消"), cb, t.dim, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        let preview = if a.rec_mods == 0 {
                            t!("Нажмите клавишу…", "Press shortcut…", zh: "按下快捷键…").to_string()
                        } else {
                            let mut parts = vec![];
                            for (m, n) in [(sc::MOD_WIN, "Win"), (sc::MOD_CONTROL, "Ctrl"), (sc::MOD_ALT, "Alt"), (sc::MOD_SHIFT, "Shift")] {
                                if a.rec_mods & m != 0 { parts.push(n); }
                            }
                            format!("{} + …", parts.join(" + "))
                        };
                        text(mem, f_bold, &preview, RECT { left: left_end, top: rr.top, right: db.left - p(10), bottom: rr.bottom }, t.accent, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                    } else {
                        let mut rx = rr.right - p(10);
                        if cur != act.default() {
                            let rb = pr(row_reset_rect(row_r, y_log - h_log, y_log));
                            if a.hover == Some(Hit::RowReset(act)) {
                                shape(mem, rb, t.sep, rd(8));
                            }
                            text(mem, f_ico, "\u{E777}", rb, t.dim, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            rx = rb.left - p(6);
                        }
                        if cur.is_none() {
                            let ds = t!("Отключено", "Disabled", zh: "已禁用");
                            let dw = text_w(mem, f_sm, ds) + p(16);
                            let pill = RECT { left: rx - dw, top: rr.top + p(11), right: rx, bottom: rr.bottom - p(11) };
                            shape(mem, pill, t.sep, rd(8));
                            shape(mem, RECT { left: pill.left + 1, top: pill.top + 1, right: pill.right - 1, bottom: pill.bottom - 1 }, t.side, rd(7));
                            text(mem, f_sm, ds, pill, t.dim, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            left_end = pill.left - p(12);
                        } else {
                            let parts = cur.parts();
                            let border = if conflict.is_some() { t.warn } else if cur != act.default() { t.accent } else { t.sep };
                            let mut x = rx;
                            for (pi, part) in parts.iter().rev().enumerate() {
                                let pw = text_w(mem, f_cap, part).max(p(18)) + p(14);
                                let cap = RECT { left: x - pw, top: rr.top + p(11), right: x, bottom: rr.bottom - p(11) };
                                shape(mem, cap, border, rd(8));
                                shape(mem, RECT { left: cap.left + 1, top: cap.top + 1, right: cap.right - 1, bottom: cap.bottom - 1 }, t.side, rd(7));
                                text(mem, f_cap, part, cap, t.fg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                                x = cap.left - p(4);
                                if pi + 1 < parts.len() {
                                    let plus_w = p(10);
                                    text(mem, f_sm, "+", RECT { left: x - plus_w, top: rr.top, right: x, bottom: rr.bottom }, t.dim, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                                    x -= plus_w + p(2);
                                }
                            }
                            left_end = x - p(10);
                        }
                    }

                    text(mem, f_body, act.label(), RECT { left: rr.left + p(14), top: rr.top + p(6), right: left_end, bottom: rr.top + p(27) }, t.fg, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                    let sub_line = match conflict {
                        Some(o) => tf!("{} · ⚠ конфликт: {} ({})", "{} · ⚠ conflicts with {} ({})", zh: "{} · ⚠ 冲突：{} ({})", scope, o.tool().name(), o.label()),
                        None => scope.to_string(),
                    };
                    text(mem, f_sm, &sub_line, RECT { left: rr.left + p(14), top: rr.top + p(26), right: left_end, bottom: rr.bottom - p(4) }, if conflict.is_some() { t.warn } else { t.dim }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                }
            }
        }
        RestoreDC(mem, saved);

        // footer status bar
        shape(mem, RECT { left: p(SIDE_W), top: ch - p(FOOT_H), right: cw, bottom: ch - p(FOOT_H) + 1 }, t.sep, 0);
        let (fmsg, fcol) = match &a.status {
            Some((m, true)) => (m.as_str(), t.bad),
            Some((m, false)) => (m.as_str(), t.fg),
            None => (t!("Нажмите строку для записи · ПКМ для меню · Esc сбрасывает поиск", "Click a row to record · Right-click for menu · Esc clears search", zh: "点击任意行录制按键 · 右键打开菜单 · Esc 清空搜索"), t.dim),
        };
        text(mem, f_sm, fmsg, RECT { left: p(SIDE_W + 24), top: ch - p(FOOT_H), right: cw - p(24), bottom: ch }, fcol, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    });

    BitBlt(hdc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
    SelectObject(mem, ob);
    DeleteObject(bmp);
    DeleteDC(mem);
    EndPaint(hwnd, &ps);
}

unsafe fn show_row_menu(hwnd: HWND, act: Action, x: i32, y: i32) {
    let m = CreatePopupMenu();
    AppendMenuW(m, MF_STRING, 1, wide(t!("Изменить клавишу", "Change shortcut", zh: "修改快捷键")).as_ptr());
    AppendMenuW(m, MF_STRING, 2, wide(t!("Отключить", "Disable", zh: "禁用快捷键")).as_ptr());
    AppendMenuW(m, MF_STRING, 3, wide(t!("Сбросить по умолчанию", "Reset to default", zh: "恢复默认")).as_ptr());
    let mut pt = POINT { x, y };
    ClientToScreen(hwnd, &mut pt);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(m);
    match cmd {
        1 => start_recording(hwnd, act),
        2 => apply_shortcut(hwnd, act, sc::NONE),
        3 => apply_shortcut(hwnd, act, act.default()),
        _ => {}
    }
}

unsafe fn reload_state(hwnd: HWND) {
    sc::reload();
    let t = sc::snapshot();
    let inst = TOOLS.map(Tool::is_installed);
    APP.with_borrow_mut(|a| {
        a.table = t;
        a.installed = inst;
        if !any_installed(&inst) {
            a.show_all = true;
        }
    });
    InvalidateRect(hwnd, null(), 0);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == winrust_common::style::msg() {
        winrust_common::style::reload();
        frame(hwnd);
        InvalidateRect(hwnd, null(), 0);
        return 0;
    }
    if msg == sc::msg() {
        reload_state(hwnd);
        return 0;
    }
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            let dpi = APP.with_borrow(|a| a.dpi.max(96));
            let m = &mut *(lp as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT { x: 820 * dpi / 96, y: 540 * dpi / 96 };
            0
        }
        WM_COPYDATA => {
            let cds = &*(lp as *const COPYDATASTRUCT);
            if !cds.lpData.is_null() && cds.cbData > 0 {
                let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                if let Result::Ok(arg) = std::str::from_utf8(bytes) {
                    let (tool, all) = parse_cli_arg(arg);
                    APP.with_borrow_mut(|a| {
                        if let Some(tl) = tool {
                            a.nav = Some(tl);
                            if !a.installed[tool_idx(tl)] {
                                a.show_all = true;
                            }
                        } else if all {
                            a.show_all = true;
                        }
                        a.scroll = 0;
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            1
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let changed = APP.with_borrow_mut(|a| {
                let s = a.dpi as f64 / 96.0;
                let h = hit_test(a, (rc.right as f64 / s).round() as i32, (rc.bottom as f64 / s).round() as i32, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32);
                let c = a.hover != h;
                a.hover = h;
                c
            });
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            0
        }
        WM_SETCURSOR if (lp & 0xFFFF) as u32 == HTCLIENT => {
            let hand = APP.with_borrow(|a| a.hover.is_some());
            SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW }));
            1
        }
        WM_MOUSELEAVE => {
            APP.with_borrow_mut(|a| a.hover = None);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            let d = ((wp >> 16) as i16) as i32;
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            APP.with_borrow_mut(|a| {
                let ch_log = (rc.bottom as f64 * 96.0 / a.dpi as f64).round() as i32;
                let m = max_scroll(&visible_items(a), ch_log);
                a.scroll = (a.scroll - d / 3).clamp(0, m);
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let h = APP.with_borrow(|a| {
                let s = a.dpi as f64 / 96.0;
                hit_test(a, (rc.right as f64 / s).round() as i32, (rc.bottom as f64 / s).round() as i32, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32)
            });
            match h {
                Some(Hit::RecDisable) => {
                    if let Some(act) = APP.with_borrow(|a| a.recording) {
                        stop_recording();
                        apply_shortcut(hwnd, act, sc::NONE);
                    }
                }
                Some(Hit::RecCancel) => {
                    stop_recording();
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::Row(act)) => start_recording(hwnd, act),
                Some(Hit::RowReset(act)) => {
                    stop_recording();
                    apply_shortcut(hwnd, act, act.default());
                }
                Some(Hit::Nav(idx)) => {
                    stop_recording();
                    APP.with_borrow_mut(|a| {
                        let tools = sidebar_tools(&a.installed, a.show_all);
                        a.nav = if idx == 0 { None } else { tools.get(idx - 1).copied() };
                        a.scroll = 0;
                        a.armed_reset = false;
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::ShowAll) => {
                    stop_recording();
                    APP.with_borrow_mut(|a| {
                        a.show_all = !a.show_all;
                        if let Some(tl) = a.nav {
                            if !a.show_all && !a.installed[tool_idx(tl)] {
                                a.nav = None;
                            }
                        }
                        a.scroll = 0;
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::ResetScope) => {
                    stop_recording();
                    let armed = APP.with_borrow_mut(|a| {
                        let was = a.armed_reset;
                        a.armed_reset = !was;
                        was
                    });
                    if armed {
                        let nav = APP.with_borrow(|a| a.nav);
                        let res = match nav {
                            Some(tl) => sc::reset_tool(tl),
                            None => sc::reset_all(),
                        };
                        let t = sc::snapshot();
                        APP.with_borrow_mut(|a| {
                            a.table = t;
                            a.status = Some(match res {
                                Result::Ok(()) => (t!("Горячие клавиши сброшены", "Shortcuts reset to defaults", zh: "已恢复默认快捷键").into(), false),
                                Err(e) => (e, true),
                            });
                        });
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {
                    stop_recording();
                    APP.with_borrow_mut(|a| a.armed_reset = false);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            stop_recording();
            let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let h = APP.with_borrow(|a| {
                let s = a.dpi as f64 / 96.0;
                hit_test(a, (rc.right as f64 / s).round() as i32, (rc.bottom as f64 / s).round() as i32, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32)
            });
            if let Some(Hit::Row(act)) = h {
                show_row_menu(hwnd, act, x, y);
            }
            0
        }
        WM_CHAR => {
            if APP.with_borrow(|a| a.recording.is_some()) {
                return 0;
            }
            let ch = char::from_u32(wp as u32);
            match ch {
                Some('\x08') => {
                    APP.with_borrow_mut(|a| { a.query.pop(); a.scroll = 0; });
                    InvalidateRect(hwnd, null(), 0);
                }
                Some('\x1B') => {
                    let had = APP.with_borrow_mut(|a| {
                        let had = !a.query.is_empty();
                        a.query.clear();
                        a.scroll = 0;
                        had
                    });
                    if had { InvalidateRect(hwnd, null(), 0); } else { DestroyWindow(hwnd); }
                }
                Some(c) if !c.is_control() => {
                    APP.with_borrow_mut(|a| { if a.query.len() < 48 { a.query.push(c); } a.scroll = 0; });
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN => {
            if APP.with_borrow(|a| a.recording.is_some()) {
                return 0;
            }
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            match wp as u16 {
                VK_NEXT | VK_PRIOR => {
                    let dir = if wp as u16 == VK_NEXT { 1 } else { -1 };
                    APP.with_borrow_mut(|a| {
                        let ch_log = (rc.bottom as f64 * 96.0 / a.dpi as f64).round() as i32;
                        let m = max_scroll(&visible_items(a), ch_log);
                        a.scroll = (a.scroll + dir * 220).clamp(0, m);
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_REC_MODS => {
            APP.with_borrow_mut(|a| a.rec_mods = wp as u32);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_REC_CANCEL => {
            stop_recording();
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_REC_ERR => {
            APP.with_borrow_mut(|a| {
                a.status = Some((t!("Глобальной клавише нужен модификатор (Win / Ctrl / Alt / Shift)", "A global shortcut needs Win, Ctrl, Alt or Shift", zh: "全局快捷键需要包含 Win / Ctrl / Alt / Shift 修饰键").into(), true));
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_RECORDED => {
            if let Some(act) = APP.with_borrow(|a| a.recording) {
                stop_recording();
                apply_shortcut(hwnd, act, Shortcut::unpack(wp as u32));
            }
            0
        }
        WM_ACTIVATE if (wp & 0xFFFF) as u32 == WA_INACTIVE => {
            if APP.with_borrow(|a| a.recording.is_some()) {
                stop_recording();
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_DESTROY => {
            stop_recording();
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn focus_existing(arg: &str) -> bool {
    unsafe {
        let h = FindWindowW(wide(CLASS).as_ptr(), null());
        if h.is_null() {
            return false;
        }
        if !arg.is_empty() {
            let bytes = arg.as_bytes();
            let cds = COPYDATASTRUCT { dwData: 0, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
            SendMessageW(h, WM_COPYDATA, 0, &cds as *const _ as isize);
        }
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(h);
        true
    }
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    if focus_existing(&arg) {
        return;
    }
    let (init_tool, force_all) = parse_cli_arg(&arg);
    sc::reload();
    let table = sc::snapshot();
    let installed = TOOLS.map(Tool::is_installed);
    let show_all = force_all || !any_installed(&installed) || init_tool.is_some_and(|tl| !installed[tool_idx(tl)]);

    unsafe {
        let (mut token, mut input): (usize, GdiplusStartupInput) = (0, zeroed());
        input.GdiplusVersion = 1;
        GdiplusStartup(&mut token, &input, null_mut());
        SetProcessDPIAware();
        let dpi = GetDpiForSystem() as i32;
        APP.with_borrow_mut(|a| {
            a.dpi = dpi;
            a.table = table;
            a.installed = installed;
            a.nav = init_tool;
            a.show_all = show_all;
        });
        refresh_fonts();
        let (inst, cls) = (GetModuleHandleW(null()), wide(CLASS));
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst,
            hIcon: LoadIconW(inst, 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: cls.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let title = wide(t!("Горячие клавиши WinRust", "WinRust Shortcuts", zh: "WinRust 快捷键设置"));
        let hwnd = CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, 960 * dpi / 96, 640 * dpi / 96, null_mut(), null_mut(), inst, null());
        MAIN.store(hwnd as isize, Relaxed);
        frame(hwnd);
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_arg_parses_tool_and_all() {
        assert_eq!(parse_cli_arg("rust-explorer"), (Some(Tool::Explorer), false));
        assert_eq!(parse_cli_arg("--all"), (None, true));
        assert_eq!(parse_cli_arg(""), (None, false));
    }

    #[test]
    fn query_filters_by_action_tool_or_key() {
        let sc = Shortcut::parse("Ctrl+Alt+T", true).unwrap();
        assert!(matches_query(Action::BarTile, sc, "ctrl+alt"));
        assert!(matches_query(Action::BarTile, sc, "topbar"));
        assert!(!matches_query(Action::BarTile, sc, "photoview"));
    }

    #[test]
    fn scroll_bounds_and_hit_testing() {
        let mut a = App::default();
        a.dpi = 96;
        a.table = sc::defaults();
        a.installed = [true; TOOLS.len()];
        a.nav = Some(Tool::WizTree);
        let items = visible_items(&a);
        assert_eq!(items.len(), 3);
        assert_eq!(max_scroll(&items, 640), 0);
        assert!(matches!(hit_test(&a, 960, 640, SIDE_W + 40, HEAD_H + 20), Some(Hit::Row(Action::DiskUp))));
        assert!(matches!(hit_test(&a, 960, 640, 40, 24), Some(Hit::Search)));
    }
}
