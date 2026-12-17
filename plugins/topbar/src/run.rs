//! topbar: run (split out of main.rs; shares its items through `super::*`).
use super::*;

use i18n::shortcuts::{self as sc, Action};
pub(super) static WIN_ALONE: AtomicBool = AtomicBool::new(false);
use std::sync::atomic::{AtomicU32, AtomicUsize};

static TILE_KEY_DOWN: AtomicBool = AtomicBool::new(false);
static TILE_VK: AtomicU32 = AtomicU32::new(0);
static WIN_DOWN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0); // LWin 1, RWin 2, from every event the hook sees
static WIN_HELD: AtomicU32 = AtomicU32::new(0); // Win+key still down: auto-repeat must not re-fire the action
static PREV_DESKTOP: AtomicUsize = AtomicUsize::new(usize::MAX);

/// The Win keys Windows still holds down although their release already went by.
fn stuck_win(seen: u8, system: u8) -> u8 {
    system & !seen
}

/// Tracks LWin (1) and RWin (2) from events the hook sees; Win+L clears them because the release goes to the Secure Desktop.
fn win_down_after(seen: u8, vk: u32, down: bool) -> u8 {
    if vk == b'L' as u32 && down && seen != 0 {
        return 0;
    }
    let bit = match vk as u16 { VK_LWIN => 1, VK_RWIN => 2, _ => return seen };
    if down { seen | bit } else { seen & !bit }
}

/// (current index, desktop count) from the registry.
fn desktops() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
    let key = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops");
    let get = |name: &str| -> Option<Vec<u8>> {
        let n = wide(name);
        let mut buf = vec![0u8; 1024];
        let mut len = buf.len() as u32;
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), n.as_ptr(), RRF_RT_REG_BINARY, null_mut(), buf.as_mut_ptr().cast(), &mut len) };
        (r == 0).then(|| { buf.truncate(len as usize); buf })
    };
    index_in(&get("VirtualDesktopIDs")?, &get("CurrentVirtualDesktop")?)
}

fn index_in(ids: &[u8], cur: &[u8]) -> Option<(usize, usize)> {
    let i = ids.as_chunks::<16>().0.iter().position(|c| c == cur)?;
    Some((i, ids.len() / 16))
}

/// Switches to virtual desktop `target` using Win+Ctrl+Left/Right (if `with_win` is false, Win is already held by the user).
/// shortcut: relies on Windows' own virtual desktop shortcuts being enabled.
fn switch_desktop(target: usize, with_win: bool) {
    let Some((cur, count)) = desktops() else { return };
    if target == cur || target >= count { return }
    PREV_DESKTOP.store(cur, Relaxed);
    let key = if target > cur { VK_RIGHT } else { VK_LEFT };
    let tap = |vk: u16, up: bool| {
        let mut i: INPUT = unsafe { zeroed() };
        i.r#type = INPUT_KEYBOARD;
        i.Anonymous.ki = KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 };
        i
    };
    for _ in 0..cur.abs_diff(target) {
        if with_win {
            let seq = [tap(VK_LWIN, false), tap(VK_CONTROL, false), tap(key, false), tap(key, true), tap(VK_CONTROL, true), tap(0xE8, false), tap(0xE8, true), tap(VK_LWIN, true)];
            unsafe { SendInput(seq.len() as u32, seq.as_ptr(), size_of::<INPUT>() as i32) };
        } else {
            let seq = [tap(VK_CONTROL, false), tap(key, false), tap(key, true), tap(VK_CONTROL, true)];
            unsafe { SendInput(seq.len() as u32, seq.as_ptr(), size_of::<INPUT>() as i32) };
        }
    }
}

/// The Windows "Run" box. `rundll32 shell32.dll,#61` cannot do it: ordinal 61 is RunFileDlg(hwnd, icon, dir, title,
/// prompt, flags) and rundll32 passes other arguments. Its own thread: the box runs a modal loop until closed.
pub(crate) fn run_dialog() {
    std::thread::spawn(|| unsafe {
        let sh = LoadLibraryW(wide("shell32.dll").as_ptr());
        if let Some(f) = GetProcAddress(sh, 61 as *const u8) {
            type RunFileDlg = unsafe extern "system" fn(HWND, HICON, *const u16, *const u16, *const u16, u32);
            std::mem::transmute::<_, RunFileDlg>(f)(null_mut(), null_mut(), null(), null(), null(), 0);
        }
    });
}

/// Win+R and the Start menu's "Run": rs-launcher's own Run mode when it runs (history, folder completion, the WinRust
/// look), else the Windows box.
pub(crate) unsafe fn run_box() {
    let mut h: HWND = null_mut();
    EnumWindows(Some(find_launcher), &mut h as *mut _ as LPARAM);
    if h.is_null() {
        return run_dialog();
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    AllowSetForegroundWindow(pid); // the card must take the keyboard, or the typing goes to the window below
    PostMessageW(h, WM_HOTKEY, 2, 0); // id 2: Run mode (1 is its Alt+Space)
}

/// Win key on its own opens our Start. Runs on its own thread so a busy bar can never stall the system keyboard.
pub(crate) unsafe extern "system" fn kb_hook(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n >= 0 {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        let down0 = w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize;
        // without explorer nobody handles the volume keys, and Surface's power + volume-up arrives as an injected Win+PrtSc
        // (the injected events are skipped below, so these two are taken before that check)
        if !EXPLORER_UP.load(Relaxed) {
            let vol = [(VK_VOLUME_UP, 0), (VK_VOLUME_DOWN, 1), (VK_VOLUME_MUTE, 2)].into_iter().find(|&(vk, _)| k.vkCode == vk as u32);
            if let Some((_, v)) = vol {
                if down0 {
                    PostMessageW(BAR.load(Relaxed) as HWND, VOLKEY, v, 0);
                }
                return 1;
            }
            if k.vkCode == VK_SNAPSHOT as u32 && k.flags & LLKHF_INJECTED != 0 {
                if down0 {
                    PostMessageW(BAR.load(Relaxed) as HWND, SNIP, 1, 0);
                }
                return 1;
            }
        }
        // 0xE8 means "Win was used"
        if k.vkCode == 0xE8 && down0 {
            WIN_ALONE.store(false, Relaxed);
        }
        let prev_win = WIN_DOWN.load(Relaxed);
        let next_win = win_down_after(prev_win, k.vkCode, down0);
        if next_win != prev_win {
            WIN_DOWN.store(next_win, Relaxed);
            if k.vkCode == b'L' as u32 && down0 {
                WIN_ALONE.store(false, Relaxed); // Win+L release goes to the Secure Desktop
            }
        } else if !matches!(k.vkCode as u16, VK_LWIN | VK_RWIN) && down0 && k.flags & LLKHF_INJECTED == 0 {
            // a lost release leaves Win held: typing G then opened the Game Bar (#308)
            let sys = (GetAsyncKeyState(VK_LWIN as i32) < 0) as u8 | ((GetAsyncKeyState(VK_RWIN as i32) < 0) as u8) << 1;
            let stuck = stuck_win(next_win, sys);
            for (bit, vk) in [(1, VK_LWIN), (2, VK_RWIN)] {
                if stuck & bit != 0 {
                    win_release(vk);
                }
            }
        }
        if k.flags & LLKHF_INJECTED == 0 {
            if !down0 && WIN_HELD.load(Relaxed) == k.vkCode {
                WIN_HELD.store(0, Relaxed); // also when Win was let go first
            }
            // Win+Shift+S is our own region clipper (also under Explorer); without explorer nobody opens the screen
            // capture either: PrtSc (when Windows is set to snip with it; otherwise it copies the screen by itself) does it here
            let held = |vk: u16| GetAsyncKeyState(vk as i32) < 0;
            // the shortcuts are the configurable ones (rust-shortcuts); only the lock-free cached table is read here
            let cur = (if held(VK_MENU) || k.flags & LLKHF_ALTDOWN != 0 { sc::MOD_ALT } else { 0 })
                | (if held(VK_CONTROL) { sc::MOD_CONTROL } else { 0 })
                | (if held(VK_SHIFT) { sc::MOD_SHIFT } else { 0 })
                | (if held(VK_LWIN) || held(VK_RWIN) { sc::MOD_WIN } else { 0 });
            let is = |a: Action| sc::cached(a).matches(cur, k.vkCode);
            // a key between Win down and up: no Start menu on release (only when the shortcut has Win)
            let eat_win = || {
                WIN_ALONE.store(false, Relaxed);
                if cur & sc::MOD_WIN != 0 {
                    keybd_event(0xE8, 0, 0, 0);
                    keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                }
            };
            // the tiling shortcut (default Ctrl+Alt+T) runs the same action as the bar settings window, once per key press
            if k.vkCode == TILE_VK.load(Relaxed) && !down0 && TILE_KEY_DOWN.swap(false, Relaxed) {
                return 1;
            }
            if down0 && is(Action::BarTile) {
                if !TILE_KEY_DOWN.swap(true, Relaxed) {
                    TILE_VK.store(k.vkCode, Relaxed);
                    PostMessageW(BAR.load(Relaxed) as HWND, TILE_WINDOWS, 0, 0);
                }
                return 1;
            }
            let snip_default = sc::cached(Action::BarSnip) == Action::BarSnip.default();
            let capture = if snip_default {
                crate::snip::owned(opt(Opt::NoSnip) != 0, EXPLORER_UP.load(Relaxed), k.vkCode, down0, held(VK_LWIN) || held(VK_RWIN), held(VK_SHIFT))
            } else if opt(Opt::NoSnip) == 0 && !EXPLORER_UP.load(Relaxed) && k.vkCode == VK_SNAPSHOT as u32 {
                Some(crate::snip::Snip::PrtSc)
            } else if opt(Opt::NoSnip) == 0 && down0 && is(Action::BarSnip) {
                Some(crate::snip::Snip::WinShiftS)
            } else {
                None
            };
            if let Some(capture) = capture {
                if down0 {
                    if capture == crate::snip::Snip::WinShiftS {
                        eat_win();
                    } else {
                        WIN_ALONE.store(false, Relaxed);
                    }
                    PostMessageW(BAR.load(Relaxed) as HWND, SNIP, (capture == crate::snip::Snip::PrtSc) as usize, 0); // wp 1: PrtSc, 0: Win+Shift+S
                }
                return 1;
            }
            // Win+1..9: the n-th app button of the bar (Windows 11 taskbar behaviour)
            if (0x31..=0x39).contains(&k.vkCode) && (held(VK_LWIN) || held(VK_RWIN)) && !held(VK_CONTROL) && !held(VK_MENU) && !held(VK_SHIFT) {
                if down0 {
                    WIN_ALONE.store(false, Relaxed);
                    keybd_event(0xE8, 0, 0, 0); // a key between Win down and up: no Start menu on release
                    keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_NUM, k.vkCode as usize - 0x31, 0);
                }
                return 1;
            }
            // Virtual desktop hotkeys (default Win+Ctrl+1..3 -> desktop 1..3, Win+` -> previous desktop)
            let desktop_id = [Action::Desktop1, Action::Desktop2, Action::Desktop3]
                .into_iter()
                .enumerate()
                .find_map(|(i, a)| is(a).then_some(i))
                .or_else(|| is(Action::DesktopPrev).then_some(usize::MAX));
            if let Some(id) = desktop_id && !sc::is_modifier_vk(k.vkCode) {
                if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                    eat_win();
                    let need_win = cur & sc::MOD_WIN == 0;
                    std::thread::spawn(move || switch_desktop(if id == usize::MAX { PREV_DESKTOP.load(Relaxed) } else { id }, need_win));
                }
                return 1;
            }
            // Win+Space / Win+Shift+Space: without explorer nobody switches the keyboard layout (Alt+Shift still works, the
            // system handles that one itself). Our own Start in front: the system switcher's request never reaches the elevated
            // bar (UIPI drops it), so it is done here too (#105).
            if (!system_switcher() || own_foreground()) && k.vkCode == VK_SPACE as u32 && (held(VK_LWIN) || held(VK_RWIN)) && !held(VK_CONTROL) && !held(VK_MENU) {
                if down0 {
                    WIN_ALONE.store(false, Relaxed);
                    keybd_event(0xE8, 0, 0, 0); // a key between Win down and up: no Start menu on release
                    keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                    PostMessageW(BAR.load(Relaxed) as HWND, NEXT_LANG, held(VK_SHIFT) as usize, 0);
                }
                return 1;
            }
            // Open files / Show desktop / Open settings: handled in this elevated hook (default Win+E / Win+D / Win+I)
            let shell_act = if is(Action::ShellOpenFiles) {
                Some(0u8)
            } else if is(Action::ShellShowDesktop) {
                Some(1)
            } else if is(Action::ShellOpenSettings) {
                Some(2)
            } else {
                None
            };
            if let Some(act) = shell_act && !sc::is_modifier_vk(k.vkCode) {
                if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                    eat_win();
                    match act {
                        0 => { std::thread::spawn(|| unsafe { open(&wide(winrust_common::THIS_PC)); }); }
                        1 => { std::thread::spawn(winrust_common::desktop::toggle); }
                        _ => { std::thread::spawn(|| winrust_common::settings::open("ms-settings:")); }
                    }
                }
                return 1;
            }
            // Win+R: always our Run box, also while Explorer runs (lent to Settings, or not replaced): its own box is the plain one
            if is(Action::SearchRun) {
                if down0 {
                    eat_win();
                    run_box();
                }
                return 1;
            }
            // Win+S: our search card when it runs (rust-search switches Windows' own search off, so Win+S opened nothing)
            if is(Action::SearchWinS) {
                let h = FindWindowW(wide("rs_launcher").as_ptr(), null());
                if !h.is_null() {
                    if down0 {
                        eat_win();
                        let mut pid = 0;
                        GetWindowThreadProcessId(h, &mut pid);
                        AllowSetForegroundWindow(pid);
                        PostMessageW(h, WM_HOTKEY, 1, 0); // id 1: search mode, like its Alt+Space
                    }
                    return 1;
                }
            }
            // Win+V: clipboard history is Explorer's; without it, ours (#171)
            // (a shortcut of the user's own is ours also while Explorer runs: Explorer does not know it)
            if (!EXPLORER_UP.load(Relaxed) || sc::cached(Action::BarClip) != Action::BarClip.default()) && is(Action::BarClip) {
                if down0 {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_V, 0, 0);
                }
                return 1;
            }
            // Win+. / Win+;: emoji picker is Explorer's; without it, ours (#581)
            if !EXPLORER_UP.load(Relaxed)
                && (k.vkCode == VK_OEM_PERIOD as u32 || k.vkCode == VK_OEM_1 as u32)
                && (held(VK_LWIN) || held(VK_RWIN))
                && !held(VK_CONTROL)
                && !held(VK_MENU)
                && !held(VK_SHIFT)
            {
                if down0 {
                    WIN_ALONE.store(false, Relaxed);
                    keybd_event(0xE8, 0, 0, 0); // a key between Win down and up: no Start menu on release
                    keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_EMOJI, 0, 0);
                }
                return 1;
            }
            // Win+X: our power-user menu (the one Start's right click opens); Explorer's needs its own taskbar, which is hidden
            if is(Action::BarPowerMenu) {
                if down0 {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_X, 0, 0);
                }
                return 1;
            }
            let down = w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize;
            let bar = BAR.load(Relaxed) as HWND;
            // Alt+Tab: our own switcher. Without explorer Windows only flips to the next window blindly, and a fullscreen
            // game often takes the focus straight back.
            if k.vkCode == VK_TAB as u32 && k.flags & LLKHF_ALTDOWN != 0 && GetAsyncKeyState(VK_CONTROL as i32) >= 0 {
                if down {
                    SWITCHING.store(true, Relaxed);
                    PostMessageW(bar, ALT_TAB, (GetAsyncKeyState(VK_SHIFT as i32) < 0) as usize, 0);
                }
                return 1;
            }
            if SWITCHING.load(Relaxed) {
                if k.vkCode == VK_ESCAPE as u32 && down {
                    SWITCHING.store(false, Relaxed);
                    PostMessageW(bar, ALT_UP, 1, 0);
                    return 1;
                }
                // the switcher owns these keys while open (they must not reach the app behind it, #92)
                if matches!(k.vkCode as u16, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_DELETE | VK_RETURN) {
                    if down {
                        match k.vkCode as u16 {
                            VK_LEFT | VK_UP => { PostMessageW(bar, ALT_TAB, 1, 0); }
                            VK_RIGHT | VK_DOWN => { PostMessageW(bar, ALT_TAB, 0, 0); }
                            VK_DELETE => { PostMessageW(bar, ALT_UP, 2, 0); }
                            _ => {
                                // Enter: switch now; the Alt release afterwards must not open the menu bar
                                SWITCHING.store(false, Relaxed);
                                PostMessageW(bar, ALT_UP, 0, 0);
                                keys(&[0xE8]);
                            }
                        }
                    }
                    return 1;
                }
                if matches!(k.vkCode as u16, VK_LMENU | VK_RMENU | VK_MENU) && !down {
                    SWITCHING.store(false, Relaxed);
                    keys(&[0xE8]); // the target app must not take the lone Alt release as "open the menu bar"
                    PostMessageW(bar, ALT_UP, 0, 0);
                }
            }
            if k.vkCode == VK_LWIN as u32 || k.vkCode == VK_RWIN as u32 {
                if down {
                    WIN_ALONE.store(true, Relaxed);
                } else if WIN_ALONE.swap(false, Relaxed) {
                    // A lone Win *release* is what opens Windows' own Start. An E8 sent from here used to be queued behind
                    // the release already being dispatched, so the shell sometimes saw no other key in time and opened its
                    // Start on top of ours. Swallow the real release and hand the shell an E8 and then a synthetic Win-up:
                    // it sees a key between down and up (so no Start), and the synthetic up still clears the Win key for
                    // everything else (our own hook skips it: injected). A Win+key chord never reaches here: the key down
                    // clears WIN_ALONE before the release.
                    let sent = win_release(k.vkCode as u16);
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_START, 0, 0);
                    if sent {
                        return 1; // not sent (UIPI, secure desktop): the real release must get through
                    }
                }
            } else if down {
                WIN_ALONE.store(false, Relaxed); // Win+something else: a shortcut, not a Start press
            }
        }
    }
    CallNextHookEx(null_mut(), n, w, l)
}

#[cfg(test)]
mod tests {
    use super::{index_in, stuck_win, win_down_after};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_RWIN};

    #[test]
    fn only_a_released_win_key_is_stuck() {
        assert_eq!(stuck_win(0, 1), 1);
        assert_eq!(stuck_win(1, 1), 0); // really held
        assert_eq!(stuck_win(2, 3), 1);
        assert_eq!(stuck_win(1, 0), 0); // Windows cannot say (an elevated app in front)
    }

    #[test]
    fn win_down_clears_on_release_and_win_l() {
        let m = win_down_after(0, VK_LWIN as u32, true);
        assert_eq!(m, 1);
        assert_eq!(win_down_after(m, b'E' as u32, true), 1);
        assert_eq!(win_down_after(m, b'L' as u32, true), 0); // Win+L goes to Secure Desktop
        assert_eq!(win_down_after(0, b'L' as u32, true), 0);
        let both = win_down_after(m, VK_RWIN as u32, true);
        assert_eq!(win_down_after(both, VK_LWIN as u32, false), 2);
    }

    #[test]
    fn finds_desktop_index() {
        let ids = [[1u8; 16], [2; 16], [3; 16]].concat();
        assert_eq!(index_in(&ids, &[2; 16]), Some((1, 3)));
        assert_eq!(index_in(&ids, &[9; 16]), None);
    }
}

// ---------- drawing ----------
