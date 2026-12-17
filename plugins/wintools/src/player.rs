//! Audio and video through Media Foundation (MFPlay), so whatever codecs Windows has. The playlist is the file's folder,
//! or what was dropped / loaded from .m3u. Subtitles come from .srt files and show in a strip under the picture.
use crate::gui::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
    },
    core::{GUID, PCWSTR},
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use winrust_common::{t, tf};

const EXTS: [&str; 16] = ["mp3", "wav", "wma", "m4a", "aac", "flac", "ogg", "opus", "mp4", "m4v", "mkv", "avi", "wmv", "mov", "webm", "3gp"];
const FILTER: &str = "Media|*.mp3;*.wav;*.wma;*.m4a;*.aac;*.flac;*.ogg;*.opus;*.mp4;*.m4v;*.mkv;*.avi;*.wmv;*.mov;*.webm;*.3gp|*.*|*.*|";
const TBM_GETPOS: u32 = WM_USER;
const TBM_SETPOS: u32 = WM_USER + 5;
const TBM_SETRANGEMAX: u32 = WM_USER + 8;
const TICKS: i64 = 10_000_000; // MFPlay times are in 100 ns

thread_local! {
    static PLAYER: RefCell<Option<IMFPMediaPlayer>> = const { RefCell::new(None) };
    static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CTL: Cell<[isize; 8]> = const { Cell::new([0; 8]) }; // video, seek, open, prev, play, next, volume, time
    static DRAG: Cell<bool> = const { Cell::new(false) };
    static WAIT: Cell<u32> = const { Cell::new(0) }; // timer ticks since open with nothing loaded
    static LIST: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static SUBS: RefCell<Vec<Cue>> = const { RefCell::new(Vec::new()) };
    static RATE: Cell<f32> = const { Cell::new(1.0) };
    static LIST_SHOWN: Cell<bool> = const { Cell::new(false) };
    static FULL: Cell<Option<(RECT, isize)>> = const { Cell::new(None) }; // window rect and menu to come back to
}

const RATES: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
const PLAYLIST: usize = 9;
const SUBTITLE: usize = 10;

/// (start, end, text), times in MFPlay ticks.
pub type Cue = (i64, i64, String);

/// SubRip. Blocks without a readable time line are skipped; <i> and {\an8} tags are dropped.
pub fn srt(text: &str) -> Vec<Cue> {
    let time = |t: &str| {
        let (hms, ms) = t.trim().split_once([',', '.'])?;
        let s = hms.split(':').try_fold(0i64, |a, p| a.checked_mul(60)?.checked_add(p.parse().ok()?))?;
        s.checked_mul(TICKS)?.checked_add(ms.get(..3)?.parse::<i64>().ok()? * (TICKS / 1000))
    };
    let plain = |l: &str| {
        let mut tag = false;
        l.chars().filter(|&c| {
            tag |= c == '<' || c == '{';
            let keep = !tag;
            tag &= c != '>' && c != '}';
            keep
        }).collect::<String>()
    };
    text.replace('\r', "").split("\n\n").filter_map(|block| {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let (a, b) = lines.next()?.split_once("-->")?;
        let body = lines.map(plain).collect::<Vec<_>>().join("\r\n");
        Some((time(a)?, time(b.split_whitespace().next()?)?, body))
    }).collect()
}

/// The entries of an .m3u list; relative ones start at the list's folder.
pub fn m3u(text: &str, dir: &Path) -> Vec<PathBuf> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.contains("://")).map(|l| dir.join(l)).collect()
}

fn ctl_h(i: usize) -> HWND {
    CTL.get()[i] as HWND
}

fn player() -> Option<IMFPMediaPlayer> {
    PLAYER.with_borrow(Clone::clone) // COM calls may pump messages: never call under the borrow
}

fn is_media(p: &Path) -> bool {
    p.extension().is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The media files of a folder, sorted.
fn folder_of(file: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = file.parent().and_then(|d| std::fs::read_dir(d).ok()).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.retain(|f| is_media(f));
    files.sort_by_key(|f| f.to_string_lossy().to_lowercase());
    files
}

/// The neighbour of `cur` in the playlist, wrapping around.
pub fn neighbour(files: &[PathBuf], cur: &Path, step: isize) -> Option<PathBuf> {
    let i = files.iter().position(|f| f == cur)?;
    Some(files[(i as isize + step).rem_euclid(files.len() as isize) as usize].clone())
}

fn volume() -> f32 {
    send(ctl_h(6), TBM_GETPOS, 0, 0) as f32 / 100.0
}

fn open(h: HWND, p: PathBuf) {
    let Ok(p) = std::path::absolute(&p) else { return };
    if let Some(old) = PLAYER.take() {
        unsafe {
            let _ = old.Shutdown();
        }
    }
    let url = w(&p.display().to_string());
    let mut new = None;
    let r = unsafe { MFPCreateMediaPlayer(PCWSTR(url.as_ptr()), true, MFP_OPTION_NONE, None, Some(windows::Win32::Foundation::HWND(ctl_h(0).cast())), Some(&mut new)) };
    if let Err(e) = r {
        return info(h, &format!("{}: {e}", p.display()));
    }
    if let Some(n) = &new {
        unsafe {
            let _ = n.SetVolume(volume());
        }
    }
    PLAYER.set(new);
    if RATE.get() != 1.0 {
        set_rate(RATE.get());
    }
    if !LIST.with_borrow(|l| l.contains(&p)) {
        set_list(folder_of(&p));
    }
    let at = LIST.with_borrow(|l| l.iter().position(|f| f == &p));
    send(item(PLAYLIST), LB_SETCURSEL, at.unwrap_or(usize::MAX), 0);
    load_subs(&p.with_extension("srt"));
    set_text(h, &format!("{} — {}", p.file_name().unwrap_or_default().to_string_lossy(), t!("Плеер", "Player")));
    WAIT.set(1);
    FILE.set(Some(p));
}

fn step(h: HWND, by: isize) {
    let Some(cur) = FILE.with_borrow(Clone::clone) else { return };
    let files = LIST.with_borrow(Clone::clone);
    if let Some(p) = neighbour(&files, &cur, by) {
        open(h, p);
    }
}

fn item(id: usize) -> HWND {
    unsafe { GetDlgItem(GetParent(ctl_h(0)), id as i32) }
}

fn set_list(files: Vec<PathBuf>) {
    send(item(PLAYLIST), LB_RESETCONTENT, 0, 0);
    for f in &files {
        send(item(PLAYLIST), LB_ADDSTRING, 0, w(&f.file_name().unwrap_or_default().to_string_lossy()).as_ptr() as isize);
    }
    LIST.set(files);
}

fn read_text(p: &Path) -> Option<String> {
    let small = std::fs::metadata(p).is_ok_and(|m| m.len() < 4 << 20);
    small.then(|| std::fs::read(p).ok()).flatten().and_then(|b| crate::notepad::decode(&b)).map(|d| d.0)
}

fn load_subs(p: &Path) {
    let cues = read_text(p).map(|t| srt(&t)).unwrap_or_default();
    SUBS.set(cues);
    set_text(item(SUBTITLE), "");
    layout(unsafe { GetParent(ctl_h(0)) });
}

/// Several files make a playlist of their own; one .m3u is read as a list; one file brings its folder.
fn open_all(h: HWND, mut files: Vec<PathBuf>) {
    if files.len() == 1 && files[0].extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8")) {
        let dir = files[0].parent().map(Path::to_path_buf).unwrap_or_default();
        files = read_text(&files[0]).map(|t| m3u(&t, &dir)).unwrap_or_default();
        files.retain(|f| is_media(f));
        if files.is_empty() {
            return info(h, t!("В списке нет файлов", "The list has no files"));
        }
    } else if files.len() < 2 {
        set_list(vec![]);
        if let Some(p) = files.pop() {
            open(h, p);
        }
        return;
    }
    set_list(files.clone());
    open(h, files.swap_remove(0));
}

fn save_list(h: HWND) {
    let Some(mut to) = save_file(h, "", "*.m3u8|*.m3u8|") else { return };
    if to.extension().is_none() {
        to.set_extension("m3u8");
    }
    let body: String = LIST.with_borrow(|l| l.iter().map(|f| format!("{}\r\n", f.display())).collect());
    if let Err(e) = crate::notepad::write_atomic(&to, body.as_bytes()) {
        info(h, &format!("{}: {e}", to.display()));
    }
}

fn set_rate(rate: f32) {
    RATE.set(rate);
    if let Some(p) = player() {
        unsafe {
            let _ = p.SetRate(rate);
        }
    }
}

fn fullscreen(h: HWND, on: bool) {
    use windows_sys::Win32::Graphics::Gdi::*;
    if on == FULL.get().is_some() {
        return;
    }
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        if on {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            let mut m: MONITORINFO = std::mem::zeroed();
            m.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
            FULL.set(Some((r, GetMenu(h) as isize)));
            SetMenu(h, std::ptr::null_mut());
            SetWindowLongPtrW(h, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW as isize));
            let s = m.rcMonitor;
            SetWindowPos(h, HWND_TOP, s.left, s.top, s.right - s.left, s.bottom - s.top, SWP_FRAMECHANGED);
        } else if let Some((r, menu)) = FULL.take() {
            SetWindowLongPtrW(h, GWL_STYLE, style | WS_OVERLAPPEDWINDOW as isize);
            SetMenu(h, menu as HMENU);
            SetWindowPos(h, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOZORDER);
        }
    }
    for i in 1..8 {
        unsafe { ShowWindow(ctl_h(i), if on { SW_HIDE } else { SW_SHOW }) };
    }
    layout(h);
}

fn layout(h: HWND) {
    let (cx, cy) = client(h);
    let full = FULL.get().is_some();
    let bar = if full { cy } else { cy - px(36) - px(28) };
    let side = if LIST_SHOWN.get() && !full { px(240) } else { 0 };
    let subs = if SUBS.with_borrow(Vec::is_empty) { 0 } else { px(if full { 110 } else { 56 }) };
    place(ctl_h(0), 0, 0, cx - side, bar - subs);
    place(item(SUBTITLE), 0, bar - subs, cx - side, subs);
    place(item(PLAYLIST), cx - side, 0, side, bar);
    unsafe { ShowWindow(item(PLAYLIST), if side > 0 { SW_SHOW } else { SW_HIDE }) };
    place(ctl_h(1), 0, bar, cx, px(28));
    let mut x = px(4);
    for (i, width) in [(2, 80), (3, 40), (4, 40), (5, 40), (6, 130), (7, 130)] {
        place(ctl_h(i), x, bar + px(32) + if i == 7 { px(6) } else { 0 }, px(width), px(28));
        x += px(width + 4);
    }
    if let Some(p) = player() {
        unsafe {
            let _ = p.UpdateVideo();
        }
    }
}

fn state(p: &IMFPMediaPlayer) -> MFP_MEDIAPLAYER_STATE {
    unsafe { p.GetState() }.unwrap_or(MFP_MEDIAPLAYER_STATE_EMPTY)
}

fn toggle() {
    if let Some(p) = player() {
        unsafe {
            let _ = if state(&p) == MFP_MEDIAPLAYER_STATE_PLAYING { p.Pause() } else { p.Play() };
        }
    }
}

fn time(get: windows::core::Result<PROPVARIANT>) -> i64 {
    get.ok().and_then(|v| i64::try_from(&v).ok()).unwrap_or(0)
}

fn position_and_duration(p: &IMFPMediaPlayer) -> (i64, i64) {
    let t100ns: *const GUID = &MFP_POSITIONTYPE_100NS;
    unsafe { (time(p.GetPosition(t100ns)), time(p.GetDuration(t100ns))) }
}

pub fn clock(ticks: i64) -> String {
    let s = ticks / TICKS;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn tick(h: HWND) {
    let Some(p) = player() else { return };
    let (pos, len) = position_and_duration(&p);
    set_text(ctl_h(7), &format!("{} / {}", clock(pos), clock(len)));
    if len > 0 && !DRAG.get() {
        send(ctl_h(1), TBM_SETPOS, 1, (pos * 1000 / len) as isize);
    }
    let line = SUBS.with_borrow(|s| s.iter().find(|c| c.0 <= pos && pos < c.1).map(|c| c.2.clone())).unwrap_or_default();
    if text(item(SUBTITLE)) != line {
        set_text(item(SUBTITLE), &line);
    }
    set_text(ctl_h(4), if state(&p) == MFP_MEDIAPLAYER_STATE_PLAYING { "⏸" } else { "▶" });
    // MFPlay reports a bad file only through a callback; nothing loaded after 5 s means the same
    if WAIT.get() > 0 {
        if state(&p) != MFP_MEDIAPLAYER_STATE_EMPTY || len > 0 {
            WAIT.set(0);
        } else {
            WAIT.set(WAIT.get() + 1);
            if WAIT.get() > 20 {
                WAIT.set(0);
                info(h, &tf!("Не получается воспроизвести этот файл (нет кодека?)", "This file cannot be played (missing codec?)"));
            }
        }
    } else if len > 0 && pos >= len - TICKS / 4 && state(&p) == MFP_MEDIAPLAYER_STATE_STOPPED {
        step(h, 1);
    }
}

fn seek() {
    let Some(p) = player() else { return };
    let len = position_and_duration(&p).1;
    let to = len * send(ctl_h(1), TBM_GETPOS, 0, 0) as i64 / 1000;
    if len > 0 {
        unsafe {
            let _ = p.SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from(to));
        }
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let video = ctl(h, "STATIC", "", 0x4 | 0x100 /* SS_BLACKRECT | SS_NOTIFY */, 0, 1);
            let seek = ctl(h, "msctls_trackbar32", "", TBS_NOTICKS, 0, 2);
            send(seek, TBM_SETRANGEMAX, 1, 1000);
            let open = ctl(h, "BUTTON", t!("Открыть…", "Open…"), 0, 0, 3);
            let prev = ctl(h, "BUTTON", "⏮", 0, 0, 4);
            let play = ctl(h, "BUTTON", "▶", 0, 0, 5);
            let next = ctl(h, "BUTTON", "⏭", 0, 0, 6);
            let vol = ctl(h, "msctls_trackbar32", "", TBS_NOTICKS, 0, 7);
            send(vol, TBM_SETRANGEMAX, 1, 100);
            send(vol, TBM_SETPOS, 1, 80);
            let label = ctl(h, "STATIC", "0:00 / 0:00", 0, 0, 8);
            CTL.set([video, seek, open, prev, play, next, vol, label].map(|h| h as isize));
            ctl(h, "LISTBOX", "", WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32, 0, PLAYLIST);
            let sub = ctl(h, "STATIC", "", 1 /* SS_CENTER */ | 0x80 /* SS_NOPREFIX */, 0, SUBTITLE);
            send(sub, WM_SETFONT, font("Segoe UI", 16) as usize, 1);
            menu(h, &[
                (t!("Файл", "File"), &[(3, t!("Открыть…\tCtrl+O", "Open…\tCtrl+O")), (20, t!("Сохранить список…", "Save playlist…"))]),
                (t!("Вид", "View"), &[(21, t!("Во весь экран\tF11", "Full screen\tF11")), (22, t!("Список воспроизведения\tL", "Playlist\tL"))]),
                (t!("Скорость", "Speed"), &[(30, "0.5×"), (31, "0.75×"), (32, "1×"), (33, "1.25×"), (34, "1.5×"), (35, "2×")]),
                (t!("Субтитры", "Subtitles"), &[(23, t!("Загрузить .srt…", "Load .srt…")), (24, t!("Выключить", "Off"))]),
            ]);
            unsafe {
                DragAcceptFiles(h, 1);
                SetTimer(h, 1, 250, None);
            }
        }
        WM_SIZE if !ctl_h(0).is_null() => layout(h),
        WM_TIMER => tick(h),
        WM_HSCROLL if lp == ctl_h(1) as isize => {
            let done = (wp & 0xffff) as u32 == SB_ENDSCROLL as u32;
            DRAG.set(!done);
            if done {
                seek();
            }
        }
        WM_HSCROLL if lp == ctl_h(6) as isize => {
            if let Some(p) = player() {
                unsafe {
                    let _ = p.SetVolume(volume());
                }
            }
        }
        WM_COMMAND => match wp & 0xffff {
            // a double click on the picture (STN_DBLCLK)
            1 if lp != 0 && (wp >> 16) == 1 => fullscreen(h, FULL.get().is_none()),
            3 => {
                if let Some(p) = open_file(h, FILTER) {
                    open_all(h, vec![p]);
                }
            }
            4 => step(h, -1),
            5 => toggle(),
            6 => step(h, 1),
            PLAYLIST if (wp >> 16) as u32 == LBN_DBLCLK => {
                let i = send(item(PLAYLIST), LB_GETCURSEL, 0, 0);
                if let Some(p) = LIST.with_borrow(|l| l.get(i.max(0) as usize).cloned()) {
                    open(h, p);
                }
            }
            20 => save_list(h),
            21 => fullscreen(h, FULL.get().is_none()),
            22 => {
                LIST_SHOWN.set(!LIST_SHOWN.get());
                layout(h);
            }
            23 => {
                if let Some(p) = open_file(h, "*.srt|*.srt|") {
                    load_subs(&p);
                    if SUBS.with_borrow(Vec::is_empty) {
                        info(h, t!("В файле нет субтитров", "No subtitles in that file"));
                    }
                }
            }
            24 => {
                SUBS.set(vec![]);
                set_text(item(SUBTITLE), "");
                layout(h);
            }
            25 => fullscreen(h, false),
            id @ 30..=35 => set_rate(RATES[id - 30]),
            _ => {}
        },
        WM_DROPFILES => {
            let drop = wp as HDROP;
            let mut b = vec![0u16; 32768];
            let count = unsafe { DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0) };
            let files = (0..count)
                .filter_map(|i| (unsafe { DragQueryFileW(drop, i, b.as_mut_ptr(), b.len() as u32) } > 0).then(|| from_w(&b).into()))
                .collect();
            unsafe { DragFinish(drop) };
            open_all(h, files);
        }
        WM_DESTROY => unsafe {
            if let Some(p) = PLAYER.take() {
                let _ = p.Shutdown();
            }
            PostQuitMessage(0)
        },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run(path: Option<PathBuf>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let h = window("wintools-player", t!("Плеер", "Player"), 720, 480, proc, MAIN, 0);
    if let Some(p) = path {
        open_all(h, vec![p]);
    }
    crate::gui::run(h, &[(false, VK_SPACE, 5), (true, b'O' as u16, 3), (false, VK_PRIOR, 4), (false, VK_NEXT, 6), (false, VK_F11, 21), (false, b'F' as u16, 21), (false, VK_ESCAPE, 25), (false, b'L' as u16, 22)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_subrip() {
        let cues = srt("1\r\n00:00:01,500 --> 00:00:02,000\r\n<i>Привет</i>\r\n{\\an8}мир\r\n\r\nbroken\r\n\r\n2\r\n01:00:00.000 --> 01:00:01.000 X1:10\r\nb");
        assert_eq!(cues, [(15 * TICKS / 10, 2 * TICKS, "Привет\r\nмир".to_string()), (3600 * TICKS, 3601 * TICKS, "b".to_string())]);
        assert!(srt("9999999999999999999:00:00,000 --> 1,0").is_empty());
    }

    #[test]
    fn playlist_wraps_and_skips_other_files() {
        let f = |n: &str| PathBuf::from(n);
        let all = vec![f("b.MP3"), f("a.mp4"), f("c.txt")];
        assert_eq!(neighbour(&all, &f("b.MP3"), 1), Some(f("a.mp4")));
        assert_eq!(neighbour(&all, &f("a.mp4"), -1), Some(f("b.MP3")));
        assert_eq!(neighbour(&all, &f("z"), 1), None);
        assert_eq!(m3u("#EXTM3U\r\na.mp3\r\nhttp://x/y\r\n", &f("d")), [f("d").join("a.mp3")]);
        assert_eq!(clock(3723 * TICKS), "1:02:03");
    }
}
