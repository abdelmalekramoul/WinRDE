#![windows_subsystem = "windows"]
// rust-settings [page]   A small Settings window that does not need Explorer or the Store Settings app.
// Pages: Display (resolution, refresh rate, scale, orientation, HDR, night light, arrangement of several displays by dragging), Sound (output/input
// device, volume, mute, volume per app), Power & storage (battery, power plan, drives, disk cleanup), Network (adapters, Wi-Fi on every adapter:
// radio, connect with a password or 802.1X user name/password, hidden networks, disconnect/forget on right click; mobile hotspot; VPN; proxy), Bluetooth (radio,
// airplane mode, paired and nearby devices), Apps (installed programs, uninstall), Windows Update (check, install), Personalization, Right-click menu, About.
// `page` is a name or an ms-settings: address; anything unknown opens the first page. Esc closes, Up/Down change the page.
// A new resolution or refresh rate is temporary until confirmed: Enter keeps it, Esc or 15 s without a key goes back.
// Safety: only documented Win32/WinRT calls (the one undocumented piece is the default-device switch of the sound panel, see audio.rs);
// written are the HKCU values in `pages()`, the proxy values, the display mode and layout, the audio volume/mute/default device,
// Wi-Fi profiles through the WLAN API (a password typed here goes only into the profile Windows stores), the night-light setting;
// started: a program's own uninstaller after a second click, and this exe again for the night-light filter. No shell, no strings run as commands.
// Display: resolution, refresh rate, scale (undocumented DisplayConfig type -4, the one Windows' Settings uses), orientation, HDR.
// Several displays: pick the display the rows act on, extend/duplicate/one screen only (confirmed like a resolution), make main.
// shortcut: night light is a colour filter of our own (a gamma ramp kept by a helper process), not Windows' schedule-driven one (an undocumented per-build blob).
#[macro_use]
extern crate winrust_common;
mod audio;
mod bt;
mod display;
mod ext;
mod hotspot;
mod menu;
mod net;
mod portal;
mod power;
mod sys;
mod wifi;
mod wu;
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};
use sys::wide;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    NetworkManagement::WiFi::wlan_notification_acm_connection_complete,
    System::{
        LibraryLoader::GetModuleHandleW,
        Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
        SystemInformation::*,
    },
    UI::{HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const STORAGE_SENSE: &str = r"Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy";
const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const WINRUST_ARP: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\WinRust";

enum Row {
    /// On when the DWORD equals `on_when`; a missing value counts as `default`.
    Toggle { label: String, key: &'static str, name: &'static str, on_when: u32, default: u32 },
    Info(String, String),
    /// A click does `Op`; the value shown is read live.
    Cycle(String, fn() -> String, Op),
    /// The volume of the speakers, the microphone or one app.
    Slider(String, audio::Src),
    /// A row that does `Cmd` on a click; the value is shown dim on the right.
    Item(String, String, Cmd),
    /// One of the four slots of the display-arrangement picture; every slot draws its own quarter of it.
    Arrange(u8),
    /// A network adapter; a click shows or hides its details (the Info rows after it) when `bool` is set.
    Adapter(net::Adapter, bool),
    /// A section title above a group of rows (not clickable).
    Header(String),
    /// A switch whose state is read live (None: no such device, drawn disabled); a click does `Op`.
    Switch(String, fn() -> Option<bool>, Op),
    /// A visible Wi-Fi network and its status text: a click connects (asking for a password when it has no profile),
    /// a right click disconnects or forgets a saved one.
    Wifi(wifi::Net, String),
    /// A right-click menu extension: its switch blocks or unblocks the CLSID.
    Menu(menu::Entry),
    /// An optional Windows update (id, title, picked): its switch picks it for "Install selected".
    Optional(String, String, bool),
}

#[derive(Clone, Copy)]
enum Op {
    Res,
    Hz,
    Mute,
    MicMute,
    Orient,
    Scale,
    Hdr,
    Monitor,  // which display the rows below act on
    Topology, // extend / duplicate / one screen only
    Primary,  // make the selected display the main one
    Screen,
    Sleep,
    Plan,
    Radio,  // Wi-Fi on/off
    Hidden, // asks for the name of a hidden network
    Nop, // a live value that does nothing when clicked
    OutDev, // playback device
    InDev,  // recording device
    Night,  // night-light strength
    Proxy,  // asks for the proxy address
    Pac,    // asks for the proxy script address
    Bt,     // Bluetooth radio
    Air,    // airplane mode
    Hot,    // mobile hotspot on/off
    HotName, // asks for the hotspot's network name
    HotPass, // asks for the hotspot's password
    UiLang, // the language of every WinRust program
    WinRustAutoUpdate, // turns WinRust's scheduled auto-update on/off
}

/// The languages the drop-down offers, in the order it shows them.
const LANGS: [winrust_common::Lang; 12] = [winrust_common::Lang::En, winrust_common::Lang::Ru, winrust_common::Lang::Ja, winrust_common::Lang::Pt, winrust_common::Lang::Zh, winrust_common::Lang::Cs, winrust_common::Lang::Es, winrust_common::Lang::De, winrust_common::Lang::Fr, winrust_common::Lang::Tr, winrust_common::Lang::ZhTw, winrust_common::Lang::Ko];

fn lang_text() -> String {
    lang!().name().to_string()
}

#[derive(Clone)]
enum Cmd {
    Vpn(ext::Vpn),
    CleanTemp,
    EmptyBin,
    Uninstall(String),
    BtPair(String),
    BtUnpair(String),
    BtScan,
    AppsSort,
    BtFiles(&'static str), // fsquirt.exe -send / -receive
    Check,
    Install,
    InstallPicked,
    PickUpdate(String),
    Wallpaper,
    Url(String),
}

const CONFIRM_SECS: u32 = 15;
const WM_MOUSELEAVE: u32 = 0x02A3; // not in windows-sys' enabled modules

struct Page {
    title: String,
    rows: Vec<Row>,
}

#[derive(Default)]
struct App {
    pages: Vec<Page>,
    page: usize,
    dpi: i32,
    fonts: [isize; 6], // see refresh_fonts
    mono: bool,        // the fonts are the monospace ones of the terminal/tiling styles
    pending: u32,      // seconds left to confirm a display change; 0 = nothing to confirm
    drag: Option<audio::Src>, // a volume slider is being dragged
    scroll: i32,       // how far the rows are scrolled up, logical px
    hover: Option<usize>, // the clickable row under the pointer
    prompt: Option<Prompt>, // the bottom bar asks for a Wi-Fi password or a hidden network's name
    edit: isize,            // its text field (HWND), 0 when no prompt
    brush: isize,           // the field's background brush
    msg: Option<String>,    // a Wi-Fi status shown in the bottom bar
    connecting: Option<(String, String, bool)>, // (SSID, profile, profile made just now): waiting for the result
    ticks: u32,             // network refreshes since start: every 8th also scans
    pick: Option<Pick>,     // an open drop-down list of values
    arr: Option<ArrDrag>,   // a display of the arrangement picture is being dragged
    layout: Vec<display::Mon>, // the displays as the picture shows them
    armed: Option<String>,  // the row (by label) whose destructive action waits for a second click
    apps: Option<Vec<ext::App>>, // the installed programs, read when the page opens
}

/// A display being dragged in the arrangement picture (desktop pixels).
struct ArrDrag {
    idx: usize,
    grab: (i32, i32), // pointer minus the display's corner
    cur: (i32, i32),  // where the corner is now
    moved: bool,
}

/// A drop-down list under a row: the values to choose from, the current one, and its animation.
struct Pick {
    op: Op,
    row: usize,
    items: Vec<String>,
    cur: Option<usize>,
    hover: Option<usize>,
    top: usize, // first visible item when the list is longer than PICK_MAX
    t0: std::time::Instant,
}

const PICK_ROW: i32 = 36;
const PICK_MAX: usize = 8;

enum Prompt {
    Ssid,
    /// The proxy address (false) or the proxy script address (true).
    Proxy(bool),
    /// An 802.1X network: first the user name, then the password.
    EapUser(wifi::Net),
    EapPass(wifi::Net, String),
    /// The network and whether it is a hidden one (then an empty password means an open network).
    Key(wifi::Net, bool),
    /// The mobile hotspot's network name / password.
    HotName,
    HotPass,
}
thread_local! { static APP: RefCell<App> = RefCell::new(App::default()) }

fn is_on(val: Option<u32>, on_when: u32, default: u32) -> bool {
    val.unwrap_or(default) == on_when
}

fn row_at(y: i32, top: i32, h: i32, n: usize) -> Option<usize> {
    if y < top {
        return None;
    }
    let i = ((y - top) / h) as usize;
    (i < n).then_some(i)
}

fn os_name(product: &str, build: u32) -> String {
    // the registry still says "Windows 10" on Windows 11
    if build >= 22000 { product.replace("Windows 10", "Windows 11") } else { product.to_string() }
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// Words that select each page, in the order of `pages()`.
const PAGE_KEYS: [&[&str]; 10] = [&["display"], &["sound"], &["power", "battery", "storage"], &["network", "wifi", "ethernet"], &["bluetooth", "airplane"], &["apps"], &["update"], &["personal", "color", "theme"], &["contextmenu", "rightclick"], &["about"]];

/// The page a name or an ms-settings: address points at; the first page when nothing matches.
fn page_for(arg: &str) -> usize {
    let a = arg.to_ascii_lowercase();
    PAGE_KEYS.iter().position(|ks| ks.iter().any(|k| a.contains(k))).unwrap_or(0)
}

fn res_text() -> String {
    display::current().map_or("?".into(), |m| format!("{} x {}", m.w, m.h))
}

fn hz_text() -> String {
    display::current().map_or("?".into(), |m| format!("{} Hz", m.hz))
}

fn monitor_text() -> String {
    match display::monitor_info() {
        Some((n, total, name, _)) if total > 1 => format!("{n}/{total} · {name}"),
        Some((_, _, name, _)) => name,
        None => "?".into(),
    }
}

fn topo_text() -> String {
    if display::connected() < 2 {
        return t!("Один экран", "Single display", ja: "単一ディスプレイ", pt: "Tela única", zh: "单显示器", es: "Una sola pantalla", de: "Einzelner Bildschirm", fr: "Écran unique", tr: "Tek ekran", tw: "單一顯示器").into();
    }
    display::topology().map_or("?".into(), |t| topo_name(t).into())
}

fn topo_name(t: display::Topo) -> &'static str {
    use display::Topo::*;
    match t {
        Extend => t!("Расширить", "Extend", ja: "拡張", pt: "Estender", zh: "扩展", es: "Extender", de: "Erweitern", fr: "Étendre", tr: "Genişlet", tw: "延伸"),
        Duplicate => t!("Повторять", "Duplicate", ja: "複製", pt: "Duplicar", zh: "复制", es: "Duplicar", de: "Duplizieren", fr: "Dupliquer", tr: "Çoğalt", tw: "同步顯示"),
        PcOnly => t!("Только этот ПК", "PC screen only", ja: "PC 画面のみ", pt: "Somente a tela do PC", zh: "仅电脑屏幕", es: "Solo la pantalla del PC", de: "Nur PC-Bildschirm", fr: "Écran du PC uniquement", tr: "Yalnızca bilgisayar ekranı", tw: "僅限電腦螢幕"),
        SecondOnly => t!("Только второй экран", "Second screen only", ja: "2 番目の画面のみ", pt: "Somente a segunda tela", zh: "仅第二屏幕", es: "Solo la segunda pantalla", de: "Nur zweiter Bildschirm", fr: "Second écran uniquement", tr: "Yalnızca ikinci ekran", tw: "僅限第二個螢幕"),
    }
}

fn primary_text() -> String {
    match display::monitor_info() {
        Some((_, _, _, true)) => t!("Этот дисплей основной", "This is the main display", ja: "これがメイン ディスプレイです", pt: "Esta é a tela principal", zh: "这是主显示器", es: "Esta es la pantalla principal", de: "Das ist der Hauptbildschirm", fr: "Ceci est l’écran principal", tr: "Bu ana ekran", tw: "這是主顯示器").into(),
        Some(_) => t!("Сделать основным", "Make main", ja: "メインにする", pt: "Tornar principal", zh: "设为主显示器", es: "Convertir en principal", de: "Zum Hauptbildschirm machen", fr: "Définir comme écran principal", tr: "Ana ekran yap", tw: "設為主顯示器").into(),
        None => "?".into(),
    }
}

fn scale_text() -> String {
    display::scale().map_or("?".into(), |p| format!("{p}%"))
}

/// The HDR switch: None (drawn disabled) when the display cannot do HDR.
fn hdr_on() -> Option<bool> {
    display::hdr()
}

fn orient_text() -> String {
    display::orientation().and_then(|o| orient_names().get(o as usize).copied()).unwrap_or("?").into()
}

fn orient_names() -> [&'static str; 4] {
    [t!("Альбомная", "Landscape", ja: "横", pt: "Paisagem", zh: "横向", es: "Horizontal", de: "Querformat", fr: "Paysage", tr: "Yatay", tw: "橫向"), t!("Книжная", "Portrait", ja: "縦", pt: "Retrato", zh: "纵向", es: "Vertical", de: "Hochformat", tr: "Dikey", tw: "直向"), t!("Альбомная (перевёрнутая)", "Landscape (flipped)", ja: "横 (反転)", pt: "Paisagem (invertida)", zh: "横向（翻转）", es: "Horizontal (volteada)", de: "Querformat (umgedreht)", fr: "Paysage (retourné)", tr: "Yatay (ters)", tw: "橫向（翻轉）"), t!("Книжная (перевёрнутая)", "Portrait (flipped)", ja: "縦 (反転)", pt: "Retrato (invertido)", zh: "纵向（翻转）", es: "Vertical (volteada)", de: "Hochformat (umgedreht)", fr: "Portrait (retourné)", tr: "Dikey (ters)", tw: "直向（翻轉）")]
}

/// Rows whose value is picked from a list (the others act on a click). Screen modes need a second screen.
fn listed(op: Op) -> bool {
    matches!(op, Op::Res | Op::Hz | Op::Orient | Op::Scale | Op::Monitor | Op::Plan | Op::Screen | Op::Sleep | Op::OutDev | Op::InDev | Op::Night | Op::UiLang)
        || (matches!(op, Op::Topology) && display::connected() > 1)
}

/// The values a list offers and the index of the current one. None when there is nothing to choose.
fn choices(op: Op) -> Option<(Vec<String>, Option<usize>)> {
    let list = match op {
        Op::UiLang => (LANGS.iter().map(|l| l.name().to_string()).collect(), LANGS.iter().position(|l| *l == lang!())),
        Op::Res => {
            let (modes, c) = (display::modes(), display::current()?);
            let r = display::resolutions(&modes);
            (r.iter().map(|(w, h)| format!("{w} x {h}")).collect(), r.iter().position(|&x| x == (c.w, c.h)))
        }
        Op::Hz => {
            let (modes, c) = (display::modes(), display::current()?);
            let r = display::rates_at(&modes, c);
            (r.iter().map(|h| format!("{h} Hz")).collect(), r.iter().position(|&h| h == c.hz))
        }
        Op::Orient => (orient_names().iter().map(|s| s.to_string()).collect(), display::orientation().map(|o| o as usize)),
        Op::Scale => {
            let (v, i) = display::scales()?;
            (v.iter().map(|p| format!("{p}%")).collect(), Some(i))
        }
        Op::Monitor => (display::monitor_names(), Some(display::selected_index())),
        Op::Topology if display::connected() > 1 => {
            let cur = display::topology();
            (display::Topo::ALL.iter().map(|&t| topo_name(t).to_string()).collect(), display::Topo::ALL.iter().position(|&t| Some(t) == cur))
        }
        Op::OutDev | Op::InDev => {
            let d = audio::devices(matches!(op, Op::InDev));
            (d.iter().map(|d| d.name.clone()).collect(), d.iter().position(|d| d.default))
        }
        Op::Night => (night_labels(), ext::NIGHT_STEPS.iter().position(|&k| k == ext::night_kelvin())),
        Op::Plan => power::plans(),
        Op::Screen => power::timeouts(power::Timeout::Screen),
        Op::Sleep => power::timeouts(power::Timeout::Sleep),
        _ => return None,
    };
    (!list.0.is_empty()).then_some(list)
}

/// Applies entry `i` of `choices(op)`. Display modes are temporary until confirmed (the 15 s countdown in the bottom bar).
unsafe fn choose(hwnd: HWND, op: Op, i: usize) {
    let confirm = || unsafe {
        APP.with_borrow_mut(|a| a.pending = CONFIRM_SECS);
        SetTimer(hwnd, 1, 1000, None);
    };
    let (modes, cur) = (display::modes(), display::current());
    match (op, cur) {
        (Op::Res, Some(c)) => {
            if let Some(&(w, h)) = display::resolutions(&modes).get(i) {
                let m = display::with_res(&modes, c, w, h);
                if m != c && display::apply(m, false) {
                    confirm();
                }
            }
        }
        (Op::Hz, Some(c)) => {
            if let Some(&hz) = display::rates_at(&modes, c).get(i) {
                if hz != c.hz && display::apply(display::Mode { hz, ..c }, false) {
                    confirm();
                }
            }
        }
        (Op::Orient, _) if display::orientation() != Some(i as u32) && display::set_orientation(i as u32, false) => confirm(),
        (Op::Scale, _) => drop(display::set_scale_index(i)),
        (Op::Monitor, _) => display::select_monitor(i),
        (Op::UiLang, _) => {
            if let Some(&l) = LANGS.get(i) {
                if l != lang!() {
                    let written = winrust_common::set_lang(l);
                    // the titles and rows of this window are read again right away; the other programs follow the broadcast
                    APP.with_borrow_mut(|a| a.pages = pages());
                    unsafe { refresh_page(hwnd) };
                    note(if written {
                        t!(
                            "Язык изменён во всех программах WinRust.",
                            "Language changed in every WinRust program.",
                            ja: "すべての WinRust プログラムの言語を変更しました。",
                            pt: "Idioma alterado em todos os programas da WinRust.",
                            zh: "所有 WinRust 程序的语言都已切换。", es: "Idioma cambiado en todos los programas de WinRust.", de: "Die Sprache wurde in allen WinRust-Programmen geändert.", fr: "La langue a été changée dans tous les programmes WinRust.", tr: "Dil bütün WinRust programlarında değiştirildi.", tw: "所有 WinRust 程式的語言均已切換。", ko: "모든 WinRust 프로그램의 언어가 변경되었습니다."
                        )
                    } else {
                        t!(
                            "Язык переключён только в этом окне: %ProgramData%\\WinRust\\lang.txt защищён от записи. Запустите установщик от имени администратора, чтобы он применился везде.",
                            "Only this window switched: %ProgramData%\\WinRust\\lang.txt could not be written. Run the installer as administrator to apply the language everywhere.",
                            ja: "このウィンドウだけが切り替わりました: %ProgramData%\\WinRust\\lang.txt に書き込めません。すべてに反映するにはインストーラーを管理者として実行してください。",
                            pt: "Somente esta janela mudou: não foi possível gravar %ProgramData%\\WinRust\\lang.txt. Execute o instalador como administrador para aplicar o idioma em todos.",
                            zh: "只有这个窗口切换了：无法写入 %ProgramData%\\WinRust\\lang.txt。请以管理员身份运行安装程序，才能让所有程序都生效。", es: "Solo cambió esta ventana: no se pudo escribir %ProgramData%\\WinRust\\lang.txt. Ejecuta el instalador como administrador para aplicar el idioma en todas.", de: "Nur dieses Fenster wurde umgestellt: %ProgramData%\\WinRust\\lang.txt konnte nicht geschrieben werden. Führen Sie das Setup als Administrator aus, um die Sprache überall zu übernehmen.", fr: "La langue n’a changé que dans cette fenêtre : impossible d’écrire %ProgramData%\\WinRust\\lang.txt. Relancez l’installeur en tant qu’administrateur pour appliquer la langue partout.", tr: "Yalnızca bu pencerenin dili değişti: %ProgramData%\\WinRust\\lang.txt yazılamadı. Her yerde uygulamak için kurucuyu yönetici olarak aç.", tw: "僅切換此視窗：無法寫入 %ProgramData%\\WinRust\\lang.txt。請以系統管理員身分執行安裝程式，以套用至所有程式。", ko: "이 창에만 언어가 적용되었습니다. %ProgramData%\\WinRust\\lang.txt에 쓸 수 없습니다. 모든 프로그램에 적용하려면 설치 프로그램을 관리자 권한으로 실행하세요."
                        )
                    }.to_string());
                }
            }
        }
        (Op::Topology, _) => {
            if display::Topo::ALL.get(i).is_some_and(|&t| display::set_topology_to(t)) {
                confirm();
            }
        }
        (Op::OutDev | Op::InDev, _) => {
            if let Some(d) = audio::devices(matches!(op, Op::InDev)).get(i) {
                audio::set_default(&d.id);
            }
        }
        (Op::Night, _) => ext::set_night(ext::NIGHT_STEPS.get(i).copied().unwrap_or(0)),
        (Op::Plan, _) => power::set_plan(i),
        (Op::Screen, _) => power::set_timeout(power::Timeout::Screen, i),
        (Op::Sleep, _) => power::set_timeout(power::Timeout::Sleep, i),
        _ => {}
    }
}

unsafe fn open_pick(hwnd: HWND, op: Op, row: usize) {
    let Some((items, cur)) = choices(op) else { return };
    let top = cur.unwrap_or(0).saturating_sub(PICK_MAX / 2).min(items.len().saturating_sub(PICK_MAX));
    APP.with_borrow_mut(|a| a.pick = Some(Pick { op, row, items, cur, hover: cur, top, t0: std::time::Instant::now() }));
    unsafe { SetTimer(hwnd, 4, 15, None) }; // animation frames
}

/// Where the open list sits (device px), how many items show, and whether it opens downward from its row.
fn pick_geom(a: &App, cw: i32, ch: i32) -> Option<(RECT, usize, bool)> {
    let pk = a.pick.as_ref()?;
    let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
    let (cl, cr) = col(cw, a.dpi);
    let scroll = a.scroll.min(max_scroll(a.pages.get(a.page).map_or(0, |pg| pg.rows.len()), ch * 96 / a.dpi.max(1)));
    let row_top = p(ROWS_TOP + ROW_H * pk.row as i32 - scroll);
    let n = pk.items.len().min(PICK_MAX);
    let (w, h) = (p(280).min(cr - cl), p(12 + PICK_ROW * n as i32));
    let left = cr - w - p(6);
    let down = row_top + p(ROW_H) + h + p(12) <= ch || row_top - h < p(12);
    let top = if down { row_top + p(ROW_H) - p(2) } else { row_top - h + p(2) };
    Some((RECT { left, top, right: left + w, bottom: top + h }, n, down))
}

/// The list item under (x, y), as an index into its items.
fn pick_item(a: &App, cw: i32, ch: i32, x: i32, y: i32) -> Option<usize> {
    let (r, n, _) = pick_geom(a, cw, ch)?;
    let row = a.dpi * PICK_ROW / 96;
    let pad = a.dpi * 6 / 96;
    (x >= r.left && x < r.right && y >= r.top + pad && y < r.top + pad + row * n as i32).then(|| a.pick.as_ref().unwrap().top + ((y - r.top - pad) / row) as usize)
}

fn night_labels() -> Vec<String> {
    ext::NIGHT_STEPS
        .iter()
        .map(|&k| match k {
            0 => t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关", es: "Desactivado", de: "Aus", fr: "Désactivé", tr: "Kapalı", tw: "關閉").to_string(),
            5500 => tf!("Слабый · {} K", "Low · {} K", ja: "弱 · {} K", pt: "Fraco · {} K", zh: "弱 · {} K", es: "Baja · {} K", de: "Schwach · {} K", fr: "Faible · {} K", tr: "Düşük · {} K", tw: "低 · {} K", k),
            4800 => tf!("Средний · {} K", "Medium · {} K", ja: "中 · {} K", pt: "Médio · {} K", zh: "中 · {} K", es: "Media · {} K", de: "Mittel · {} K", fr: "Moyen · {} K", tr: "Orta · {} K", tw: "中 · {} K", k),
            4200 => tf!("Сильный · {} K", "Strong · {} K", ja: "強 · {} K", pt: "Forte · {} K", zh: "强 · {} K", es: "Fuerte · {} K", de: "Stark · {} K", fr: "Fort · {} K", tr: "Güçlü · {} K", tw: "強 · {} K", k),
            _ => tf!("Максимальный · {} K", "Maximum · {} K", ja: "最大 · {} K", pt: "Máximo · {} K", zh: "最高 · {} K", es: "Máxima · {} K", de: "Maximal · {} K", fr: "Maximal · {} K", tr: "En yüksek · {} K", tw: "最高 · {} K", k),
        })
        .collect()
}

fn out_dev_text() -> String {
    audio::default_name(false)
}

fn in_dev_text() -> String {
    audio::default_name(true)
}

fn bt_on() -> Option<bool> {
    bt::state().bt
}

fn air_on() -> Option<bool> {
    bt::state().air
}

fn hot_on() -> Option<bool> {
    hotspot::state().on
}

fn hot_name() -> String {
    hotspot::state().ssid
}

fn hot_pass() -> String {
    hotspot::state().pass
}

fn screen_text() -> String {
    power::timeout_text(power::Timeout::Screen)
}

fn sleep_text() -> String {
    power::timeout_text(power::Timeout::Sleep)
}

const NET_PAGE: usize = 3;
const BT_PAGE: usize = 4;
const APPS_PAGE: usize = 5;
const WU_PAGE: usize = 6;
const MENU_PAGE: usize = 8;

thread_local! { static EXPANDED: RefCell<Option<String>> = const { RefCell::new(None) } } // the adapter whose details show
thread_local! { static RADIO: std::cell::Cell<Option<(bool, bool)>> = const { std::cell::Cell::new(None) } }

/// The Wi-Fi switch: None (drawn disabled) without an adapter or with the hardware switch off.
fn radio_on() -> Option<bool> {
    RADIO.get().filter(|r| r.1).map(|r| r.0)
}

fn sound_muted() -> Option<bool> {
    audio::muted(false)
}

fn mic_muted() -> Option<bool> {
    audio::muted(true)
}

/// Lit bars (1..=4) for a WLAN signal quality (0..=100).
fn bars(q: u32) -> u32 {
    match q {
        0..=19 => 1,
        20..=44 => 2,
        45..=69 => 3,
        _ => 4,
    }
}

fn wifi_note(n: &wifi::Net) -> String {
    use wifi::Sec::*;
    match (n.connected, &n.profile, n.sec) {
        (true, ..) => t!("Подключено  ·  правый клик: отключить, забыть", "Connected  ·  right click: disconnect, forget", ja: "接続済み  ·  右クリック: 切断、削除", pt: "Conectado  ·  botão direito: desconectar, esquecer", zh: "已连接  ·  右键：断开、忘记", es: "Conectado  ·  clic derecho: desconectar, olvidar", de: "Verbunden  ·  Rechtsklick: trennen, entfernen", fr: "Connecté  ·  clic droit : déconnecter ou oublier", tr: "Bağlı · sağ tık: bağlantıyı kes, unut", tw: "已連線  ·  按右鍵：中斷連線、忘記網路").into(),
        (_, Some(_), _) => t!("Сохранена", "Saved", ja: "保存済み", pt: "Salva", zh: "已保存", es: "Guardada", de: "Gespeichert", fr: "Enregistré", tr: "Kaydedildi", tw: "已儲存").into(),
        (_, _, None) if n.eap.is_some() => t!("Корпоративная (802.1X)  ·  имя и пароль", "Enterprise (802.1X)  ·  user name and password", ja: "エンタープライズ (802.1X)  ·  ユーザー名とパスワード", pt: "Empresarial (802.1X)  ·  nome de usuário e senha", zh: "企业级 (802.1X)  ·  用户名和密码", es: "Empresarial (802.1X)  ·  nombre de usuario y contraseña", de: "Unternehmen (802.1X)  ·  Benutzername und Kennwort", fr: "Entreprise (802.1X)  ·  nom d’utilisateur et mot de passe", tr: "Kurumsal (802.1X) · kullanıcı adı ve parola", tw: "企業版 (802.1X)  ·  使用者名稱與密碼").into(),
        (_, _, None) => t!("Корпоративная, сертификатом: не поддерживается", "Enterprise with certificates: not supported", ja: "証明書を使うエンタープライズ: 非対応", pt: "Empresarial com certificados: sem suporte", zh: "证书认证的企业级网络：不支持", es: "Empresarial con certificados: no compatible", de: "Unternehmen mit Zertifikaten: nicht unterstützt", fr: "Entreprise avec certificats : non pris en charge", tr: "Sertifikalı kurumsal ağ: desteklenmiyor", tw: "不支援使用憑證的企業網路").into(),
        (_, _, Some(Open | Owe)) => t!("Открытая сеть", "Open network", ja: "オープン ネットワーク", pt: "Rede aberta", zh: "开放网络", es: "Red abierta", de: "Offenes Netzwerk", fr: "Réseau ouvert", tr: "Açık ağ", tw: "開放式網路").into(),
        (_, _, Some(s)) => {
            let kind = match s {
                Wep { .. } => "WEP",
                Wpa { .. } => "WPA",
                Wpa3 => "WPA3",
                _ => "WPA2",
            };
            tf!("Защищена  ·  {}", "Secured  ·  {}", ja: "セキュリティ保護あり  ·  {}", pt: "Protegida  ·  {}", zh: "已加密  ·  {}", es: "Protegida  ·  {}", de: "Gesichert  ·  {}", fr: "Sécurisé  ·  {}", tr: "Güvenli · {}", tw: "已加密  ·  {}", kind)
        }
    }
}

/// Adapters with their addresses, Wi-Fi on/off, the visible networks, then the system pages for VPN and proxy.
fn network_rows() -> Vec<Row> {
    let mut rows = vec![];
    let adapters = net::adapters();
    if !adapters.is_empty() {
        rows.push(Row::Header(t!("Подключения", "Connections", ja: "接続", pt: "Conexões", zh: "连接", es: "Conexiones", de: "Verbindungen", fr: "Connexions", tr: "Bağlantılar", tw: "連線").into()));
    }
    for a in adapters {
        let open = EXPANDED.with_borrow(|e| e.as_deref() == Some(a.name.as_str()));
        let details = if open { a.details() } else { vec![] };
        rows.push(Row::Adapter(a, open));
        rows.extend(details.into_iter().map(|(l, v)| Row::Info(l, v)));
    }
    let radio = wifi::radio();
    RADIO.set(radio);
    if let Some((_, hw)) = radio {
        rows.push(Row::Header("Wi-Fi".into()));
        let label = if hw { "Wi-Fi".into() } else { t!("Wi-Fi выключен кнопкой на устройстве", "Wi-Fi is off by the hardware switch", ja: "Wi-Fi がハードウェア スイッチでオフになっています", pt: "O Wi-Fi está desligado pela chave de hardware", zh: "Wi-Fi 已被硬件开关关闭", es: "El Wi-Fi está apagado con el interruptor físico", de: "Wi-Fi ist über den Hardwareschalter ausgeschaltet", fr: "Le Wi-Fi est désactivé par le commutateur matériel", tr: "Wi-Fi donanım anahtarıyla kapalı", tw: "Wi-Fi 已被硬體開關關閉").into() };
        rows.push(Row::Switch(label, radio_on, Op::Radio));
        portal::watch();
        for n in wifi::list().into_iter().take(12) {
            let note = wifi_note(&n);
            let connected = n.connected;
            rows.push(Row::Wifi(n, note));
            if connected {
                if let Some(url) = portal::current() {
                    // a captive portal (campus Wi-Fi): the login page sits right under the network, as in Windows
                    rows.push(Row::Item(t!("Требуется вход", "Sign in required", ja: "サインインが必要です", pt: "É necessário entrar", zh: "需要登录", es: "Es necesario iniciar sesión", de: "Anmeldung erforderlich", fr: "Connexion requise", tr: "Oturum açmanız gerekiyor", tw: "需要登入").into(), t!("открыть страницу входа", "open login page", ja: "ログイン ページを開く", pt: "abrir página de login", zh: "点击打开登录页", es: "abrir página de inicio de sesión", de: "Anmeldeseite öffnen", fr: "ouvrir la page de connexion", tr: "oturum açma sayfasını aç", tw: "開啟登入頁面").into(), Cmd::Url(url)));
                }
            }
        }
        if wifi::DENIED.load(std::sync::atomic::Ordering::Relaxed) {
            rows.push(Row::Info(t!("Список сетей скрыт Windows", "Windows hides the networks", ja: "Windows がネットワークを非表示にしています", pt: "O Windows oculta as redes", zh: "Windows 隐藏了网络列表", es: "Windows oculta las redes", de: "Windows blendet die Netzwerke aus", fr: "Windows masque les réseaux", tr: "Windows ağları gizliyor", tw: "Windows 已隱藏網路清單").into(), t!("включите геолокацию для приложений", "turn on location for desktop apps", ja: "アプリの位置情報を有効にしてください", pt: "ative a localização para aplicativos", zh: "请为桌面应用开启定位", es: "activa la ubicación para las aplicaciones de escritorio", de: "Standort für Desktop-Apps aktivieren", fr: "activez la localisation pour les applications de bureau", tr: "masaüstü uygulamaları için konumu aç", tw: "請為桌面應用程式開啟位置權限").into()));
        }
        if radio.is_some_and(|r| r.0 && r.1) {
            rows.push(Row::Cycle(t!("Другая сеть…", "Other network…", ja: "その他のネットワーク…", pt: "Outra rede…", zh: "其他网络…", es: "Otra red…", de: "Anderes Netzwerk …", fr: "Autre réseau…", tr: "Diğer ağ…", tw: "其他網路…").into(), String::new, Op::Hidden));
        }
    }
    rows.push(Row::Header(t!("Мобильная точка доступа", "Mobile hotspot", ja: "モバイル ホットスポット", pt: "Hotspot móvel", zh: "移动热点", es: "Punto de acceso móvil", de: "Mobiler Hotspot", fr: "Point d’accès mobile", tr: "Mobil erişim noktası", tw: "行動熱點").into()));
    let hs = hotspot::state();
    let label = if hs.on.is_some() { t!("Раздавать интернет по Wi-Fi", "Share the internet over Wi-Fi", ja: "Wi-Fi でインターネットを共有", pt: "Compartilhar a internet por Wi-Fi", zh: "通过 Wi-Fi 共享网络", es: "Compartir internet por Wi-Fi", de: "Internet über Wi-Fi teilen", fr: "Partager la connexion Internet via le Wi-Fi", tr: "İnterneti Wi-Fi üzerinden paylaş", tw: "透過 Wi-Fi 分享網路") } else { t!("Точка доступа: нет подключения к интернету для раздачи", "Hotspot: no internet connection to share", ja: "ホットスポット: 共有できるインターネット接続がありません", pt: "Hotspot: sem conexão com a internet para compartilhar", zh: "移动热点：没有可共享的互联网连接", es: "Punto de acceso: no hay conexión a internet para compartir", de: "Hotspot: keine Internetverbindung zum Teilen", fr: "Point d’accès : aucune connexion Internet à partager", tr: "Erişim noktası: paylaşılacak internet bağlantısı yok", tw: "行動熱點：沒有可分享的網際網路連線") };
    rows.push(Row::Switch(label.into(), hot_on, Op::Hot));
    if hs.on.is_some() {
        rows.push(Row::Cycle(t!("Имя сети", "Network name", ja: "ネットワーク名", pt: "Nome da rede", zh: "网络名称", es: "Nombre de red", de: "Netzwerkname", fr: "Nom du réseau", tr: "Ağ adı", tw: "網路名稱").into(), hot_name, Op::HotName));
        rows.push(Row::Cycle(t!("Пароль сети", "Network password", ja: "ネットワーク パスワード", pt: "Senha da rede", zh: "网络密码", es: "Contraseña de red", de: "Netzwerkkennwort", fr: "Mot de passe du réseau", tr: "Ağ parolası", tw: "網路密碼").into(), hot_pass, Op::HotPass));
    }
    if !hs.note.is_empty() {
        rows.push(Row::Info(t!("Последняя ошибка", "Last error", ja: "最後のエラー", pt: "Último erro", zh: "上次错误", es: "Último error", de: "Letzter Fehler", fr: "Dernière erreur", tr: "Son hata", tw: "上次錯誤").into(), hs.note));
    }
    rows.push(Row::Header("VPN".into()));
    let vpns = ext::vpns();
    if vpns.is_empty() {
        rows.push(Row::Info(t!("VPN-подключения", "VPN connections", ja: "VPN 接続", pt: "Conexões VPN", zh: "VPN 连接", es: "Conexiones VPN", de: "VPN-Verbindungen", fr: "Connexions VPN", tr: "VPN bağlantıları", tw: "VPN 連線").into(), t!("не настроены", "none set up", ja: "未設定", pt: "nenhuma configurada", zh: "尚未设置", es: "ninguna configurada", de: "keine eingerichtet", fr: "aucune configuration", tr: "henüz ayarlanmamış", tw: "尚未設定").into()));
    }
    for v in vpns {
        let state = if v.on { t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接", es: "Conectado", de: "Verbunden", fr: "Connecté", tr: "Bağlı", tw: "已連線") } else { t!("Отключено", "Disconnected", ja: "切断", pt: "Desconectado", zh: "已断开", es: "Desconectado", de: "Getrennt", fr: "Déconnecté", tr: "Bağlı değil", tw: "已中斷連線") };
        rows.push(Row::Item(v.name.clone(), state.into(), Cmd::Vpn(v)));
    }
    rows.push(Row::Header(t!("Прокси-сервер", "Proxy", ja: "プロキシ", pt: "Proxy", zh: "代理").into()));
    rows.push(toggle_row(t!("Использовать прокси-сервер", "Use a proxy server", ja: "プロキシ サーバーを使う", pt: "Usar um servidor proxy", zh: "使用代理服务器", es: "Usar un servidor proxy", de: "Proxyserver verwenden", fr: "Utiliser un serveur proxy", tr: "Proxy sunucusu kullan", tw: "使用 Proxy 伺服器"), ext::INET, "ProxyEnable", 1, 0));
    rows.push(Row::Cycle(t!("Адрес прокси-сервера", "Proxy address", ja: "プロキシ アドレス", pt: "Endereço do proxy", zh: "代理地址", es: "Dirección del proxy", de: "Proxyadresse", fr: "Adresse du proxy", tr: "Proxy adresi", tw: "Proxy 位址").into(), ext::proxy_text, Op::Proxy));
    rows.push(Row::Cycle(t!("Скрипт настройки (PAC)", "Setup script (PAC)", ja: "セットアップ スクリプト (PAC)", pt: "Script de configuração (PAC)", zh: "设置脚本 (PAC)", es: "Script de configuración (PAC)", de: "Konfigurationsskript (PAC)", fr: "Script de configuration (PAC)", tr: "Kurulum betiği (PAC)", tw: "設定指令碼 (PAC)").into(), ext::pac_text, Op::Pac));
    rows
}

fn toggle_row(label: &str, key: &'static str, name: &'static str, on_when: u32, default: u32) -> Row {
    Row::Toggle { label: label.into(), key, name, on_when, default }
}

fn display_rows() -> Vec<Row> {
    let head = |s: &str| Row::Header(s.into());
    let mut rows = vec![head(t!("Дисплеи", "Displays", ja: "ディスプレイ", pt: "Telas", zh: "显示器", es: "Pantallas", de: "Bildschirme", fr: "Écrans", tr: "Ekranlar", tw: "顯示器", ko: "디스플레이"))];
    if display::layout().len() > 1 {
        rows.extend((0..4).map(Row::Arrange));
    }
    rows.extend([
        Row::Cycle(t!("Дисплей", "Display", ja: "ディスプレイ", pt: "Tela", zh: "显示器", es: "Pantalla", de: "Bildschirm", fr: "Écran", tr: "Ekran", tw: "顯示器", ko: "디스플레이").into(), monitor_text, Op::Monitor),
        Row::Cycle(t!("Несколько экранов", "Multiple displays", ja: "複数のディスプレイ", pt: "Várias telas", zh: "多显示器", es: "Varias pantallas", de: "Mehrere Bildschirme", fr: "Écrans multiples", tr: "Birden çok ekran", tw: "多個顯示器", ko: "다중 디스플레이").into(), topo_text, Op::Topology),
        Row::Cycle(t!("Основной дисплей", "Main display", ja: "メイン ディスプレイ", pt: "Tela principal", zh: "主显示器", es: "Pantalla principal", de: "Hauptbildschirm", fr: "Écran principal", tr: "Ana ekran", tw: "主顯示器", ko: "기본 디스플레이").into(), primary_text, Op::Primary),
        head(t!("Выбранный дисплей", "Selected display", ja: "選択したディスプレイ", pt: "Tela selecionada", zh: "所选显示器", es: "Pantalla seleccionada", de: "Ausgewählter Bildschirm", fr: "Écran sélectionné", tr: "Seçili ekran", tw: "選取的顯示器", ko: "선택한 디스플레이")),
        Row::Cycle(t!("Разрешение", "Resolution", ja: "解像度", pt: "Resolução", zh: "分辨率", es: "Resolución", de: "Auflösung", fr: "Résolution", tr: "Çözünürlük", tw: "解析度", ko: "해상도").into(), res_text, Op::Res),
        Row::Cycle(t!("Частота обновления", "Refresh rate", ja: "リフレッシュ レート", pt: "Taxa de atualização", zh: "刷新率", es: "Frecuencia de actualización", de: "Bildwiederholrate", fr: "Fréquence de rafraîchissement", tr: "Yenileme hızı", tw: "重新整理率", ko: "새로 고침 빈도").into(), hz_text, Op::Hz),
        Row::Cycle(t!("Масштаб", "Scale", ja: "拡大縮小", pt: "Escala", zh: "缩放", es: "Escala", de: "Skalierung", fr: "Échelle", tr: "Ölçek", tw: "縮放比例", ko: "배율").into(), scale_text, Op::Scale),
        Row::Cycle(t!("Ориентация", "Orientation", ja: "向き", pt: "Orientação", zh: "方向", es: "Orientación", de: "Ausrichtung", tr: "Yön", tw: "顯示方向", ko: "화면 방향").into(), orient_text, Op::Orient),
        Row::Switch(t!("HDR", "HDR", ja: "HDR", pt: "HDR", zh: "HDR").into(), hdr_on, Op::Hdr),
        head(t!("Цвет", "Colour", ja: "色", pt: "Cor", zh: "颜色", es: "Color", de: "Farbe", fr: "Couleur", tr: "Renk", tw: "色彩", ko: "색상")),
        Row::Cycle(t!("Ночной свет", "Night light", ja: "夜間モード", pt: "Luz noturna", zh: "夜间模式", es: "Luz nocturna", de: "Nachtlicht", fr: "Éclairage nocturne", tr: "Gece ışığı", tw: "夜間光線", ko: "야간 모드").into(), ext::night_text, Op::Night),
    ]);
    rows
}

fn sound_rows() -> Vec<Row> {
    let head = |s: &str| Row::Header(s.into());
    let mut rows = vec![
        head(t!("Вывод", "Output", ja: "出力", pt: "Saída", zh: "输出", es: "Salida", de: "Ausgabe", fr: "Sortie", tr: "Çıkış", tw: "輸出", ko: "출력")),
        Row::Cycle(t!("Устройство вывода", "Output device", ja: "出力デバイス", pt: "Dispositivo de saída", zh: "输出设备", es: "Dispositivo de salida", de: "Ausgabegerät", fr: "Périphérique de sortie", tr: "Çıkış aygıtı", tw: "輸出裝置", ko: "출력 장치").into(), out_dev_text, Op::OutDev),
        Row::Slider(t!("Громкость", "Volume", ja: "音量", pt: "Volume", zh: "音量", es: "Volumen", de: "Lautstärke", tr: "Ses düzeyi", tw: "音量", ko: "볼륨").into(), audio::Src::Out),
        Row::Switch(t!("Без звука", "Mute", ja: "ミュート", pt: "Silenciar", zh: "静音", es: "Silenciar", de: "Stumm", fr: "Muet", tr: "Sessize al", tw: "靜音", ko: "음소거").into(), sound_muted, Op::Mute),
        head(t!("Ввод", "Input", ja: "入力", pt: "Entrada", zh: "输入", es: "Entrada", de: "Eingabe", fr: "Entrée", tr: "Giriş", tw: "輸入", ko: "입력")),
        Row::Cycle(t!("Устройство ввода", "Input device", ja: "入力デバイス", pt: "Dispositivo de entrada", zh: "输入设备", es: "Dispositivo de entrada", de: "Eingabegerät", fr: "Périphérique d’entrée", tr: "Giriş aygıtı", tw: "輸入裝置", ko: "입력 장치").into(), in_dev_text, Op::InDev),
        Row::Slider(t!("Микрофон", "Microphone", ja: "マイク", pt: "Microfone", zh: "麦克风", es: "Micrófono", de: "Mikrofon", tr: "Mikrofon", tw: "麥克風", ko: "마이크").into(), audio::Src::Mic),
        Row::Switch(t!("Микрофон выключен", "Microphone muted", ja: "マイクをミュート中", pt: "Microfone silenciado", zh: "麦克风已静音", es: "Micrófono silenciado", de: "Mikrofon stummgeschaltet", fr: "Microphone coupé", tr: "Mikrofon sessizde", tw: "麥克風已靜音", ko: "마이크 음소거").into(), mic_muted, Op::MicMute),
        head(t!("Громкость приложений", "Volume per app", ja: "アプリごとの音量", pt: "Volume por app", zh: "应用音量", es: "Volumen por aplicación", de: "Lautstärke pro App", fr: "Volume par application", tr: "Uygulama başına ses düzeyi", tw: "應用程式音量", ko: "앱별 볼륨")),
    ];
    let apps = audio::apps();
    if apps.is_empty() {
        rows.push(Row::Info(t!("Приложения со звуком", "Apps with sound", ja: "音を出しているアプリ", pt: "Apps com som", zh: "正在发声的应用", es: "Aplicaciones con sonido", de: "Apps mit Ton", fr: "Applications avec du son", tr: "Ses kullanan uygulamalar", tw: "正在播放音效的應用程式").into(), t!("сейчас нет", "none right now", ja: "現在なし", pt: "nenhum no momento", zh: "当前没有", es: "ninguna por ahora", de: "derzeit keine", fr: "aucune pour le moment", tr: "şu anda yok", tw: "目前無項目").into()));
    }
    rows.extend(apps.into_iter().map(|(pid, name)| Row::Slider(name, audio::Src::App(pid))));
    rows
}

fn power_rows() -> Vec<Row> {
    let head = |s: &str| Row::Header(s.into());
    let bin = ext::bin_bytes();
    [
        vec![
            head(t!("Питание", "Power", ja: "電源", pt: "Energia", zh: "电源", es: "Energía", de: "Energie", fr: "Alimentation", tr: "Güç", tw: "電源", ko: "전원")),
            Row::Cycle(t!("Батарея", "Battery", ja: "バッテリー", pt: "Bateria", zh: "电池", es: "Batería", de: "Akku", fr: "Batterie", tr: "Pil", tw: "電池", ko: "배터리").into(), power::battery_text, Op::Nop),
            Row::Cycle(t!("Схема питания", "Power plan", ja: "電源プラン", pt: "Plano de energia", zh: "电源计划", es: "Plan de energía", de: "Energiesparplan", fr: "Mode de gestion de l’alimentation", tr: "Güç planı", tw: "電源計畫", ko: "전원 관리 옵션").into(), power::plan_text, Op::Plan),
            Row::Cycle(t!("Отключать экран через", "Turn screen off after", ja: "ディスプレイの電源を切るまでの時間", pt: "Desligar a tela após", zh: "在此时间后关闭屏幕", es: "Apagar la pantalla después de", de: "Bildschirm ausschalten nach", fr: "Éteindre l’écran après", tr: "Ekranı şu süre sonra kapat", tw: "關閉螢幕時間", ko: "화면 끄기").into(), screen_text, Op::Screen),
            Row::Cycle(t!("Переходить в сон через", "Sleep after", ja: "スリープするまでの時間", pt: "Suspender após", zh: "在此时间后进入睡眠", es: "Suspender después de", de: "Energiesparmodus nach", fr: "Mise en veille après", tr: "Şu süre sonra uykuya geç", tw: "進入睡眠時間", ko: "절전 모드 전환").into(), sleep_text, Op::Sleep),
            head(t!("Хранилище", "Storage", ja: "ストレージ", pt: "Armazenamento", zh: "存储", es: "Almacenamiento", de: "Speicher", fr: "Stockage", tr: "Depolama", tw: "儲存空間")),
            toggle_row(t!("Контроль памяти (автоочистка)", "Storage Sense (auto cleanup)", ja: "ストレージ センサー (自動クリーンアップ)", pt: "Sensor de Armazenamento (limpeza automática)", zh: "存储感知（自动清理）", es: "Sensor de almacenamiento (limpieza automática)", de: "Speicheroptimierung (automatische Bereinigung)", fr: "Storage Sense (nettoyage automatique)", tr: "Akıllı Depolama (otomatik temizlik)", tw: "儲存空間感知器（自動清理）"), STORAGE_SENSE, "01", 1, 0),
        ],
        power::drives().into_iter().map(|(l, free, total)| Row::Info(tf!("Диск {}:", "Drive {}:", ja: "ドライブ {}:", pt: "Unidade {}:", zh: "驱动器 {}:", es: "Unidad {}:", de: "Laufwerk {}:", fr: "Lecteur {} :", tr: "Sürücü {}:", tw: "磁碟機 {}:", l), tf!("{} свободно из {}", "{} free of {}", ja: "{} 空き / {}", pt: "{} livres de {}", zh: "{} 可用，共 {}", es: "{} libres de {}", de: "{} frei von {}", fr: "{} libres sur {}", tr: "{} boş / {} toplam", tw: "可用 {}，共 {}", power::size(free), power::size(total)))).collect(),
        vec![
            head(t!("Очистка диска", "Disk cleanup", ja: "ディスク クリーンアップ", pt: "Limpeza de disco", zh: "磁盘清理", es: "Limpieza de disco", de: "Datenträgerbereinigung", fr: "Nettoyage de disque", tr: "Disk temizleme", tw: "磁碟清理")),
            Row::Item(t!("Временные файлы (старше суток)", "Temporary files (older than a day)", ja: "一時ファイル (1 日以上前)", pt: "Arquivos temporários (com mais de um dia)", zh: "临时文件（超过一天）", es: "Archivos temporales (de más de un día)", de: "Temporäre Dateien (älter als ein Tag)", fr: "Fichiers temporaires (de plus d’un jour)", tr: "Geçici dosyalar (bir günden eski)", tw: "暫存檔案（超過一天）").into(), ext::temp_text(), Cmd::CleanTemp),
            Row::Item(t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站", es: "Papelera de reciclaje", de: "Papierkorb", fr: "Corbeille", tr: "Geri Dönüşüm Kutusu", tw: "資源回收筒", ko: "휴지통").into(), if bin == 0 { t!("пуста", "empty", ja: "空", pt: "vazia", zh: "空", es: "vacía", de: "leer", fr: "vide", tr: "boş", tw: "空白").into() } else { power::size(bin) }, Cmd::EmptyBin),
        ],
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn bt_rows() -> Vec<Row> {
    let s = bt::state();
    let head = |x: &str| Row::Header(x.into());
    let label = if s.bt.is_some() { "Bluetooth".into() } else { t!("Bluetooth: адаптера нет", "Bluetooth: no adapter", ja: "Bluetooth: アダプターなし", pt: "Bluetooth: sem adaptador", zh: "蓝牙：没有适配器", es: "Bluetooth: no hay adaptador", de: "Bluetooth: kein Adapter", fr: "Bluetooth : aucun adaptateur", tr: "Bluetooth: bağdaştırıcı yok", tw: "藍牙：找不到介面卡").into() };
    let mut rows = vec![head("Bluetooth"), Row::Switch(label, bt_on, Op::Bt), Row::Switch(t!("Режим «в самолёте»", "Airplane mode", ja: "機内モード", pt: "Modo avião", zh: "飞行模式", es: "Modo avión", de: "Flugzeugmodus", fr: "Mode avion", tr: "Uçak modu", tw: "飛航模式").into(), air_on, Op::Air)];
    if s.bt == Some(true) {
        rows.push(head(t!("Сопряжённые устройства", "Paired devices", ja: "ペアリング済みデバイス", pt: "Dispositivos pareados", zh: "已配对设备", es: "Dispositivos emparejados", de: "Gekoppelte Geräte", fr: "Appareils associés", tr: "Eşleştirilmiş aygıtlar", tw: "已配對裝置")));
        if s.paired.is_empty() {
            rows.push(Row::Info(t!("Устройства", "Devices", ja: "デバイス", pt: "Dispositivos", zh: "设备", es: "Dispositivos", de: "Geräte", fr: "Appareils", tr: "Aygıtlar", tw: "裝置").into(), t!("нет", "none", ja: "なし", pt: "nenhum", zh: "无", es: "ninguno", de: "keine", fr: "aucun", tr: "yok", tw: "無").into()));
        }
        for d in &s.paired {
            let st = if d.connected { t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接", es: "Conectado", de: "Verbunden", fr: "Connecté", tr: "Bağlı", tw: "已連線") } else { t!("Сопряжено", "Paired", ja: "ペアリング済み", pt: "Pareado", zh: "已配对", es: "Emparejado", de: "Gekoppelt", fr: "Associé", tr: "Eşleştirildi", tw: "已配對") };
            rows.push(Row::Item(d.name.clone(), st.into(), Cmd::BtUnpair(d.id.clone())));
        }
        rows.push(head(t!("Устройства поблизости", "Nearby devices", ja: "近くのデバイス", pt: "Dispositivos próximos", zh: "附近的设备", es: "Dispositivos cercanos", de: "Geräte in der Nähe", fr: "Appareils à proximité", tr: "Yakındaki aygıtlar", tw: "附近的裝置")));
        rows.push(Row::Item(t!("Найти устройства", "Find devices", ja: "デバイスを検索", pt: "Procurar dispositivos", zh: "查找设备", es: "Buscar dispositivos", de: "Geräte suchen", fr: "Rechercher des appareils", tr: "Aygıtları bul", tw: "尋找裝置").into(), if s.scanning { t!("поиск…", "searching…", ja: "検索中…", pt: "procurando…", zh: "正在搜索…", es: "buscando…", de: "Suche läuft …", fr: "recherche…", tr: "aranıyor…", tw: "正在搜尋…").into() } else { String::new() }, Cmd::BtScan));
        for d in s.nearby.iter().filter(|d| !s.paired.iter().any(|p| p.id == d.id)) {
            rows.push(Row::Item(d.name.clone(), t!("Сопрячь", "Pair", ja: "ペアリング", pt: "Parear", zh: "配对", es: "Emparejar", de: "Koppeln", fr: "Associer", tr: "Eşleştir", tw: "配對").into(), Cmd::BtPair(d.id.clone())));
        }
        // Explorer's tray icon for this is gone without Explorer (#341)
        rows.push(head(t!("Передача файлов", "File transfer", ja: "ファイル転送", pt: "Transferência de arquivos", zh: "文件传输", es: "Transferencia de archivos", de: "Dateiübertragung", fr: "Transfert de fichiers", tr: "Dosya aktarımı", tw: "檔案傳輸")));
        rows.push(Row::Item(t!("Отправить файлы", "Send files", ja: "ファイルを送信", pt: "Enviar arquivos", zh: "发送文件", es: "Enviar archivos", de: "Dateien senden", fr: "Envoyer des fichiers", tr: "Dosya gönder", tw: "傳送檔案").into(), String::new(), Cmd::BtFiles("-send")));
        rows.push(Row::Item(t!("Получить файлы", "Receive files", ja: "ファイルを受信", pt: "Receber arquivos", zh: "接收文件", es: "Recibir archivos", de: "Dateien empfangen", fr: "Recevoir des fichiers", tr: "Dosya al", tw: "接收檔案").into(), String::new(), Cmd::BtFiles("-receive")));
    }
    rows
}

static BY_DATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Version, size and install date, whatever of them the program registered (#357).
fn app_info(a: &ext::App) -> String {
    let size = if a.kb == 0 { String::new() } else { format!("{:.1} MB", a.kb as f64 / 1024.0) };
    let d = &a.date;
    let date = if d.len() == 8 && d.bytes().all(|c| c.is_ascii_digit()) { format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..]) } else { String::new() };
    [a.version.clone(), size, date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn apps_rows(list: &[ext::App]) -> Vec<Row> {
    let mut rows = vec![Row::Header(tf!("Установленные программы: {}", "Installed programs: {}", ja: "インストール済みのプログラム: {}", pt: "Programas instalados: {}", zh: "已安装程序：{}", es: "Programas instalados: {}", de: "Installierte Programme: {}", fr: "Programmes installés : {}", tr: "Kurulu programlar: {}", tw: "已安裝程式：{}", list.len()))];
    let by_date = BY_DATE.load(std::sync::atomic::Ordering::Relaxed);
    let order = if by_date { t!("по дате установки", "install date", ja: "インストール日", pt: "data de instalação", zh: "安装日期", es: "fecha de instalación", de: "nach Installationsdatum", fr: "date d’installation", tr: "kurulum tarihi", tw: "安裝日期") } else { t!("по имени", "name", ja: "名前", pt: "nome", zh: "名称", es: "nombre", de: "nach Name", fr: "nom", tr: "ad", tw: "名稱") };
    rows.push(Row::Item(t!("Сортировка", "Sort by", ja: "並べ替え", pt: "Classificar por", zh: "排序方式", es: "Ordenar por", de: "Sortieren nach", fr: "Trier par", tr: "Sırala", tw: "排序方式").into(), order.into(), Cmd::AppsSort));
    let mut list: Vec<&ext::App> = list.iter().collect();
    if by_date {
        list.sort_by(|a, b| b.date.cmp(&a.date)); // newest first, undated last
    }
    rows.extend(list.into_iter().take(400).map(|a| Row::Item(a.name.clone(), app_info(a), Cmd::Uninstall(a.uninstall.clone()))));
    rows
}

fn wu_rows() -> Vec<Row> {
    let s = wu::state();
    let found = s.found.clone().unwrap_or_default();
    let status = match (&s.busy, &s.found) {
        (Some(b), _) => b.clone(),
        (_, None) => t!("Ещё не проверялось", "Not checked yet", ja: "まだ確認していません", pt: "Ainda não verificado", zh: "尚未检查", es: "Aún sin comprobar", de: "Noch nicht geprüft", fr: "Pas encore vérifié", tr: "Henüz kontrol edilmedi", tw: "尚未檢查").into(),
        (_, Some(_)) if wu::available(&found) == 0 => t!("Всё установлено", "Up to date", ja: "最新の状態です", pt: "Atualizado", zh: "已是最新", es: "Al día", de: "Auf dem neuesten Stand", fr: "À jour", tr: "Güncel", tw: "已是最新狀態").into(),
        (_, Some(_)) => tf!("Доступно обновлений: {}", "Updates available: {}", ja: "利用可能な更新プログラム: {}", pt: "Atualizações disponíveis: {}", zh: "可用更新：{}", es: "Actualizaciones disponibles: {}", de: "Verfügbare Updates: {}", fr: "Mises à jour disponibles : {}", tr: "Mevcut güncellemeler: {}", tw: "有可用更新：{}", wu::available(&found)),
    };
    let mut rows = vec![Row::Header(t!("Центр обновления Windows", "Windows Update", ja: "Windows Update", pt: "Windows Update", zh: "Windows 更新").into()), Row::Info(t!("Состояние", "Status", ja: "状態", pt: "Status", zh: "状态", es: "Estado", fr: "État", tr: "Durum", tw: "狀態").into(), status)];
    if !s.note.is_empty() {
        rows.push(Row::Info(t!("Результат", "Result", ja: "結果", pt: "Resultado", zh: "结果", es: "Resultado", de: "Ergebnis", fr: "Résultat", tr: "Sonuç", tw: "結果").into(), s.note.clone()));
    }
    for f in found.iter().filter(|f| !f.optional).take(30) {
        rows.push(Row::Info(t!("Обновление", "Update", ja: "更新", pt: "Atualizar", zh: "更新", es: "Actualizar", fr: "Mettre à jour", tr: "Güncelle", tw: "更新").into(), f.title.clone()));
    }
    let idle = s.busy.is_none();
    if idle {
        rows.push(Row::Item(t!("Проверить наличие обновлений", "Check for updates", ja: "更新プログラムのチェック", pt: "Verificar atualizações", zh: "检查更新", es: "Buscar actualizaciones", de: "Nach Updates suchen", fr: "Rechercher des mises à jour", tr: "Güncellemeleri denetle", tw: "檢查更新").into(), String::new(), Cmd::Check));
        if wu::available(&found) > 0 {
            rows.push(Row::Item(t!("Скачать и установить", "Download and install", ja: "ダウンロードしてインストール", pt: "Baixar e instalar", zh: "下载并安装", es: "Descargar e instalar", de: "Herunterladen und installieren", fr: "Télécharger et installer", tr: "İndir ve yükle", tw: "下載並安裝").into(), t!("нужны права администратора", "needs administrator rights", ja: "管理者権限が必要です", pt: "requer direitos de administrador", zh: "需要管理员权限", es: "necesita permisos de administrador", de: "erfordert Administratorrechte", fr: "droits d’administrateur requis", tr: "yönetici izni gerekiyor", tw: "需要系統管理員權限").into(), Cmd::Install));
        }
    }
    // the optional ones, as the Settings app's "Optional updates": nothing is picked until the user picks it
    let group = |driver: bool| found.iter().filter(move |f| f.optional && f.driver == driver);
    for (driver, name) in [(true, t!("Обновления драйверов", "Driver updates", ja: "ドライバー更新プログラム", pt: "Atualizações de driver", zh: "驱动程序更新")), (false, t!("Другие обновления", "Other updates", ja: "その他の更新プログラム", pt: "Outras atualizações", zh: "其他更新"))] {
        let n = group(driver).count();
        if n > 0 {
            rows.push(Row::Header(format!("{name} ({n})")));
            rows.extend(group(driver).take(30).map(|f| Row::Optional(f.id.clone(), f.title.clone(), s.picked.contains(&f.id))));
        }
    }
    if idle && found.iter().any(|f| f.optional) {
        let picked = s.picked.len();
        let label = t!("Установить выбранные", "Install selected", ja: "選択した項目をインストール", pt: "Instalar selecionadas", zh: "安装所选更新");
        rows.push(if picked == 0 {
            Row::Info(label.into(), t!("отметьте нужные обновления", "select the updates you want", ja: "インストールする更新プログラムを選択してください", pt: "selecione as atualizações desejadas", zh: "选择要安装的更新").into())
        } else {
            Row::Item(label.into(), tf!("выбрано: {}", "selected: {}", ja: "選択: {}", pt: "selecionadas: {}", zh: "已选择：{}", picked), Cmd::InstallPicked)
        });
    }
    rows
}

fn menu_rows() -> Vec<Row> {
    let list = menu::entries();
    let mut rows = vec![
        Row::Header(t!("Пункты программ в меню правой кнопки", "What programs add to the right-click menu", ja: "プログラムが右クリック メニューに追加する項目", pt: "O que os programas adicionam ao menu do botão direito", zh: "程序添加到右键菜单的项目", es: "Lo que los programas añaden al menú contextual", de: "Was Programme zum Rechtsklick-Menü hinzufügen", fr: "Quels programmes ajoutent des éléments au menu contextuel", tr: "Programların sağ tık menüsüne ekledikleri", tw: "程式新增至右鍵選單的項目").into()),
        Row::Info(t!("Когда подействует", "Takes effect", ja: "反映されるタイミング", pt: "Quando vale", zh: "生效时间", es: "Se aplica", de: "Wirksam", fr: "Prise en compte", tr: "Şu zaman uygulanır", tw: "生效時機").into(), t!("после перезапуска проводника или входа", "after the file manager restarts or you sign in again", ja: "ファイル マネージャーの再起動か再サインイン後", pt: "após reiniciar o gerenciador de arquivos ou entrar de novo", zh: "重启文件管理器或重新登录后", es: "cuando se reinicia el administrador de archivos o vuelves a iniciar sesión", de: "nach einem Neustart des Dateimanagers oder erneuter Anmeldung", fr: "après le redémarrage du gestionnaire de fichiers ou une nouvelle ouverture de session", tr: "dosya yöneticisi yeniden başlayınca veya tekrar oturum açınca", tw: "重新啟動檔案管理器或重新登入後").into()),
    ];
    rows.extend(list.into_iter().map(Row::Menu));
    rows
}

/// The rows of the pages that change by themselves; the others are built once.
fn dynamic(page: usize, apps: &mut Option<Vec<ext::App>>) -> Option<Vec<Row>> {
    match page {
        0 => Some(display_rows()),
        1 => Some(sound_rows()),
        2 => Some(power_rows()),
        NET_PAGE => Some(network_rows()),
        BT_PAGE => Some(bt_rows()),
        APPS_PAGE => Some(apps_rows(apps.get_or_insert_with(ext::programs))),
        WU_PAGE => Some(wu_rows()),
        MENU_PAGE => Some(menu_rows()),
        _ => None,
    }
}

fn pages() -> Vec<Page> {
    let reg = |n| sys::string(HKEY_LOCAL_MACHINE, NT, n).unwrap_or_default();
    let build: u32 = reg("CurrentBuild").parse().unwrap_or(0);
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    let ram = if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 { gb(mem.ullTotalPhys) } else { "?".into() };
    let head = |s: &str| Row::Header(s.into());
    vec![
        Page { title: t!("Экран", "Display", ja: "ディスプレイ", pt: "Tela", zh: "显示器", es: "Pantalla", de: "Bildschirm", fr: "Écran", tr: "Ekran", tw: "顯示器", ko: "디스플레이").into(), rows: display_rows() },
        Page { title: t!("Звук", "Sound", ja: "サウンド", pt: "Som", zh: "声音", es: "Sonido", fr: "Son", tr: "Ses", tw: "音效", ko: "소리").into(), rows: sound_rows() },
        Page { title: t!("Питание и диски", "Power & storage", ja: "電源とストレージ", pt: "Energia e armazenamento", zh: "电源和存储", es: "Energía y almacenamiento", de: "Energie und Speicher", fr: "Alimentation et stockage", tr: "Güç ve depolama", tw: "電源與儲存空間", ko: "전원 및 저장소").into(), rows: power_rows() },
        Page { title: t!("Сеть", "Network", ja: "ネットワーク", pt: "Rede", zh: "网络", es: "Red", de: "Netzwerk", fr: "Réseau", tr: "Ağ", tw: "網路", ko: "네트워크").into(), rows: network_rows() },
        Page { title: "Bluetooth".into(), rows: bt_rows() },
        Page { title: t!("Приложения", "Apps", ja: "アプリ", pt: "Apps", zh: "应用", es: "Aplicaciones", fr: "Applications", tr: "Uygulamalar", tw: "應用程式", ko: "앱").into(), rows: vec![] }, // read when the page opens
        Page { title: t!("Центр обновления", "Windows Update", ja: "Windows Update", pt: "Windows Update", zh: "Windows 更新", ko: "Windows 업데이트").into(), rows: wu_rows() },
        Page {
            title: t!("Персонализация", "Personalization", ja: "個人用設定", pt: "Personalização", zh: "个性化", es: "Personalización", de: "Personalisierung", fr: "Personnalisation", tr: "Kişiselleştirme", tw: "個人化", ko: "개인 설정").into(),
            rows: vec![
                Row::Cycle(t!("Язык интерфейса", "Interface language", ja: "表示言語", pt: "Idioma da interface", zh: "界面语言", es: "Idioma de la interfaz", de: "Sprache der Oberfläche", fr: "Langue de l’interface", tr: "Arayüz dili", tw: "介面語言", ko: "인터페이스 언어").into(), lang_text, Op::UiLang),
                head(t!("Фон рабочего стола", "Desktop background", ja: "デスクトップの背景", pt: "Plano de fundo", zh: "桌面背景", es: "Fondo de escritorio", de: "Desktophintergrund", fr: "Arrière-plan du bureau", tr: "Masaüstü arka planı", tw: "桌面背景", ko: "바탕 화면 배경")),
                Row::Item(t!("Выбрать картинку…", "Choose a picture…", ja: "画像を選択…", pt: "Escolher imagem…", zh: "选择图片…", es: "Elegir una imagen…", de: "Bild auswählen …", fr: "Choisir une image…", tr: "Bir resim seç…", tw: "選擇圖片…", ko: "사진 선택…").into(), sys::wallpaper_name(), Cmd::Wallpaper),
                head(t!("Оформление", "Appearance", ja: "外観", pt: "Aparência", zh: "外观", es: "Apariencia", de: "Darstellung", fr: "Apparence", tr: "Görünüm", tw: "外觀", ko: "모양")),
                toggle_row(t!("Тёмная тема для приложений", "Dark theme for apps", ja: "アプリのダーク テーマ", pt: "Tema escuro para apps", zh: "应用深色主题", es: "Tema oscuro para las aplicaciones", de: "Dunkles Design für Apps", fr: "Thème sombre pour les applications", tr: "Uygulamalar için koyu tema", tw: "應用程式深色主題", ko: "앱에 어두운 테마 사용"), PERSONALIZE, "AppsUseLightTheme", 0, 1),
                toggle_row(t!("Тёмная тема для системы", "Dark theme for the system", ja: "システムのダーク テーマ", pt: "Tema escuro para o sistema", zh: "系统深色主题", es: "Tema oscuro para el sistema", de: "Dunkles Design für das System", fr: "Thème sombre pour le système", tr: "Sistem için koyu tema", tw: "系統深色主題", ko: "시스템에 어두운 테마 사용"), PERSONALIZE, "SystemUsesLightTheme", 0, 1),
                toggle_row(t!("Эффекты прозрачности", "Transparency effects", ja: "透明効果", pt: "Efeitos de transparência", zh: "透明效果", es: "Efectos de transparencia", de: "Transparenzeffekte", fr: "Effets de transparence", tr: "Saydamlık efektleri", tw: "透明效果", ko: "투명 효과"), PERSONALIZE, "EnableTransparency", 1, 1),
                toggle_row(t!("Акцентный цвет на заголовках окон", "Accent color on title bars", ja: "タイトル バーにアクセント カラーを表示", pt: "Cor de destaque nas barras de título", zh: "标题栏上的强调色", es: "Color de énfasis en las barras de título", de: "Akzentfarbe auf Titelleisten", fr: "Couleur d’accentuation des barres de titre", tr: "Başlık çubuklarında vurgu rengi", tw: "標題列上的輔色"), r"Software\Microsoft\Windows\DWM", "ColorPrevalence", 1, 0),
            ],
        },
        Page { title: t!("Меню правой кнопки", "Right-click menu", ja: "右クリック メニュー", pt: "Menu do botão direito", zh: "右键菜单", es: "Menú contextual", de: "Kontextmenü", fr: "Menu contextuel", tr: "Sağ tık menüsü", tw: "右鍵選單", ko: "마우스 오른쪽 버튼 메뉴").into(), rows: menu_rows() },
        Page {
            title: t!("О системе", "About", ja: "バージョン情報", pt: "Sobre", zh: "关于", es: "Acerca de", de: "Info", fr: "À propos", tr: "Hakkında", tw: "關於", ko: "정보").into(),
            rows: vec![
                head(t!("Устройство", "Device", ja: "デバイス", pt: "Dispositivo", zh: "设备", es: "Dispositivo", de: "Gerät", fr: "Appareil", tr: "Aygıt", tw: "裝置")),
                Row::Info(t!("Имя компьютера", "Computer name", ja: "コンピューター名", pt: "Nome do computador", zh: "计算机名", es: "Nombre del equipo", de: "Computername", fr: "Nom de l’ordinateur", tr: "Bilgisayar adı", tw: "電腦名稱").into(), std::env::var("COMPUTERNAME").unwrap_or_default()),
                Row::Info(t!("Оперативная память", "Memory", ja: "メモリ", pt: "Memória", zh: "内存", es: "Memoria", de: "Arbeitsspeicher", fr: "Mémoire", tr: "Bellek", tw: "記憶體").into(), ram),
                head("Windows"),
                Row::Info(t!("Выпуск", "Edition", ja: "エディション", pt: "Edição", zh: "发行版", es: "Edición", fr: "Édition", tr: "Sürüm", tw: "發行版本").into(), os_name(&reg("ProductName"), build)),
                Row::Info(t!("Версия", "Version", ja: "バージョン", pt: "Versão", zh: "版本", es: "Versión", tr: "Versiyon", tw: "版本").into(), reg("DisplayVersion")),
                Row::Info(t!("Сборка", "Build", ja: "ビルド", pt: "Compilação", zh: "内部版本", es: "Compilación", fr: "Numéro de build", tr: "Derleme", tw: "組建").into(), reg("CurrentBuild")),
                head("WinRust"),
                Row::Info(t!("Версия", "Version", ja: "バージョン", pt: "Versão", zh: "版本", es: "Versión", tr: "Versiyon", tw: "版本").into(), winrust_version()),
                Row::Switch(t!("Автообновление", "Auto-update", ja: "自動更新", pt: "Atualização automática", zh: "自动更新").into(), winrust_autoupdate_on, Op::WinRustAutoUpdate),
            ],
        },
    ]
}

fn winrust_home() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into())).join("WinRust")
}

fn winrust_version() -> String {
    if let Ok(v) = std::fs::read_to_string(winrust_home().join("version.txt")) {
        let v = v.trim();
        if !v.is_empty() {
            return v.to_string();
        }
    }
    if let Some(v) = sys::string(HKEY_LOCAL_MACHINE, WINRUST_ARP, "DisplayVersion") {
        let v = v.trim();
        if !v.is_empty() {
            return if v.starts_with('v') { v.to_string() } else { format!("v{v}") };
        }
    }
    "-".into()
}

fn winrust_autoupdate_on() -> Option<bool> {
    winrust_home().join("WinRust.exe").is_file().then(|| sys::dword(HKEY_LOCAL_MACHINE, WINRUST_ARP, "AutoUpdate") != Some(0))
}

fn set_winrust_autoupdate(on: bool) {
    let exe = winrust_home().join("WinRust.exe");
    if !exe.is_file() {
        return;
    }
    std::thread::spawn(move || {
        use windows_sys::Win32::{
            System::Threading::{INFINITE, WaitForSingleObject},
            UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        };
        let verb = wide("runas");
        let file = wide(&exe.to_string_lossy());
        let args = wide(if on { "autoupdate on" } else { "autoupdate off" });
        let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.lpParameters = args.as_ptr();
        sei.nShow = SW_HIDE;
        if unsafe { ShellExecuteExW(&mut sei) } != 0 && !sei.hProcess.is_null() {
            unsafe {
                WaitForSingleObject(sei.hProcess, INFINITE);
                CloseHandle(sei.hProcess);
            }
        }
        ping();
    });
}

/// `a` -> `b` by `t` (0..1), per channel.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| ((a >> s & 255) as f32 * (1.0 - t) + (b >> s & 255) as f32 * t) as u32;
    ch(0) | ch(8) << 8 | ch(16) << 16
}

/// The colours of the shared WinRust style (the topbar settings window picks it), derived once per paint: quiet surfaces a few
/// percent lighter than the background, hairline separators, one accent.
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
    off: u32,
    square: bool,
}

fn theme() -> Theme {
    let p = winrust_common::style::pal();
    let up = |t: f32| mix(p.bg, p.text, t);
    let card = winrust_common::style::card();
    Theme { bg: p.bg, side: up(0.03), card, sep: up(0.1), hover: mix(card, p.text, 0.045), sel: up(0.1), accent: p.accent, fg: p.text, dim: p.dim, off: up(0.2), square: winrust_common::style::style().square() }
}

use winrust_common::style::rgb;

/// Icon and tile colour of each page, in the order of `pages()` (the coloured squares of macOS' System Settings).
const ICONS: [(&str, u32); 10] = [
    ("\u{E7F4}", rgb(10, 132, 255)),
    ("\u{E767}", rgb(255, 55, 95)),
    ("\u{E7E8}", rgb(48, 209, 88)),
    ("\u{E774}", rgb(50, 173, 230)),
    ("\u{E702}", rgb(0, 122, 255)),
    ("\u{E71D}", rgb(255, 159, 10)),
    ("\u{E895}", rgb(52, 199, 89)),
    ("\u{E771}", rgb(191, 90, 242)),
    ("\u{E8FD}", rgb(255, 159, 10)),
    ("\u{E946}", rgb(142, 142, 147)),
];

/// Fills `r`; `d` is the corner diameter (0 = square corners). Rounded shapes go through GDI+ for smooth edges;
/// a GDI+ graphics per call keeps the order with the GDI text in between and follows the DC's clip.
unsafe fn shape(dc: HDC, r: RECT, color: u32, d: i32) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    unsafe {
        if r.right <= r.left || r.bottom <= r.top {
            return;
        }
        if d <= 0 {
            let b = CreateSolidBrush(color);
            FillRect(dc, &r, b);
            DeleteObject(b as _);
            return;
        }
        let mut g = null_mut();
        if GdipCreateFromHDC(dc, &mut g) != Ok {
            return;
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let d = (d as f32).min(w).min(h);
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        let mut br = null_mut();
        GdipCreateSolidFill(0xFF00_0000 | (color & 255) << 16 | (color >> 8 & 255) << 8 | (color >> 16 & 255), &mut br);
        GdipFillPath(g, br as *mut GpBrush, path);
        GdipDeleteBrush(br as *mut GpBrush);
        GdipDeletePath(path);
        GdipDeleteGraphics(g);
    }
}

unsafe fn text(dc: HDC, font: isize, s: &str, mut r: RECT, color: u32, flags: u32) {
    unsafe {
        SelectObject(dc, font as _);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, color);
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
    }
}

/// Width of one line of `s` in `font` (device px).
unsafe fn text_width(dc: HDC, font: isize, s: &str) -> i32 {
    unsafe {
        SelectObject(dc, font as _);
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        r.right
    }
}

const SIDE: i32 = 248;
const ROW_H: i32 = 52;
const ROWS_TOP: i32 = 84;
const NAV_TOP: i32 = 14;
const NAV_H: i32 = 40;
const COL_MAX: i32 = 760;

/// Left and right edge of the content column (device px): at most `COL_MAX` wide, centred in the space beside the sidebar.
fn col(cw: i32, dpi: i32) -> (i32, i32) {
    let p = |v: i32| v * dpi / 96;
    let avail = cw - p(SIDE);
    let w = (avail - p(64)).min(p(COL_MAX)).max(p(200));
    let l = p(SIDE) + ((avail - w) / 2).max(p(16));
    (l, l + w)
}

/// Left and right end of the volume slider's bar for a client width `cw`.
fn track(cw: i32, dpi: i32) -> (i32, i32) {
    let p = |v: i32| v * dpi / 96;
    let (_, r) = col(cw, dpi);
    (r - p(18 + 220), r - p(18))
}

/// The volume (0..=1) a click or drag at `x` means.
fn slider_value(x: i32, l: i32, r: i32) -> f32 {
    (((x - l) as f32 / (r - l).max(1) as f32).clamp(0.0, 1.0) * 100.0).round() / 100.0
}

/// Desktop pixels <-> device pixels of the arrangement picture.
struct Map {
    s: f32,
    cx: f32,
    cy: f32,
    ox: f32,
    oy: f32,
}

impl Map {
    fn dev(&self, x: i32, y: i32) -> (i32, i32) {
        ((self.ox + (x as f32 - self.cx) * self.s) as i32, (self.oy + (y as f32 - self.cy) * self.s) as i32)
    }
    fn desk(&self, x: i32, y: i32) -> (i32, i32) {
        (((x as f32 - self.ox) / self.s + self.cx) as i32, ((y as f32 - self.oy) / self.s + self.cy) as i32)
    }
}

/// Fits the displays into `bx`, with room around them to drag a display to the other side.
fn arr_map(mons: &[display::Mon], bx: RECT) -> Map {
    let l = mons.iter().map(|m| m.x).min().unwrap_or(0);
    let t = mons.iter().map(|m| m.y).min().unwrap_or(0);
    let r = mons.iter().map(|m| m.x + m.w).max().unwrap_or(1);
    let b = mons.iter().map(|m| m.y + m.h).max().unwrap_or(1);
    let (w, h) = (((r - l) as f32 * 1.8).max(1.0), ((b - t) as f32 * 1.8).max(1.0));
    let s = ((bx.right - bx.left) as f32 / w).min((bx.bottom - bx.top) as f32 / h).max(0.0001);
    Map { s, cx: (l + r) as f32 / 2.0, cy: (t + b) as f32 / 2.0, ox: (bx.left + bx.right) as f32 / 2.0, oy: (bx.top + bx.bottom) as f32 / 2.0 }
}

/// The picture's rectangle on screen (device px), from the page's first arrangement slot.
fn arr_box(a: &App, cw: i32) -> Option<RECT> {
    let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
    let i = a.pages.get(a.page)?.rows.iter().position(|r| matches!(r, Row::Arrange(0)))?;
    let (cl, cr) = col(cw, a.dpi);
    let top = p(ROWS_TOP + ROW_H * i as i32 - a.scroll);
    Some(RECT { left: cl + p(16), top: top + p(10), right: cr - p(16), bottom: top + p(ROW_H * 4) - p(10) })
}

/// The most the rows of `rows` rows can be scrolled in a client area `ch` px high (logical px).
fn max_scroll(rows: usize, ch: i32) -> i32 {
    (ROWS_TOP + ROW_H * rows as i32 + 24 - ch).max(0)
}

/// Paints the title bar and border in the style's colours (Windows 11; older Windows ignores the calls and keeps its own).
unsafe fn frame(hwnd: HWND) {
    let t = theme();
    let set = |attr: u32, v: u32| unsafe { windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, attr, &v as *const u32 as _, 4) };
    set(20, !winrust_common::style::style().light() as u32); // dark caption buttons, except on the light style
    set(35, t.side); // caption colour: one surface with the sidebar
    set(36, t.fg); // caption text
    set(34, t.sep); // border
    set(33, if t.square { 1 } else { 2 }); // corners: square / round
}

/// (Re)creates the fonts when the style's face (Segoe UI Variable / Consolas) differs from the one in use.
/// 0 body, 1 page title, 2 icons, 3 small text, 4 section headers, 5 small icons.
fn refresh_fonts() {
    let mono = winrust_common::style::style().mono();
    APP.with_borrow_mut(|a| {
        if a.fonts[0] != 0 && a.mono == mono {
            return;
        }
        let font = |h: f32, w: i32, face: &str| unsafe { CreateFontW(-((h * a.dpi as f32 / 96.0).round() as i32), 0, 0, 0, w, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr()) as isize };
        let (face, icons) = (winrust_common::style::ui_face(), winrust_common::style::icon_face());
        let new = [font(14.5, 400, face), font(28.0, 600, face), font(16.0, 400, icons), font(12.0, 400, face), font(12.5, 600, face), font(13.0, 400, icons)];
        for f in a.fonts.into_iter().filter(|&f| f != 0) {
            unsafe { DeleteObject(f as _) };
        }
        (a.fonts, a.mono) = (new, mono);
    });
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        refresh_fonts();
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right, rc.bottom);
        let (mem, bmp) = (CreateCompatibleDC(dc), CreateCompatibleBitmap(dc, cw, ch));
        let old = SelectObject(mem, bmp);
        let t = theme();
        APP.with_borrow(|a| {
            let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
            let rd = |v: i32| if t.square { 0 } else { p(v) };
            let inset = |r: RECT, n: i32| RECT { left: r.left + n, top: r.top + n, right: r.right - n, bottom: r.bottom - n };
            let [body, title, icon, small, section, icon_s] = a.fonts;
            // a switch at the right end of `inner`: None is drawn disabled
            let switch = |inner: RECT, r: RECT, on: Option<bool>| {
                let (w, h) = (p(42), p(24));
                let (l, tp) = (inner.right - w, r.top + (r.bottom - r.top - h) / 2);
                let lit = on == Some(true);
                let track = if lit { t.accent } else if on.is_none() { mix(t.card, t.off, 0.5) } else { t.off };
                shape(mem, RECT { left: l, top: tp, right: l + w, bottom: tp + h }, track, rd(h));
                let k = h - p(4);
                let kx = if lit { l + w - k - p(2) } else { l + p(2) };
                shape(mem, RECT { left: kx, top: tp + p(2), right: kx + k, bottom: tp + p(2) + k }, if on.is_none() { mix(t.fg, t.card, 0.5) } else { rgb(255, 255, 255) }, rd(k));
            };
            shape(mem, rc, t.bg, 0);
            // sidebar: one surface with the title bar, a hairline to the content
            winrust_common::style::backdrop(mem, RECT { left: p(SIDE), ..rc }, a.dpi as f32 / 96.0);
            shape(mem, RECT { left: 0, top: 0, right: p(SIDE), bottom: ch }, t.side, 0);
            shape(mem, RECT { left: p(SIDE), top: 0, right: p(SIDE) + 1, bottom: ch }, t.sep, 0);
            for (i, pg) in a.pages.iter().enumerate() {
                let r = RECT { left: p(10), top: p(NAV_TOP + NAV_H * i as i32), right: p(SIDE - 10), bottom: p(NAV_TOP + NAV_H * (i as i32 + 1) - 2) };
                let sel = i == a.page;
                if sel {
                    shape(mem, r, t.sel, rd(8));
                }
                let (glyph, tile) = ICONS.get(i).copied().unwrap_or(("", t.dim));
                let s = p(26);
                let tr = RECT { left: r.left + p(8), top: (r.top + r.bottom - s) / 2, right: r.left + p(8) + s, bottom: (r.top + r.bottom + s) / 2 };
                if t.square {
                    text(mem, icon_s, glyph, tr, if sel { t.accent } else { t.dim }, DT_CENTER);
                } else {
                    shape(mem, tr, tile, p(14));
                    text(mem, icon_s, glyph, tr, rgb(255, 255, 255), DT_CENTER);
                }
                text(mem, body, &pg.title, RECT { left: tr.right + p(12), ..r }, if sel { t.fg } else { mix(t.dim, t.fg, 0.55) }, DT_LEFT);
            }
            let Some(pg) = a.pages.get(a.page) else { return };
            let (cl, cr) = col(cw, a.dpi);
            text(mem, title, &pg.title, RECT { left: cl + p(4), top: p(18), right: cr, bottom: p(70) }, t.fg, DT_LEFT);
            // rows scroll under the title: nothing is drawn above their top edge
            let saved = SaveDC(mem);
            IntersectClipRect(mem, p(SIDE) + 1, p(ROWS_TOP - 8), cw, ch);
            let scroll = a.scroll.min(max_scroll(pg.rows.len(), ch * 96 / a.dpi.max(1)));
            let n = pg.rows.len();
            let is_head = |i: usize| matches!(pg.rows.get(i), Some(Row::Header(_)));
            for (i, row) in pg.rows.iter().enumerate() {
                let y = p(ROWS_TOP + ROW_H * i as i32 - scroll);
                let r = RECT { left: cl, top: y, right: cr, bottom: y + p(ROW_H) };
                if r.bottom < 0 || r.top > ch {
                    continue;
                }
                if let Row::Header(s) = row {
                    text(mem, section, s, RECT { left: cl + p(16), top: r.bottom - p(30), right: cr, bottom: r.bottom - p(8) }, t.dim, DT_LEFT);
                    continue;
                }
                // grouped card: rounded at the top of a group and at its bottom, hairlines between its rows
                let (first, last) = (i == 0 || is_head(i - 1), i + 1 == n || is_head(i + 1));
                // each row paints only its own slot: a rounded half where the group starts or ends, a square half elsewhere
                let (rad, mid) = (rd(12), (r.top + r.bottom) / 2);
                shape(mem, RECT { bottom: mid + 1, ..r }, t.card, if first { rad * 2 } else { 0 });
                shape(mem, RECT { top: mid, ..r }, t.card, if last { rad * 2 } else { 0 });
                if first {
                    shape(mem, RECT { top: r.top + rad, bottom: mid + 1, ..r }, t.card, 0); // squares the bottom corners of the top half
                }
                if last {
                    shape(mem, RECT { top: mid, bottom: r.bottom - rad, ..r }, t.card, 0);
                }
                if !first {
                    shape(mem, RECT { left: r.left + p(16), top: r.top, right: r.right - p(16), bottom: r.top + 1 }, t.sep, 0);
                }
                if a.hover == Some(i) {
                    shape(mem, inset(r, p(4)), t.hover, rd(9) * 2);
                }
                let inner = RECT { left: r.left + p(16), right: r.right - p(16), ..r };
                match row {
                    Row::Header(_) => {}
                    Row::Menu(e) => {
                        text(mem, body, &e.name, RECT { right: inner.right - p(60), ..inner }, t.fg, DT_LEFT);
                        switch(inner, r, Some(e.on));
                    }
                    Row::Optional(_, title, on) => {
                        text(mem, body, title, RECT { right: inner.right - p(60), ..inner }, t.fg, DT_LEFT);
                        switch(inner, r, Some(*on));
                    }
                    Row::Toggle { label, key, name, on_when, default } => {
                        text(mem, body, label, inner, t.fg, DT_LEFT);
                        switch(inner, r, Some(is_on(sys::dword(HKEY_CURRENT_USER, key, name), *on_when, *default)));
                    }
                    Row::Switch(label, value, _) => {
                        let v = value();
                        text(mem, body, label, inner, if v.is_some() { t.fg } else { t.dim }, DT_LEFT);
                        switch(inner, r, v);
                    }
                    Row::Info(label, value) => {
                        // the label keeps what it needs (up to half the row), the value gets the rest
                        let lw = text_width(mem, body, label).min((inner.right - inner.left) / 2);
                        text(mem, body, label, RECT { right: inner.left + lw, ..inner }, t.fg, DT_LEFT);
                        text(mem, body, value, RECT { left: inner.left + lw + p(16), ..inner }, t.dim, DT_RIGHT);
                    }
                    Row::Cycle(label, value, op) => {
                        text(mem, body, label, inner, if matches!(op, Op::Hidden) { t.accent } else { t.fg }, DT_LEFT);
                        let chev = !matches!(op, Op::Nop | Op::Hidden) && (listed(*op) || !matches!(op, Op::Topology));
                        let vr = RECT { right: inner.right - if chev { p(22) } else { 0 }, ..inner };
                        let open = a.pick.as_ref().is_some_and(|pk| pk.row == i);
                        text(mem, body, &value(), vr, if open { t.accent } else { t.dim }, DT_RIGHT);
                        if chev {
                            // a list opens (chevron down, up while open); other rows act on a click
                            let g = if !listed(*op) { "\u{E76C}" } else if open { "\u{E70E}" } else { "\u{E70D}" };
                            text(mem, icon_s, g, inner, if open { t.accent } else { t.dim }, DT_RIGHT);
                        }
                    }
                    Row::Adapter(ad, open) => {
                        let lit = ad.up && ad.internet != Some(false);
                        let glyph = if ad.wifi { "\u{E701}" } else { "\u{E839}" };
                        text(mem, icon, glyph, RECT { right: inner.left + p(22), ..inner }, if lit { t.accent } else { t.dim }, DT_CENTER);
                        let tl = inner.left + p(34);
                        let st = ad.status();
                        let sw = text_width(mem, small, &st);
                        let right = inner.right - p(22) - sw - p(18);
                        text(mem, body, &ad.name, RECT { left: tl, top: r.top + p(7), right, bottom: r.top + p(29) }, t.fg, DT_LEFT);
                        text(mem, small, &ad.summary(), RECT { left: tl, top: r.top + p(27), right, bottom: r.bottom - p(7) }, t.dim, DT_LEFT);
                        let sr = RECT { right: inner.right - p(22), ..inner };
                        text(mem, small, &st, sr, t.dim, DT_RIGHT);
                        let dot = p(7);
                        let (dx, cy) = (sr.right - sw - p(8) - dot, (r.top + r.bottom) / 2);
                        let dc = match (ad.up, ad.internet) {
                            (false, _) => t.off,
                            (_, Some(true)) => winrust_common::style::GOOD,
                            (_, Some(false)) => winrust_common::style::WARN,
                            _ => t.accent,
                        };
                        shape(mem, RECT { left: dx, top: cy - dot / 2, right: dx + dot, bottom: cy - dot / 2 + dot }, dc, rd(dot));
                        text(mem, icon_s, if *open { "\u{E70D}" } else { "\u{E76C}" }, inner, t.dim, DT_RIGHT);
                    }
                    Row::Wifi(nw, note) => {
                        let busy = a.connecting.as_ref().is_some_and(|c| c.0 == nw.ssid);
                        // signal: four rising bars, the lit ones in the text colour (accent when connected)
                        let (bw, gap, bh) = (p(3), p(2), p(14));
                        let (bx, by) = (inner.left + p(2), (r.top + r.bottom + bh) / 2);
                        for k in 0..4 {
                            let h = bh * (k + 1) / 4;
                            let lit = (k as u32) < bars(nw.quality);
                            let c = if !lit { t.off } else if nw.connected { t.accent } else { t.fg };
                            let x = bx + k * (bw + gap);
                            shape(mem, RECT { left: x, top: by - h, right: x + bw, bottom: by }, c, rd(2));
                        }
                        let tl = inner.left + p(34);
                        text(mem, body, &nw.ssid, RECT { left: tl, top: r.top + p(7), right: inner.right - p(52), bottom: r.top + p(29) }, t.fg, DT_LEFT);
                        let sub = if busy { t!("Подключение…", "Connecting…", ja: "接続中…", pt: "Conectando…", zh: "正在连接…", es: "Conectando…", de: "Verbindung wird hergestellt …", fr: "Connexion…", tr: "Bağlanıyor…", tw: "正在連線…").into() } else { note.clone() };
                        text(mem, small, &sub, RECT { left: tl, top: r.top + p(27), right: inner.right - p(52), bottom: r.bottom - p(7) }, if busy || nw.connected { t.accent } else { t.dim }, DT_LEFT);
                        if nw.connected {
                            text(mem, icon_s, "\u{E73E}", inner, t.accent, DT_RIGHT);
                        } else if nw.sec.is_none_or(|s| s.needs_key()) && nw.profile.is_none() {
                            text(mem, icon_s, "\u{E72E}", inner, t.dim, DT_RIGHT);
                        }
                    }
                    Row::Item(label, value, cmd) => {
                        let armed = a.armed.as_deref() == Some(label.as_str());
                        let lw = text_width(mem, body, label).min((inner.right - inner.left) * 3 / 5);
                        text(mem, body, label, RECT { right: inner.left + lw, ..inner }, if armed { winrust_common::style::BAD } else { t.fg }, DT_LEFT);
                        let value = if armed { t!("Нажмите ещё раз", "Click again", ja: "もう一度クリック", pt: "Clique de novo", zh: "再次点击", es: "Haz clic de nuevo", de: "Erneut klicken", fr: "Cliquez à nouveau", tr: "Tekrar tıkla", tw: "再按一下").to_string() } else { value.clone() };
                        let ink = if armed { winrust_common::style::BAD } else if matches!(cmd, Cmd::Vpn(v) if v.on) || matches!(cmd, Cmd::Url(_)) || value == t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接", es: "Conectado", de: "Verbunden", fr: "Connecté", tr: "Bağlı", tw: "已連線") { t.accent } else { t.dim };
                        text(mem, body, &value, RECT { left: inner.left + lw + p(16), right: inner.right - p(22), ..inner }, ink, DT_RIGHT);
                        text(mem, icon_s, "\u{E76C}", inner, t.dim, DT_RIGHT);
                    }
                    Row::Arrange(k) => {
                        // the whole picture is drawn in every slot, clipped to it: scrolling shows the right part of it
                        let top = r.top - p(ROW_H * *k as i32);
                        let bx = RECT { left: r.left + p(16), top: top + p(10), right: r.right - p(16), bottom: top + p(ROW_H * 4) - p(10) };
                        let sv = SaveDC(mem);
                        IntersectClipRect(mem, r.left, r.top, r.right, r.bottom);
                        shape(mem, RECT { left: r.left, top, right: r.right, bottom: top + p(ROW_H * 4) }, t.card, 0);
                        let map = arr_map(&a.layout, bx);
                        let sel = display::selected_index();
                        for (j, m) in a.layout.iter().enumerate() {
                            let (x, y) = match &a.arr {
                                Some(d) if d.idx == j => d.cur,
                                _ => (m.x, m.y),
                            };
                            let (x0, y0) = map.dev(x, y);
                            let (x1, y1) = map.dev(x + m.w, y + m.h);
                            let mr = RECT { left: x0, top: y0, right: x1, bottom: y1 };
                            let dragging = a.arr.as_ref().is_some_and(|d| d.idx == j);
                            shape(mem, mr, if j == sel { t.accent } else { t.off }, rd(6));
                            shape(mem, inset(mr, p(2)), if j == sel { mix(t.accent, t.bg, if dragging { 0.0 } else { 0.25 }) } else { mix(t.card, t.fg, 0.1) }, rd(5));
                            text(mem, title, &(j + 1).to_string(), mr, if j == sel { rgb(255, 255, 255) } else { t.fg }, DT_CENTER);
                            if m.primary {
                                shape(mem, RECT { left: x0 + (x1 - x0) / 2 - p(14), top: y1 - p(10), right: x0 + (x1 - x0) / 2 + p(14), bottom: y1 - p(6) }, if j == sel { rgb(255, 255, 255) } else { t.dim }, rd(4));
                            }
                        }
                        RestoreDC(mem, sv);
                    }
                    Row::Slider(label, src) => {
                        text(mem, body, label, inner, t.fg, DT_LEFT);
                        let (l, rt) = track(cw, a.dpi);
                        let v = audio::volume(*src);
                        let (cy, h) = ((r.top + r.bottom) / 2, p(4));
                        shape(mem, RECT { left: l, top: cy - h / 2, right: rt, bottom: cy + h / 2 }, t.off, rd(h));
                        let x = l + ((rt - l) as f32 * v.unwrap_or(0.0)) as i32;
                        shape(mem, RECT { left: l, top: cy - h / 2, right: x, bottom: cy + h / 2 }, t.accent, rd(h));
                        if v.is_some() {
                            shape(mem, RECT { left: x - p(11), top: cy - p(11), right: x + p(11), bottom: cy + p(11) }, t.sep, rd(22));
                            shape(mem, RECT { left: x - p(10), top: cy - p(10), right: x + p(10), bottom: cy + p(10) }, rgb(255, 255, 255), rd(20));
                        }
                        let pct = v.map_or("—".into(), |v| format!("{}%", (v * 100.0).round() as u32));
                        text(mem, body, &pct, RECT { right: l - p(16), ..inner }, t.dim, DT_RIGHT);
                    }
                }
            }
            RestoreDC(mem, saved);
            // the floating bar at the bottom: a display change to confirm, a prompt, or a Wi-Fi message
            let (r, e) = bar(cw, ch, a.dpi);
            let rad = rd(14) * 2;
            if a.pending > 0 {
                shape(mem, r, t.accent, rad);
                let msg = tf!("Оставить этот режим? Enter: оставить, Esc или {} с: вернуть", "Keep this mode? Enter keeps it, Esc or {} s goes back", ja: "このモードを維持しますか? Enter で維持、Esc または {} 秒後に元に戻ります", pt: "Manter este modo? Enter mantém, Esc ou {} s volta ao anterior", zh: "保留此模式？按 Enter 保留，按 Esc 或 {} s 后还原", es: "¿Mantener este modo? Enter lo mantiene; Esc o {} s lo revierten", de: "Diesen Modus beibehalten? Enter behält ihn, Esc oder {} s kehrt zurück", fr: "Conserver ce mode ? Entrée pour le garder, Échap ou {} s pour revenir en arrière", tr: "Bu mod kalsın mı? Enter ile onayla; Esc veya {} sn sonra geri döner", tw: "要保留此模式嗎？按 Enter 保留，按 Esc 或等待 {} 秒後還原", a.pending);
                text(mem, body, &msg, RECT { left: r.left + p(18), right: r.right - p(18), ..r }, rgb(255, 255, 255), DT_LEFT);
            } else if let Some(pr) = &a.prompt {
                shape(mem, r, t.sep, rad);
                shape(mem, inset(r, 1), t.card, rad);
                shape(mem, inset(e, -p(2)), t.accent, rd(8) * 2);
                shape(mem, e, t.bg, rd(6) * 2);
                let ask = match pr {
                    Prompt::HotName => t!("Имя сети точки доступа (до 32 байт)", "Hotspot network name (up to 32 bytes)", ja: "ホットスポットのネットワーク名 (32 バイトまで)", pt: "Nome da rede do hotspot (até 32 bytes)", zh: "热点网络名称（最多 32 字节）", es: "Nombre de red del punto de acceso (hasta 32 bytes)", de: "Netzwerkname des Hotspots (bis zu 32 Byte)", fr: "Nom du réseau du point d’accès (32 octets maximum)", tr: "Erişim noktası ağ adı (en fazla 32 bayt)", tw: "熱點網路名稱（最多 32 位元組）").into(),
                    Prompt::HotPass => t!("Новый пароль точки доступа (8–63 символа, латиница)", "New hotspot password (8–63 ASCII characters)", ja: "ホットスポットの新しいパスワード (ASCII 8 ～ 63 文字)", pt: "Nova senha do hotspot (8–63 caracteres ASCII)", zh: "新的热点密码（8–63 个 ASCII 字符）", es: "Nueva contraseña del punto de acceso (8–63 caracteres ASCII)", de: "Neues Hotspot-Kennwort (8–63 ASCII-Zeichen)", fr: "Nouveau mot de passe du point d’accès (8 à 63 caractères ASCII)", tr: "Yeni erişim noktası parolası (8-63 ASCII karakter)", tw: "新熱點密碼（8–63 個 ASCII 字元）").into(),
                    Prompt::Ssid => t!("Имя скрытой сети", "Hidden network name", ja: "非表示のネットワーク名", pt: "Nome da rede oculta", zh: "隐藏网络名称", es: "Nombre de la red oculta", de: "Name des ausgeblendeten Netzwerks", fr: "Nom du réseau masqué", tr: "Gizli ağ adı", tw: "隱藏網路名稱").into(),
                    Prompt::Proxy(false) => t!("Прокси: адрес:порт (пусто: убрать)", "Proxy: host:port (empty: remove)", ja: "プロキシ: ホスト:ポート (空欄で削除)", pt: "Proxy: host:porta (vazio: remover)", zh: "代理：主机:端口（留空：移除）", es: "Proxy: host:puerto (vacío: quitar)", de: "Proxy: Host:Port (leer: entfernen)", fr: "Proxy : hôte :port (vide : supprimer)", tr: "Proxy: sunucu:port (boş bırak: kaldır)", tw: "Proxy：主機:連接埠（留空：移除）").into(),
                    Prompt::Proxy(true) => t!("Адрес скрипта PAC (пусто: убрать)", "PAC script address (empty: remove)", ja: "PAC スクリプトのアドレス (空欄で削除)", pt: "Endereço do script PAC (vazio: remover)", zh: "PAC 脚本地址（留空：移除）", es: "Dirección del script PAC (vacío: quitar)", de: "Adresse des PAC-Skripts (leer: entfernen)", fr: "Adresse du script PAC (vide : supprimer)", tr: "PAC betiği adresi (boş bırak: kaldır)", tw: "PAC 指令碼位址（留空：移除）").into(),
                    Prompt::EapUser(n) => tf!("Имя пользователя для «{}» (домен\\имя)", "User name for \"{}\" (domain\\name)", ja: "「{}」のユーザー名 (ドメイン\\名前)", pt: "Nome de usuário para \"{}\" (domínio\\nome)", zh: "“{}”的用户名（域\\用户名）", es: "Nombre de usuario para «{}» (dominio\\nombre)", de: "Benutzername für „{}“ (Domäne\\Name)", fr: "Nom d’utilisateur pour « {} » (domain\\name)", tr: "\"{}\" için kullanıcı adı (etki alanı\\ad)", tw: "「{}」的使用者名稱（網域\\名稱）", n.ssid),
                    Prompt::EapPass(n, _) => tf!("Пароль «{}»", "Password for \"{}\"", ja: "「{}」のパスワード", pt: "Senha de \"{}\"", zh: "“{}”的密码", es: "Contraseña para «{}»", de: "Kennwort für „{}“", fr: "Mot de passe pour « {} »", tr: "\"{}\" için parola", tw: "「{}」的密碼", n.ssid),
                    Prompt::Key(n, true) => tf!("Пароль «{}» (пусто: открытая)", "Password for \"{}\" (empty: open)", ja: "「{}」のパスワード (空欄: オープン)", pt: "Senha de \"{}\" (vazio: aberta)", zh: "“{}”的密码（留空：开放网络）", es: "Contraseña para «{}» (vacía: red abierta)", de: "Kennwort für „{}“ (leer: offen)", fr: "Mot de passe pour « {} » (vide : réseau ouvert)", tr: "\"{}\" için parola (boş bırak: açık ağ)", tw: "「{}」的密碼（留空：開放式網路）", n.ssid),
                    Prompt::Key(n, false) => tf!("Пароль «{}»", "Password for \"{}\"", ja: "「{}」のパスワード", pt: "Senha de \"{}\"", zh: "“{}”的密码", es: "Contraseña para «{}»", de: "Kennwort für „{}“", fr: "Mot de passe pour « {} »", tr: "\"{}\" için parola", tw: "「{}」的密碼", n.ssid),
                };
                let label = a.msg.clone().unwrap_or(ask);
                text(mem, body, &label, RECT { left: r.left + p(18), right: e.left - p(14), ..r }, if a.msg.is_some() { winrust_common::style::BAD } else { t.fg }, DT_LEFT);
            } else if let Some(m) = &a.msg {
                shape(mem, r, t.sep, rad);
                shape(mem, inset(r, 1), t.card, rad);
                let dot = p(8);
                let cy = (r.top + r.bottom) / 2;
                shape(mem, RECT { left: r.left + p(18), top: cy - dot / 2, right: r.left + p(18) + dot, bottom: cy + dot / 2 }, if a.connecting.is_some() { t.accent } else { t.dim }, rd(dot));
                text(mem, body, m, RECT { left: r.left + p(36), right: r.right - p(18), ..r }, t.fg, DT_LEFT);
            }
            // the open drop-down list: unfolds away from its row, items fade in, the current value has a check mark
            if let (Some((pr, n, down)), Some(pk)) = (pick_geom(a, cw, ch), a.pick.as_ref()) {
                let k = (pk.t0.elapsed().as_secs_f32() / 0.18).min(1.0);
                let k = k * k * (3.0 - 2.0 * k);
                let hh = ((pr.bottom - pr.top) as f32 * (0.35 + 0.65 * k)) as i32;
                let r = if down { RECT { bottom: pr.top + hh, ..pr } } else { RECT { top: pr.bottom - hh, ..pr } };
                let rad = rd(12) * 2;
                let light = winrust_common::style::style().light();
                shape(mem, RECT { left: r.left - p(2), top: r.top + p(4), right: r.right + p(2), bottom: r.bottom + p(10) }, mix(t.bg, 0, if light { 0.08 } else { 0.35 }), rad + p(8));
                shape(mem, r, t.sep, rad);
                shape(mem, inset(r, 1), t.card, rad);
                let saved = SaveDC(mem);
                IntersectClipRect(mem, r.left, r.top + p(2), r.right, r.bottom - p(2));
                let off = if down { 0 } else { r.top - pr.top }; // unfolding upward: the items ride with the top edge
                for j in 0..n {
                    let idx = pk.top + j;
                    let ir = RECT { left: pr.left + p(6), top: pr.top + off + p(6 + PICK_ROW * j as i32), right: pr.right - p(6), bottom: pr.top + off + p(6 + PICK_ROW * (j as i32 + 1)) };
                    let ink = |c: u32| mix(t.card, c, k);
                    if pk.hover == Some(idx) {
                        shape(mem, ir, ink(t.hover), rd(8) * 2);
                    }
                    let sel = pk.cur == Some(idx);
                    text(mem, body, &pk.items[idx], RECT { left: ir.left + p(12), right: ir.right - p(36), ..ir }, ink(if sel { t.accent } else { t.fg }), DT_LEFT);
                    if sel {
                        text(mem, icon_s, "\u{E73E}", RECT { right: ir.right - p(12), ..ir }, ink(t.accent), DT_RIGHT);
                    }
                }
                // a thin scroll thumb when not everything fits
                let total = pk.items.len();
                if total > n {
                    let (th, tt) = (r.bottom - r.top - p(16), r.top + p(8));
                    let (a0, a1) = (tt + th * pk.top as i32 / total as i32, tt + th * (pk.top + n) as i32 / total as i32);
                    shape(mem, RECT { left: r.right - p(6), top: a0, right: r.right - p(3), bottom: a1 }, mix(t.card, t.dim, 0.6 * k), rd(3) * 2);
                }
                RestoreDC(mem, saved);
            }
        });
        BitBlt(dc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp as _);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

enum Act {
    Menu(String, bool),
    Page(usize),
    Flip(&'static str, &'static str, u32),
    Do(Op),
    Pick(Op, usize), // open the list of values of the row at this index
    Volume(f32, audio::Src),
    Cmd(Cmd),
    Arr(i32, i32),
    Wifi(wifi::Net),
    Adapter(String),
}

/// The row under client y (device px), None above the rows or past the last one.
fn row_at_scrolled(a: &App, y: i32) -> Option<usize> {
    let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
    if y < p(ROWS_TOP - 8) {
        return None;
    }
    let rows = &a.pages.get(a.page)?.rows;
    row_at(y + p(a.scroll), p(ROWS_TOP), p(ROW_H), rows.len())
}

fn click(x: i32, y: i32, cw: i32) -> Option<Act> {
    APP.with_borrow(|a| {
        let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
        if x < p(SIDE) {
            return row_at(y, p(NAV_TOP), p(NAV_H), a.pages.len()).map(Act::Page);
        }
        let rows = &a.pages.get(a.page)?.rows;
        match rows.get(row_at_scrolled(a, y)?)? {
            Row::Cycle(_, _, op) if listed(*op) => Some(Act::Pick(*op, row_at_scrolled(a, y)?)),
            Row::Cycle(_, _, op) => Some(Act::Do(*op)),
            Row::Slider(_, src) => {
                let (l, r) = track(cw, a.dpi);
                (x >= l - p(12) && x <= r + p(12)).then(|| Act::Volume(slider_value(x, l, r), *src))
            }
            Row::Item(_, _, cmd) => Some(Act::Cmd(cmd.clone())),
            Row::Arrange(_) => Some(Act::Arr(x, y)),
            Row::Toggle { key, name, on_when, default, .. } => {
                let on = is_on(sys::dword(HKEY_CURRENT_USER, key, name), *on_when, *default);
                Some(Act::Flip(key, name, if on { 1 - on_when } else { *on_when }))
            }
            Row::Wifi(n, _) => Some(Act::Wifi(n.clone())),
            Row::Menu(e) => Some(Act::Menu(e.clsid.clone(), !e.on)),
            Row::Optional(id, ..) => Some(Act::Cmd(Cmd::PickUpdate(id.clone()))),
            Row::Adapter(ad, _) => Some(Act::Adapter(ad.name.clone())),
            Row::Switch(_, _, op) => Some(Act::Do(*op)),
            Row::Info(..) | Row::Header(_) => None,
        }
    })
}

/// Ends the confirmation of a display change: `keep` saves the mode, otherwise the saved one comes back.
unsafe fn finish_confirm(hwnd: HWND, keep: bool) {
    unsafe {
        KillTimer(hwnd, 1);
        APP.with_borrow_mut(|a| a.pending = 0);
        match (keep, display::current()) {
            (true, Some(m)) => {
                display::apply(m, true);
            }
            _ => display::revert(),
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

/// The rows that act on a click (the others open a list, see `choose`).
unsafe fn display_or_mute(_hwnd: HWND, op: Op) {
    match op {
        Op::Mute => audio::set_mute(false, !audio::muted(false).unwrap_or(false)),
        Op::MicMute => audio::set_mute(true, !audio::muted(true).unwrap_or(false)),
        Op::Primary => drop(display::make_primary()),
        Op::Hdr => {
            if let Some(on) = display::hdr() {
                display::set_hdr(!on);
            }
        }
        Op::Bt => {
            if let Some(on) = bt::state().bt {
                bt::set_bluetooth(!on, ping);
            }
        }
        Op::Air => {
            if let Some(on) = bt::state().air {
                bt::set_airplane(!on, ping);
            }
        }
        Op::Hot => {
            if let Some(on) = hotspot::state().on {
                hotspot::set(!on, ping);
            }
        }
        Op::HotName => unsafe { open_prompt(_hwnd, Prompt::HotName) },
        Op::HotPass => unsafe { open_prompt(_hwnd, Prompt::HotPass) },
        Op::Proxy => unsafe { open_prompt(_hwnd, Prompt::Proxy(false)) },
        Op::Pac => unsafe { open_prompt(_hwnd, Prompt::Proxy(true)) },
        Op::WinRustAutoUpdate => {
            if let Some(on) = winrust_autoupdate_on() {
                set_winrust_autoupdate(!on);
            }
        }
        _ => {}
    }
}

static MAIN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
const WM_NOTE: u32 = 0x8000 + 3; // WM_APP + 3: lParam is a Box<String> for the bottom bar
const WM_REFRESH: u32 = 0x8000 + 4; // WM_APP + 4: a thread finished, read the page again

/// Asks the window (from any thread) to read the page again.
fn ping() {
    unsafe { PostMessageW(MAIN.load(std::sync::atomic::Ordering::Relaxed) as HWND, WM_REFRESH, 0, 0) };
}

/// Shows `s` in the bottom bar and reads the page again (from any thread).
fn note(s: String) {
    let b = Box::into_raw(Box::new(s));
    if unsafe { PostMessageW(MAIN.load(std::sync::atomic::Ordering::Relaxed) as HWND, WM_NOTE, 0, b as isize) } == 0 {
        drop(unsafe { Box::from_raw(b) });
    }
}

/// Reads the rows of the page on screen again (not while a list is open or something is being dragged). The rows are read
/// outside the borrow of the state: the Win32/COM calls that read them can run the window procedure (STA message pumping).
unsafe fn refresh_page(hwnd: HWND) {
    unsafe {
        let (page, busy, mut apps) = APP.with_borrow_mut(|a| (a.page, a.pick.is_some() || a.drag.is_some() || a.arr.is_some(), a.apps.take()));
        let (rows, layout) = if busy { (None, None) } else { (dynamic(page, &mut apps), (page == 0).then(display::layout)) };
        APP.with_borrow_mut(|a| {
            a.apps = apps;
            if let Some(l) = layout {
                a.layout = l;
            }
            if let Some(rows) = rows {
                if let Some(p) = a.pages.get_mut(page) {
                    p.rows = rows;
                }
                a.hover = a.hover.filter(|&i| a.pages.get(a.page).is_some_and(|p| i < p.rows.len()));
            }
        });
        clamp_scroll(hwnd, 0);
        InvalidateRect(hwnd, null(), 0);
    }
}

/// Opens page `i` (the pages that change by themselves are read fresh).
unsafe fn goto(hwnd: HWND, i: usize) {
    unsafe {
        close_prompt(hwnd);
        APP.with_borrow_mut(|a| {
            (a.pick, a.armed) = (None, None);
            (a.page, a.scroll, a.hover) = (i, 0, None);
            if i == APPS_PAGE {
                a.apps = None; // read the programs again
            }
        });
        match i {
            NET_PAGE => {
                wifi::scan();
                hotspot::refresh(ping);
            }
            BT_PAGE => bt::refresh(ping),
            2 => {
                if ext::TEMP_BYTES.load(std::sync::atomic::Ordering::Relaxed) == u64::MAX {
                    ext::measure_temp(ping);
                }
            }
            _ => {}
        }
        refresh_page(hwnd);
    }
}

fn once_more(label: &str) -> bool {
    APP.with_borrow_mut(|a| {
        let again = a.armed.as_deref() == Some(label);
        a.armed = if again { None } else { Some(label.to_string()) };
        again
    })
}

/// What a click on an `Item` row does.
unsafe fn run_cmd(hwnd: HWND, label: &str, cmd: Cmd) {
    unsafe {
        let say = |m: String| APP.with_borrow_mut(|a| a.msg = Some(m));
        match cmd {
            // destructive ones need a second click on the same row
            Cmd::Uninstall(c) => {
                if once_more(label) {
                    say(if ext::uninstall(&c) { tf!("Запущено удаление «{}»", "Uninstalling \"{}\"", ja: "「{}」をアンインストールしています", pt: "Desinstalando \"{}\"", zh: "正在卸载“{}”", es: "Desinstalando «{}»", de: "„{}“ wird deinstalliert", fr: "Désinstallation de « {} »", tr: "\"{}\" kaldırılıyor", tw: "正在解除安裝「{}」", label) } else { tf!("Не удалось запустить удаление «{}»", "Could not start uninstalling \"{}\"", ja: "「{}」のアンインストールを開始できませんでした", pt: "Não foi possível iniciar a desinstalação de \"{}\"", zh: "无法开始卸载“{}”", es: "No se pudo iniciar la desinstalación de «{}»", de: "Deinstallation von „{}“ konnte nicht gestartet werden", fr: "Impossible de démarrer la désinstallation de « {} »", tr: "\"{}\" kaldırma işlemi başlatılamadı", tw: "無法開始解除安裝「{}」", label) });
                }
            }
            Cmd::BtUnpair(id) => {
                if once_more(label) {
                    bt::unpair(id, ping);
                }
            }
            c => {
                APP.with_borrow_mut(|a| a.armed = None);
                match c {
                    Cmd::Vpn(v) => {
                        let name = v.name.clone();
                        if v.on {
                            std::thread::spawn(move || {
                                ext::hang_up(&name);
                                note(tf!("VPN «{}» отключён", "VPN \"{}\" disconnected", ja: "VPN「{}」を切断しました", pt: "VPN \"{}\" desconectada", zh: "VPN“{}”已断开", es: "VPN «{}» desconectada", de: "VPN „{}“ getrennt", fr: "VPN « {} » déconnecté", tr: "VPN \"{}\" bağlantısı kesildi", tw: "VPN「{}」已中斷連線", name));
                            });
                        } else {
                            say(tf!("Подключение к «{}»…", "Connecting to \"{}\"…", ja: "「{}」に接続中…", pt: "Conectando a \"{}\"…", zh: "正在连接“{}”…", es: "Conectando a «{}»…", de: "Verbindung mit „{}“ wird hergestellt …", fr: "Connexion à « {} »…", tr: "\"{}\" ağına bağlanılıyor…", tw: "正在連線至「{}”…", name));
                            std::thread::spawn(move || note(ext::dial(&name, v.pbk.as_deref()).map_or_else(|e| e, |_| tf!("VPN «{}» подключён", "VPN \"{}\" connected", ja: "VPN「{}」に接続しました", pt: "VPN \"{}\" conectada", zh: "VPN“{}”已连接", es: "VPN «{}» conectada", de: "VPN „{}“ verbunden", fr: "VPN « {} » connecté", tr: "VPN \"{}\" bağlandı", tw: "VPN「{}」已連線", name))));
                        }
                    }
                    Cmd::CleanTemp => {
                        say(t!("Очистка…", "Cleaning…", ja: "クリーンアップ中…", pt: "Limpando…", zh: "正在清理…", es: "Limpiando…", de: "Bereinigung läuft …", fr: "Nettoyage…", tr: "Temizleniyor…", tw: "正在清理…").into());
                        ext::clean_temp(note);
                    }
                    Cmd::Wallpaper => {
                        if sys::pick_wallpaper(hwnd).is_ok() {
                            say(t!("Обои изменены", "Wallpaper changed", ja: "壁紙を変更しました", pt: "Plano de fundo alterado", es: "Fondo de pantalla cambiado", de: "Hintergrundbild geändert", fr: "Fond d’écran modifié", tr: "Duvar kâğıdı değiştirildi", tw: "桌布已變更").into());
                        }
                    }
                    Cmd::Url(url) => {
                        use windows_sys::Win32::UI::Shell::ShellExecuteW;
                        let (op, u) = (wide("open"), wide(&url));
                        ShellExecuteW(null_mut(), op.as_ptr(), u.as_ptr(), null(), null(), SW_SHOWNORMAL);
                    }
                    Cmd::EmptyBin => {
                        if ext::empty_bin(hwnd) {
                            say(t!("Корзина очищена", "Recycle Bin emptied", ja: "ごみ箱を空にしました", pt: "Lixeira esvaziada", zh: "回收站已清空", es: "Papelera de reciclaje vaciada", de: "Papierkorb geleert", fr: "Corbeille vidée", tr: "Geri Dönüşüm Kutusu boşaltıldı", tw: "資源回收筒已清空").into());
                        }
                    }
                    Cmd::BtPair(id) => {
                        say(t!("Сопряжение…", "Pairing…", ja: "ペアリング中…", pt: "Pareando…", zh: "正在配对…", es: "Emparejando…", de: "Koppeln …", fr: "Association…", tr: "Eşleştiriliyor…", tw: "正在配對…").into());
                        bt::pair(id, ping);
                    }
                    Cmd::BtScan => {
                        bt::scan(ping);
                        ping();
                    }
                    Cmd::BtFiles(arg) => {
                        if std::process::Command::new("fsquirt.exe").arg(arg).spawn().is_err() {
                            say(t!("Мастер передачи файлов Bluetooth (fsquirt.exe) не найден", "The Bluetooth file transfer wizard (fsquirt.exe) was not found", ja: "Bluetooth ファイル転送ウィザード (fsquirt.exe) が見つかりません", pt: "O assistente de transferência de arquivos Bluetooth (fsquirt.exe) não foi encontrado", zh: "找不到蓝牙文件传输向导（fsquirt.exe）", es: "No se encontró el asistente de transferencia de archivos Bluetooth (fsquirt.exe)", de: "Der Bluetooth-Dateiübertragungs-Assistent (fsquirt.exe) wurde nicht gefunden", fr: "L’assistant de transfert de fichiers Bluetooth (fsquirt.exe) est introuvable", tr: "Bluetooth dosya aktarım sihirbazı (fsquirt.exe) bulunamadı", tw: "找不到藍牙檔案傳輸精靈（fsquirt.exe）").into());
                        }
                    }
                    Cmd::Check => {
                        wu::check(ping);
                        ping();
                    }
                    Cmd::AppsSort => {
                        BY_DATE.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
                        ping();
                    }
                    Cmd::Install | Cmd::InstallPicked => {
                        wu::install(matches!(c, Cmd::InstallPicked), ping);
                        ping();
                    }
                    Cmd::PickUpdate(id) => wu::pick(&id),
                    Cmd::Uninstall(_) | Cmd::BtUnpair(_) => {}
                }
            }
        }
        refresh_page(hwnd);
    }
}

/// Scrolls the rows by `by` logical px, keeping them inside their range (also after a resize).
unsafe fn clamp_scroll(hwnd: HWND, by: i32) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        APP.with_borrow_mut(|a| {
            let n = a.pages.get(a.page).map_or(0, |p| p.rows.len());
            a.scroll = (a.scroll + by).clamp(0, max_scroll(n, rc.bottom * 96 / a.dpi.max(1)));
        });
    }
}

/// The floating bar at the bottom of the content column and, inside it, the text field of a prompt (device px).
fn bar(cw: i32, ch: i32, dpi: i32) -> (RECT, RECT) {
    let p = |v: i32| v * dpi / 96;
    let (cl, cr) = col(cw, dpi);
    let w = (cr - cl).min(p(620));
    let l = cl + (cr - cl - w) / 2;
    let r = RECT { left: l, top: ch - p(78), right: l + w, bottom: ch - p(24) };
    let e = RECT { left: r.left + w * 11 / 20, top: r.top + p(12), right: r.right - p(12), bottom: r.bottom - p(12) };
    (r, e)
}

const WM_EDIT_KEY: u32 = 0x8000 + 2; // WM_APP + 2: Enter or Esc in the prompt's field (wParam = the key)
const EM_LIMITTEXT: u32 = 0xC5;
const EM_SETSEL: u32 = 0xB1;
const EM_SETMARGINS: u32 = 0xD3;
static EDIT_PROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The field's own procedure, which keeps Enter and Esc (a single-line edit only beeps at them) for the window.
unsafe extern "system" fn edit_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_KEYDOWN if wp == VK_RETURN as usize || wp == VK_ESCAPE as usize => {
                PostMessageW(GetParent(h), WM_EDIT_KEY, wp, 0); // posted: the field is destroyed there
                0
            }
            WM_CHAR if wp == 13 || wp == 27 => 0,
            _ => CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(EDIT_PROC.load(std::sync::atomic::Ordering::Relaxed)), h, msg, wp, lp),
        }
    }
}

unsafe fn close_prompt(hwnd: HWND) {
    unsafe {
        let ed = APP.with_borrow_mut(|a| {
            a.prompt = None;
            std::mem::take(&mut a.edit)
        });
        if ed != 0 {
            SetWindowTextW(ed as HWND, wide("").as_ptr());
            DestroyWindow(ed as HWND);
            SetFocus(hwnd);
        }
    }
}

/// Shows the prompt with an empty text field (hidden characters for a password).
unsafe fn open_prompt(hwnd: HWND, pr: Prompt) {
    unsafe {
        close_prompt(hwnd);
        let key = matches!(pr, Prompt::Key(..) | Prompt::EapPass(..) | Prompt::HotPass);
        let limit = match pr {
            Prompt::Ssid => 32,
            Prompt::Proxy(_) => 300,
            Prompt::EapUser(_) => 64,
            Prompt::HotName => 32,
            Prompt::HotPass => 63,
            _ => 128,
        };
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (dpi, font) = APP.with_borrow(|a| (a.dpi, a.fonts[0]));
        let (_, e) = bar(rc.right, rc.bottom, dpi);
        let style = WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32 | if key { ES_PASSWORD as u32 } else { 0 };
        let ed = CreateWindowExW(0, wide("EDIT").as_ptr(), null(), style, e.left, e.top, e.right - e.left, e.bottom - e.top, hwnd, null_mut(), GetModuleHandleW(null()), null());
        if ed.is_null() {
            return;
        }
        SendMessageW(ed, WM_SETFONT, font as usize, 0);
        SendMessageW(ed, EM_LIMITTEXT, limit, 0);
        SendMessageW(ed, EM_SETMARGINS, 3, (6 * dpi / 96 * 0x10001) as isize); // left and right
        EDIT_PROC.store(SetWindowLongPtrW(ed, GWLP_WNDPROC, edit_proc as *const () as isize), std::sync::atomic::Ordering::Relaxed);
        SetFocus(ed);
        APP.with_borrow_mut(|a| (a.prompt, a.edit, a.msg) = (Some(pr), ed as isize, None));
        InvalidateRect(hwnd, null(), 0);
    }
}

/// The field's text; the buffer it passed through is wiped (it may be a password).
unsafe fn edit_text(ed: isize) -> String {
    unsafe {
        let mut buf = vec![0u16; 320];
        let n = GetWindowTextW(ed as HWND, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let s = String::from_utf16_lossy(&buf[..n]);
        buf.fill(0);
        s
    }
}

/// A connection was started: the bottom bar says so until its result comes (or 30 s pass).
unsafe fn start_wait(hwnd: HWND, ssid: String, profile: String, new: bool) {
    unsafe {
        APP.with_borrow_mut(|a| {
            a.msg = Some(tf!("Подключение к «{}»…", "Connecting to \"{}\"…", ja: "「{}」に接続中…", pt: "Conectando a \"{}\"…", zh: "正在连接“{}”…", es: "Conectando a «{}»…", de: "Verbindung mit „{}“ wird hergestellt …", fr: "Connexion à « {} »…", tr: "\"{}\" ağına bağlanılıyor…", tw: "正在連線至「{}”…", ssid));
            a.connecting = Some((ssid, profile, new));
        });
        SetTimer(hwnd, 3, 30_000, None);
    }
}

/// A new network: saves its profile and connects, or shows why not.
unsafe fn add_network(hwnd: HWND, n: &wifi::Net, sec: wifi::Sec, key: &str, hidden: bool) -> bool {
    unsafe {
        match wifi::add_and_connect(&n.ssid, &n.raw, sec, key, hidden, Some(&n.iface)) {
            Ok(p) => {
                close_prompt(hwnd);
                start_wait(hwnd, n.ssid.clone(), p, true);
                true
            }
            Err(e) => {
                APP.with_borrow_mut(|a| a.msg = Some(e));
                false
            }
        }
    }
}

/// Enter in the prompt: the hidden network's name leads to its password; a password saves the network and connects.
unsafe fn submit_prompt(hwnd: HWND) {
    unsafe {
        let ed = APP.with_borrow(|a| a.edit);
        let mut s = edit_text(ed);
        match APP.with_borrow_mut(|a| a.prompt.take()) {
            Some(Prompt::Ssid) if s.trim().is_empty() || s.len() > 32 => {
                APP.with_borrow_mut(|a| (a.prompt, a.msg) = (Some(Prompt::Ssid), Some(t!("Имя сети: от 1 до 32 байт", "Network name: 1 to 32 bytes", ja: "ネットワーク名: 1 ～ 32 バイト", pt: "Nome da rede: de 1 a 32 bytes", zh: "网络名称：1 到 32 字节", es: "Nombre de red: de 1 a 32 bytes", de: "Netzwerkname: 1 bis 32 Byte", fr: "Nom du réseau : 1 à 32 octets", tr: "Ağ adı: 1-32 bayt", tw: "網路名稱：1 至 32 位元組").into())));
            }
            Some(Prompt::Ssid) => {
                let n = wifi::Net { raw: s.as_bytes().to_vec(), ssid: s.clone(), quality: 0, connected: false, profile: None, sec: Some(wifi::Sec::Wpa2 { tkip: false }), eap: None, iface: std::mem::zeroed() };
                open_prompt(hwnd, Prompt::Key(n, true));
            }
            Some(Prompt::Proxy(pac)) => {
                let v = s.trim().to_string();
                if if pac { ext::valid_pac(&v) } else { ext::valid_proxy(&v) } {
                    ext::set_proxy(pac, &v);
                    close_prompt(hwnd);
                    refresh_page(hwnd);
                } else {
                    APP.with_borrow_mut(|a| (a.prompt, a.msg) = (Some(Prompt::Proxy(pac)), Some(t!("Неверный адрес", "Not a valid address", ja: "無効なアドレスです", pt: "Endereço inválido", zh: "地址无效", es: "No es una dirección válida", de: "Keine gültige Adresse", fr: "Adresse non valide", tr: "Geçerli bir adres değil", tw: "位址無效").into())));
                }
            }
            Some(Prompt::HotName) if !hotspot::valid_ssid(&s) => {
                APP.with_borrow_mut(|a| (a.prompt, a.msg) = (Some(Prompt::HotName), Some(t!("Имя сети: от 1 до 32 байт", "Network name: 1 to 32 bytes", ja: "ネットワーク名: 1 ～ 32 バイト", pt: "Nome da rede: de 1 a 32 bytes", zh: "网络名称：1 到 32 字节", es: "Nombre de red: de 1 a 32 bytes", de: "Netzwerkname: 1 bis 32 Byte", fr: "Nom du réseau : 1 à 32 octets", tr: "Ağ adı: 1-32 bayt", tw: "網路名稱：1 至 32 位元組").into())));
            }
            Some(Prompt::HotPass) if !hotspot::valid_pass(&s) => {
                APP.with_borrow_mut(|a| (a.prompt, a.msg) = (Some(Prompt::HotPass), Some(t!("Пароль: от 8 до 63 символов латиницей", "Password: 8 to 63 ASCII characters", ja: "パスワード: ASCII 8 ～ 63 文字", pt: "Senha: de 8 a 63 caracteres ASCII", zh: "密码：8 到 63 个 ASCII 字符", es: "Contraseña: de 8 a 63 caracteres ASCII", de: "Kennwort: 8 bis 63 ASCII-Zeichen", fr: "Mot de passe : 8 à 63 caractères ASCII", tr: "Parola: 8-63 ASCII karakter", tw: "密碼：8 至 63 個 ASCII 字元").into())));
                SendMessageW(ed as HWND, EM_SETSEL, 0, -1);
            }
            Some(Prompt::HotName) => {
                close_prompt(hwnd);
                hotspot::configure(Some(s.trim().to_string()), None, ping);
            }
            Some(Prompt::HotPass) => {
                close_prompt(hwnd);
                hotspot::configure(None, Some(s.clone()), ping);
            }
            Some(Prompt::EapUser(n)) if s.trim().is_empty() => APP.with_borrow_mut(|a| (a.prompt, a.msg) = (Some(Prompt::EapUser(n)), Some(t!("Введите имя пользователя", "Enter the user name", ja: "ユーザー名を入力してください", pt: "Digite o nome de usuário", zh: "输入用户名", es: "Escribe el nombre de usuario", de: "Benutzernamen eingeben", fr: "Saisissez le nom d’utilisateur", tr: "Kullanıcı adını gir", tw: "請輸入使用者名稱").into()))),
            Some(Prompt::EapUser(n)) => open_prompt(hwnd, Prompt::EapPass(n, s.trim().to_string())),
            Some(Prompt::EapPass(n, user)) => match wifi::add_eap_and_connect(&n.ssid, &n.raw, n.eap.unwrap_or("WPA2"), &user, &s, false, Some(&n.iface)) {
                Ok(profile) => {
                    close_prompt(hwnd);
                    start_wait(hwnd, n.ssid.clone(), profile, true);
                }
                Err(e) => {
                    APP.with_borrow_mut(|a| (a.prompt, a.msg) = (Some(Prompt::EapPass(n, user)), Some(e)));
                    SendMessageW(ed as HWND, EM_SETSEL, 0, -1);
                }
            },
            Some(Prompt::Key(n, hidden)) => {
                let sec = if hidden && s.is_empty() { wifi::Sec::Open } else { n.sec.unwrap_or(wifi::Sec::Wpa2 { tkip: false }) };
                if !add_network(hwnd, &n, sec, &s, hidden) {
                    APP.with_borrow_mut(|a| a.prompt = Some(Prompt::Key(n, hidden)));
                    SendMessageW(ed as HWND, EM_SETSEL, 0, -1);
                }
            }
            None => {}
        }
        s.as_bytes_mut().fill(0);
        InvalidateRect(hwnd, null(), 0);
    }
}

/// A click on a Wi-Fi network.
unsafe fn wifi_click(hwnd: HWND, n: wifi::Net) {
    unsafe {
        close_prompt(hwnd);
        match (&n.profile, n.sec) {
            _ if n.connected => APP.with_borrow_mut(|a| a.msg = Some(t!("Отключить или забыть: правая кнопка мыши", "Disconnect or forget: right click", ja: "切断または削除: 右クリック", pt: "Desconectar ou esquecer: botão direito", zh: "断开或忘记：右键", es: "Desconectar u olvidar: clic derecho", de: "Trennen oder entfernen: Rechtsklick", fr: "Déconnecter ou oublier : clic droit", tr: "Bağlantıyı kesmek veya unutmak için sağ tıkla", tw: "中斷連線或忘記網路：按右鍵").into())),
            (Some(p), _) => {
                if wifi::connect(p, &n.iface) {
                    start_wait(hwnd, n.ssid.clone(), p.clone(), false);
                }
            }
            (None, Some(s)) if !s.needs_key() => drop(add_network(hwnd, &n, s, "", false)),
            (None, Some(_)) => open_prompt(hwnd, Prompt::Key(n, false)),
            (None, None) if n.eap.is_some() => open_prompt(hwnd, Prompt::EapUser(n)),
            (None, None) => APP.with_borrow_mut(|a| a.msg = Some(t!("Эта сеть входит сертификатом: такие сети не поддерживаются", "This network signs in with a certificate: not supported", ja: "このネットワークは証明書でサインインします: 非対応です", pt: "Esta rede entra com um certificado: sem suporte", zh: "此网络使用证书登录：不支持", es: "Esta red inicia sesión con un certificado: no compatible", de: "Dieses Netzwerk meldet sich mit einem Zertifikat an: nicht unterstützt", fr: "La connexion à ce réseau utilise un certificat : non pris en charge", tr: "Bu ağ sertifikayla oturum açıyor: desteklenmiyor", tw: "此網路使用憑證登入：不支援").into())),
        }
        SetTimer(hwnd, 2, 1500, None); // look again soon: the list changes as the connection goes
    }
}

/// Right click on a saved network: disconnect / connect, forget.
unsafe fn wifi_menu(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let hit = APP.with_borrow(|a| {
            (x >= a.dpi * SIDE / 96).then(|| row_at_scrolled(a, y)).flatten().and_then(|i| match a.pages.get(a.page)?.rows.get(i)? {
                Row::Wifi(n, _) if n.profile.is_some() => Some(n.clone()),
                _ => None,
            })
        });
        let Some(n) = hit else { return };
        let Some(profile) = n.profile.clone() else { return };
        let (on, off, forget) = (wide(t!("Подключить", "Connect", ja: "接続", pt: "Conectar", zh: "连接", es: "Conectar", de: "Verbinden", fr: "Connecter", tr: "Bağlan", tw: "連線")), wide(t!("Отключить", "Disconnect", ja: "切断", pt: "Desconectar", zh: "断开连接", es: "Desconectar", de: "Trennen", fr: "Déconnecter", tr: "Bağlantıyı kes", tw: "中斷連線")), wide(t!("Забыть сеть", "Forget network", ja: "ネットワークを削除", pt: "Esquecer rede", zh: "忘记网络", es: "Olvidar red", de: "Netzwerk entfernen", fr: "Oublier le réseau", tr: "Ağı unut", tw: "忘記網路")));
        let m = CreatePopupMenu();
        AppendMenuW(m, MF_STRING, 1, if n.connected { off.as_ptr() } else { on.as_ptr() });
        AppendMenuW(m, MF_STRING, 2, forget.as_ptr());
        let mut pt = POINT { x, y };
        ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
        DestroyMenu(m);
        match cmd {
            1 if n.connected => drop(wifi::disconnect()),
            1 => wifi_click(hwnd, n),
            2 => drop(wifi::forget(&profile)),
            _ => return,
        }
        SetTimer(hwnd, 2, 1500, None);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == winrust_common::style::msg() {
            winrust_common::style::reload(); // the style changed in the topbar menu: repaint in it
            frame(hwnd);
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        match msg {
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_SIZE | WM_SETTINGCHANGE => {
                clamp_scroll(hwnd, 0);
                let (ed, dpi) = APP.with_borrow(|a| (a.edit, a.dpi));
                if ed != 0 {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let (_, e) = bar(rc.right, rc.bottom, dpi);
                    MoveWindow(ed as HWND, e.left, e.top, e.right - e.left, e.bottom - e.top, 1);
                }
                InvalidateRect(hwnd, null(), 0); // a changed theme repaints in it
                0
            }
            WM_CTLCOLOREDIT => {
                let t = theme();
                SetTextColor(wp as HDC, t.fg);
                SetBkColor(wp as HDC, t.bg);
                let b = CreateSolidBrush(t.bg);
                let old = APP.with_borrow_mut(|a| std::mem::replace(&mut a.brush, b as isize));
                if old != 0 {
                    DeleteObject(old as _);
                }
                b as LRESULT
            }
            WM_EDIT_KEY => {
                if wp == VK_RETURN as usize {
                    submit_prompt(hwnd);
                } else {
                    close_prompt(hwnd);
                    APP.with_borrow_mut(|a| a.msg = None);
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            wifi::WM_WIFI => {
                if wp as i32 == wlan_notification_acm_connection_complete && lp != 0 {
                    let (reason, profile) = *Box::from_raw(lp as *mut (u32, String));
                    // only the connection this window started: Windows also reports its own automatic ones
                    if let Some((ssid, prof, new)) = APP.with_borrow_mut(|a| a.connecting.take_if(|c| c.1 == profile)) {
                        KillTimer(hwnd, 3);
                        let m = (reason != 0).then(|| {
                            if new {
                                wifi::forget(&prof); // a wrong password is not kept: the next click asks again
                            }
                            tf!("Не удалось подключиться к «{}»: {}", "Could not connect to \"{}\": {}", ja: "「{}」に接続できませんでした: {}", pt: "Não foi possível conectar a \"{}\": {}", zh: "无法连接到“{}”：{}", es: "No se pudo conectar a «{}»: {}", de: "Verbindung mit „{}“ nicht möglich: {}", fr: "Impossible de se connecter à « {} » : {}", tr: "\"{}\" ağına bağlanılamadı: {}", tw: "無法連線至「{}」：{}", ssid, wifi::reason_text(reason))
                        });
                        APP.with_borrow_mut(|a| a.msg = m);
                    }
                }
                if APP.with_borrow(|a| a.page == NET_PAGE) {
                    refresh_page(hwnd);
                }
                0
            }
            WM_NOTE => {
                let m = *Box::from_raw(lp as *mut String);
                APP.with_borrow_mut(|a| a.msg = Some(m));
                refresh_page(hwnd);
                0
            }
            WM_REFRESH => {
                if let Some(m) = bt::take_note() {
                    APP.with_borrow_mut(|a| a.msg = Some(m));
                }
                refresh_page(hwnd);
                0
            }
            WM_TIMER if wp == 3 => {
                KillTimer(hwnd, 3);
                if let Some((ssid, ..)) = APP.with_borrow_mut(|a| a.connecting.take()) {
                    APP.with_borrow_mut(|a| a.msg = Some(tf!("«{}» не ответила за 30 с", "\"{}\" did not answer in 30 s", ja: "「{}」が 30 秒以内に応答しませんでした", pt: "\"{}\" não respondeu em 30 s", zh: "“{}”在 30 s 内未响应", es: "«{}» no respondió en 30 s", de: "„{}“ hat nicht innerhalb von 30 s geantwortet", fr: "« {} » n’a pas répondu en 30 s", tr: "\"{}\" 30 saniyede yanıt vermedi", tw: "「{}」在 30 秒內未回應", ssid)));
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_TIMER if wp == 4 => {
                if APP.with_borrow(|a| a.pick.as_ref().is_none_or(|pk| pk.t0.elapsed().as_millis() > 220)) {
                    KillTimer(hwnd, 4);
                }
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEWHEEL if APP.with_borrow(|a| a.pick.is_some()) => {
                // the wheel scrolls an open list instead of the page
                let up = (wp >> 16) as i16 > 0;
                APP.with_borrow_mut(|a| {
                    if let Some(pk) = a.pick.as_mut() {
                        let max = pk.items.len().saturating_sub(PICK_MAX);
                        pk.top = if up { pk.top.saturating_sub(1) } else { (pk.top + 1).min(max) };
                    }
                });
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEWHEEL => {
                clamp_scroll(hwnd, -((wp >> 16) as i16 as i32) / 120 * ROW_H);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_TIMER if wp == 2 => {
                let (page, n) = APP.with_borrow_mut(|a| {
                    a.ticks += 1;
                    (a.page, a.ticks)
                });
                if page == NET_PAGE && n % 8 == 0 {
                    wifi::scan(); // about every 30 s; the result arrives as an event
                }
                if page == BT_PAGE {
                    bt::refresh(ping);
                }
                if page != APPS_PAGE {
                    refresh_page(hwnd); // the pages whose values change by themselves
                }
                SetTimer(hwnd, 2, 4000, None);
                0
            }
            WM_TIMER => {
                // the countdown of an unconfirmed display change: at 0 it goes back by itself
                if APP.with_borrow_mut(|a| (a.pending > 0).then(|| a.pending -= 1).is_some_and(|_| a.pending == 0)) {
                    finish_confirm(hwnd, false);
                } else {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSEMOVE => {
                if let Some(src) = APP.with_borrow(|a| a.drag) {
                    let (mut rc, dpi) = (std::mem::zeroed::<RECT>(), APP.with_borrow(|a| a.dpi));
                    GetClientRect(hwnd, &mut rc);
                    let (l, r) = track(rc.right, dpi);
                    audio::set_volume(src, slider_value((lp & 0xFFFF) as i16 as i32, l, r));
                    InvalidateRect(hwnd, null(), 0);
                }
                if APP.with_borrow(|a| a.arr.is_some()) {
                    let mut rc = std::mem::zeroed::<RECT>();
                    GetClientRect(hwnd, &mut rc);
                    let (x, y) = ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                    APP.with_borrow_mut(|a| {
                        let Some(bx) = arr_box(a, rc.right) else { return };
                        let (px, py) = arr_map(&a.layout, bx).desk(x, y);
                        if let Some(d) = a.arr.as_mut() {
                            d.cur = (px - d.grab.0, py - d.grab.1);
                            let m = a.layout[d.idx];
                            d.moved |= (d.cur.0 - m.x).abs() + (d.cur.1 - m.y).abs() > 60;
                        }
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                let mut te = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut te);
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let over = APP.with_borrow_mut(|a| {
                    let it = pick_item(a, rc.right, rc.bottom, x, y);
                    let pk = a.pick.as_mut()?;
                    let old = pk.hover;
                    pk.hover = it.or(old);
                    Some(old != pk.hover)
                });
                if over.is_some() {
                    if over == Some(true) {
                        InvalidateRect(hwnd, null(), 0);
                    }
                    return 0; // rows under an open list do not light up
                }
                let changed = APP.with_borrow_mut(|a| {
                    let side = a.dpi * SIDE / 96;
                    let now = a.pages.get(a.page).and_then(|pg| (x >= side).then(|| row_at_scrolled(a, y)).flatten().filter(|&i| !matches!(pg.rows[i], Row::Info(..) | Row::Header(_) | Row::Arrange(_))));
                    std::mem::replace(&mut a.hover, now) != now
                });
                if changed {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSELEAVE => {
                if APP.with_borrow_mut(|a| a.hover.take().is_some()) {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                let dropped = APP.with_borrow_mut(|a| {
                    a.drag = None;
                    a.arr.take().map(|d| (d, a.layout.clone()))
                });
                if let Some((d, mons)) = dropped {
                    let m = mons[d.idx];
                    if d.moved {
                        // flush against the nearest edge of another display; Windows refuses gaps and overlaps
                        let others: Vec<_> = mons.iter().enumerate().filter(|(j, _)| *j != d.idx).map(|(_, m)| *m).collect();
                        let (x, y) = display::snap(d.cur.0, d.cur.1, m.w, m.h, &others);
                        if (x, y) != (m.x, m.y) && !display::move_monitor(d.idx, x, y) {
                            APP.with_borrow_mut(|a| a.msg = Some(t!("Windows не приняла такое расположение", "Windows did not accept that arrangement", ja: "Windows がその配置を受け付けませんでした", pt: "O Windows não aceitou essa disposição", zh: "Windows 未接受该排列", es: "Windows no aceptó esa disposición", de: "Windows hat diese Anordnung nicht akzeptiert", fr: "Windows n’a pas accepté cette disposition", tr: "Windows bu ekran düzenini kabul etmedi", tw: "Windows 未接受該排列方式").into()));
                        }
                    } else {
                        display::select_monitor(d.idx); // a click picks the display the rows below act on
                    }
                    refresh_page(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => {
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                // an open list takes the click: an item is chosen, anywhere else only closes it
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                if let Some(picked) = APP.with_borrow_mut(|a| {
                    let it = pick_item(a, rc.right, rc.bottom, x, y);
                    a.pick.take().map(|pk| it.map(|i| (pk.op, i)))
                }) {
                    if let Some((op, i)) = picked {
                        choose(hwnd, op, i);
                    }
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
                // a finished Wi-Fi message goes with the next click; a prompt or a running connection keeps its own
                APP.with_borrow_mut(|a| {
                    if a.prompt.is_none() && a.connecting.is_none() {
                        a.msg = None;
                    }
                });
                match click((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32, rc.right) {
                    Some(Act::Do(Op::Radio)) => {
                        wifi::set_radio(!RADIO.get().is_some_and(|r| r.0));
                        SetTimer(hwnd, 2, 1500, None);
                    }
                    Some(Act::Do(Op::Hidden)) => open_prompt(hwnd, Prompt::Ssid),
                    Some(Act::Do(op)) => display_or_mute(hwnd, op),
                    Some(Act::Pick(op, row)) => open_pick(hwnd, op, row),
                    Some(Act::Volume(v, src)) => {
                        audio::set_volume(src, v);
                        SetCapture(hwnd);
                        APP.with_borrow_mut(|a| a.drag = Some(src));
                    }
                    Some(Act::Cmd(cmd)) => {
                        let label = APP.with_borrow(|a| row_at_scrolled(a, (lp >> 16) as i16 as i32).and_then(|i| match a.pages.get(a.page)?.rows.get(i)? {
                            Row::Item(l, ..) => Some(l.clone()),
                            _ => None,
                        }));
                        run_cmd(hwnd, &label.unwrap_or_default(), cmd);
                    }
                    Some(Act::Arr(x, y)) => {
                        let started = APP.with_borrow_mut(|a| {
                            let bx = arr_box(a, rc.right)?;
                            let (px, py) = arr_map(&a.layout, bx).desk(x, y);
                            let i = a.layout.iter().position(|m| px >= m.x && px < m.x + m.w && py >= m.y && py < m.y + m.h)?;
                            let m = a.layout[i];
                            a.arr = Some(ArrDrag { idx: i, grab: (px - m.x, py - m.y), cur: (m.x, m.y), moved: false });
                            Some(())
                        });
                        if started.is_some() {
                            SetCapture(hwnd);
                        }
                    }
                    Some(Act::Page(i)) => goto(hwnd, i),
                    Some(Act::Flip(k, n, v)) => {
                        if sys::set_hkcu_dword(k, n, v) {
                            if k == PERSONALIZE {
                                sys::announce_theme();
                            } else if k == ext::INET {
                                ext::proxy_changed();
                            }
                        }
                    }
                    Some(Act::Menu(clsid, on)) => {
                        menu::set(&clsid, on);
                        refresh_page(hwnd);
                    }
                    Some(Act::Wifi(n)) => wifi_click(hwnd, n),
                    Some(Act::Adapter(name)) => {
                        EXPANDED.with_borrow_mut(|e| *e = if e.as_deref() == Some(name.as_str()) { None } else { Some(name) });
                        refresh_page(hwnd);
                    }
                    None => {}
                }
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_RBUTTONUP => {
                wifi_menu(hwnd, (lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                0
            }
            WM_KEYDOWN => {
                match wp as u16 {
                    VK_ESCAPE | VK_UP | VK_DOWN | VK_RETURN if APP.with_borrow(|a| a.pick.is_some()) => {
                        // keys in an open list: arrows move, Enter chooses, Esc closes
                        let key = wp as u16;
                        let go = APP.with_borrow_mut(|a| {
                            let pk = a.pick.as_mut()?;
                            let n = pk.items.len();
                            match key {
                                VK_UP | VK_DOWN => {
                                    let h = pk.hover.map_or(0, |h| if key == VK_UP { h.saturating_sub(1) } else { (h + 1).min(n - 1) });
                                    pk.hover = Some(h);
                                    pk.top = pk.top.min(h).max((h + 1).saturating_sub(PICK_MAX));
                                    None
                                }
                                VK_RETURN => a.pick.take().and_then(|pk| pk.hover.map(|h| (pk.op, h))),
                                _ => {
                                    a.pick = None;
                                    None
                                }
                            }
                        });
                        if let Some((op, i)) = go {
                            choose(hwnd, op, i);
                        }
                        InvalidateRect(hwnd, null(), 0);
                    }
                    VK_ESCAPE => {
                        if APP.with_borrow(|a| a.pending > 0) {
                            finish_confirm(hwnd, false);
                        } else if APP.with_borrow(|a| a.prompt.is_some()) {
                            close_prompt(hwnd);
                            InvalidateRect(hwnd, null(), 0);
                        } else {
                            DestroyWindow(hwnd);
                        }
                    }
                    VK_RETURN if APP.with_borrow(|a| a.pending > 0) => finish_confirm(hwnd, true),
                    k @ (VK_UP | VK_DOWN) => {
                        let to = APP.with_borrow(|a| if k == VK_UP { a.page.saturating_sub(1) } else { (a.page + 1).min(a.pages.len() - 1) });
                        goto(hwnd, to);
                        InvalidateRect(hwnd, null(), 0);
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--nightlight") {
        return ext::night_helper(); // the colour filter's background process, see ext.rs
    }
    // the bar's quick settings tile switches the same filter as the Display page
    if let [_, cmd, k] = &std::env::args().collect::<Vec<_>>()[..] && cmd == "--nightset" {
        return ext::set_night(k.parse().unwrap_or(0));
    }
    audio::init();
    unsafe {
        let (mut token, mut input): (usize, windows_sys::Win32::Graphics::GdiPlus::GdiplusStartupInput) = (0, std::mem::zeroed());
        input.GdiplusVersion = 1;
        windows_sys::Win32::Graphics::GdiPlus::GdiplusStartup(&mut token, &input, null_mut()); // for the smooth rounded shapes
        SetProcessDPIAware();
        let dpi = GetDpiForSystem() as i32;
        let start = std::env::args().nth(1).map_or(0, |a| page_for(&a));
        let (pg, lay) = (pages(), display::layout()); // read before the borrow: COM calls inside can run the window procedure
        APP.with_borrow_mut(|a| (a.pages, a.page, a.dpi, a.layout) = (pg, start, dpi, lay));
        refresh_fonts();
        let (inst, class) = (GetModuleHandleW(null()), wide("WinRustSettings"));
        let wc = WNDCLASSW { style: 0, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: LoadIconW(inst, 1 as _), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(t!("Параметры", "Settings", ja: "設定", pt: "Configurações", zh: "设置", es: "Configuración", de: "Einstellungen", fr: "Paramètres", tr: "Ayarlar", tw: "設定")).as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, 940 * dpi / 96, 620 * dpi / 96, null_mut(), null_mut(), inst, null());
        frame(hwnd);
        MAIN.store(hwnd as isize, std::sync::atomic::Ordering::Relaxed);
        wifi::watch(hwnd);
        goto(hwnd, start); // reads the page fresh and starts what it needs (a Wi-Fi scan, the Bluetooth lists)
        SetTimer(hwnd, 2, 4000, None);
        let mut m: MSG = std::mem::zeroed();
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
    fn toggle_state_follows_value_and_default() {
        assert!(is_on(Some(0), 0, 1)); // dark theme: value 0 is "on"
        assert!(!is_on(Some(1), 0, 1));
        assert!(!is_on(None, 0, 1)); // no value: light theme
        assert!(!is_on(None, 1, 0)); // accent on title bars is off by default
    }

    #[test]
    fn rows_are_hit_by_position() {
        assert_eq!(row_at(10, 76, 52, 3), None); // above the first row
        assert_eq!(row_at(76, 76, 52, 3), Some(0));
        assert_eq!(row_at(76 + 52 * 2 + 51, 76, 52, 3), Some(2));
        assert_eq!(row_at(76 + 52 * 3, 76, 52, 3), None); // below the last row
    }

    #[test]
    fn short_pages_do_not_scroll_and_long_ones_stop_at_the_end() {
        assert_eq!(max_scroll(3, 620), 0);
        assert_eq!(max_scroll(20, 620), ROWS_TOP + ROW_H * 20 + 24 - 620);
    }

    #[test]
    fn every_page_has_its_keys() {
        assert_eq!(pages().len(), PAGE_KEYS.len());
        assert_eq!(page_for("ms-settings:network-status"), 3);
    }

    #[test]
    fn the_arrangement_picture_maps_both_ways_and_keeps_displays_inside() {
        let mons = [display::Mon { x: 0, y: 0, w: 1920, h: 1080, primary: true }, display::Mon { x: 1920, y: 0, w: 1280, h: 1024, primary: false }];
        let bx = RECT { left: 100, top: 20, right: 500, bottom: 180 };
        let m = arr_map(&mons, bx);
        let (x0, y0) = m.dev(0, 0);
        let (x1, y1) = m.dev(3200, 1080);
        assert!(x0 >= bx.left && y0 >= bx.top && x1 <= bx.right && y1 <= bx.bottom);
        let (bx2, by2) = m.dev(1920, 500);
        assert!((m.desk(bx2, by2).0 - 1920).abs() <= 8 && (m.desk(bx2, by2).1 - 500).abs() <= 8); // round trip within a few pixels
    }

    #[test]
    fn slider_maps_position_to_whole_percent() {
        assert_eq!(slider_value(100, 100, 300), 0.0);
        assert_eq!(slider_value(200, 100, 300), 0.5);
        assert_eq!(slider_value(900, 100, 300), 1.0); // dragged past the end
        assert_eq!(slider_value(-5, 100, 300), 0.0);
    }

    #[test]
    fn names_and_pages() {
        assert_eq!(os_name("Windows 10 Pro", 26100), "Windows 11 Pro");
        assert_eq!(os_name("Windows 10 Pro", 19045), "Windows 10 Pro");
        assert_eq!(gb(16 << 30), "16.0 GB");
        assert_eq!((page_for("ms-settings:about"), page_for("more"), page_for("ms-settings:display"), page_for("")), (9, 0, 0, 0));
        assert_eq!((page_for("ms-settings:sound"), page_for("ms-settings:personalization-colors")), (1, 7));
        assert_eq!((page_for("bluetooth"), page_for("apps"), page_for("update"), page_for("network")), (BT_PAGE, APPS_PAGE, WU_PAGE, NET_PAGE));
        assert_eq!((page_for("ms-settings:powersleep"), page_for("ms-settings:storagesense")), (2, 2));
    }
}
