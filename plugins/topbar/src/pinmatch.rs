//! Which pin a window belongs to: the rule that puts a window on a pinned button, kept apart from the Win32 code so it
//! also compiles and tests on the host (`rustc --test plugins/topbar/src/pinmatch.rs`).

/// One pin of the window's executable: its index in the bar's pin list and the AppUserModelID its shortcut carries
/// (lower-case, "" when it has none).
pub(crate) type PinKey<'a> = (usize, &'a str);

/// The pin a window belongs to, if any. `pins` are the pins of the window's executable in bar order; `claimed` remembers
/// which AUMID-less pins already stand for a window's AppUserModelID in this pass.
pub(crate) fn pick_pin(pins: &[PinKey], claimed: &mut Vec<(usize, String)>, id: &str) -> Option<usize> {
    if let Some((i, _)) = pins.iter().find(|(_, a)| !id.is_empty() && *a == id) {
        return Some(*i);
    }
    if id.is_empty() {
        return pins.iter().find(|(_, a)| a.is_empty()).map(|(i, _)| *i);
    }
    // A pin without an AppUserModelID cannot tell web apps apart: it stands for one of them only, and the next
    // different one gets its own button instead of joining it (#508).
    if let Some((i, _)) = claimed.iter().find(|(_, a)| a == id) {
        return Some(*i);
    }
    let free = pins.iter().find(|(i, a)| a.is_empty() && !claimed.iter().any(|(c, _)| c == i)).map(|(i, _)| *i)?;
    claimed.push((free, id.to_string()));
    Some(free)
}

/// `...\msedge_proxy.exe` as `...\msedge.exe`: a browser's taskbar shortcut starts its launcher, which runs the browser
/// itself from the same folder, so the window never carries the launcher's name. Other paths are left as they are.
fn without_proxy(path: &str) -> String {
    let (dir, file) = path.rsplit_once('\\').unwrap_or(("", path));
    match file.strip_suffix("_proxy.exe") {
        Some(stem) if !stem.is_empty() => format!("{dir}{}{stem}.exe", if dir.is_empty() { "" } else { "\\" }),
        _ => path.to_string(),
    }
}

/// Whether a window of `exe` belongs to a pin whose shortcut points at `target` (both lower-case full paths): the same
/// program under another launcher name (Edge, Chrome and other Chromium browsers: `*_proxy.exe`) or under another
/// spelling of its install folder (`Program Files` against `Program Files (x86)`, an 8.3 short name): the last four
/// path parts agree, e.g. `microsoft\edge\application\msedge.exe`.
pub(crate) fn same_program(target: &str, exe: &str) -> bool {
    if target.is_empty() || exe.is_empty() {
        return false;
    }
    let t = without_proxy(target);
    if t == exe {
        return true;
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (t.split('\\').collect(), exe.split('\\').collect());
    a.len() >= 4 && b.len() >= 4 && a[a.len() - 4..] == b[b.len() - 4..]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two web apps of one browser, neither pin carrying an AppUserModelID: each window must get a button of its own
    /// instead of both collapsing into the first pin (#508).
    #[test]
    fn web_apps_of_one_browser_do_not_share_a_pin() {
        let pins = [(0, ""), (1, "")];
        let mut claimed = Vec::new();
        assert_eq!(pick_pin(&pins, &mut claimed, "brave_webapp_a"), Some(0));
        assert_eq!(pick_pin(&pins, &mut claimed, "brave_webapp_b"), Some(1));
    }

    /// One pin cannot stand for two different web apps: the second one stays a button of its own.
    #[test]
    fn one_pin_takes_only_one_unknown_web_app() {
        let pins = [(0, "")];
        let mut claimed = Vec::new();
        assert_eq!(pick_pin(&pins, &mut claimed, "webapp_a"), Some(0));
        assert_eq!(pick_pin(&pins, &mut claimed, "webapp_b"), None);
    }

    /// Several windows of the same web app stay together on the pin they already claimed.
    #[test]
    fn windows_of_the_same_web_app_share_their_pin() {
        let pins = [(0, ""), (1, "")];
        let mut claimed = Vec::new();
        assert_eq!(pick_pin(&pins, &mut claimed, "webapp_a"), Some(0));
        assert_eq!(pick_pin(&pins, &mut claimed, "webapp_a"), Some(0));
    }

    /// A pin that carries the window's own AppUserModelID still wins, AUMID-less pins or not.
    #[test]
    fn an_exact_app_id_still_wins() {
        let pins = [(0, ""), (1, "exact")];
        let mut claimed = Vec::new();
        assert_eq!(pick_pin(&pins, &mut claimed, "exact"), Some(1));
    }

    /// Windows without an AppUserModelID keep grouping on the first AUMID-less pin: two Notepad windows, one button.
    #[test]
    fn windows_without_an_app_id_keep_grouping() {
        let pins = [(0, "")];
        let mut claimed = Vec::new();
        assert_eq!(pick_pin(&pins, &mut claimed, ""), Some(0));
        assert_eq!(pick_pin(&pins, &mut claimed, ""), Some(0));
    }

    /// A pin that belongs to another app is never taken by a window with an AppUserModelID.
    #[test]
    fn a_pin_with_another_app_id_never_takes_it() {
        let pins = [(0, "other")];
        let mut claimed = Vec::new();
        assert_eq!(pick_pin(&pins, &mut claimed, "mine"), None);
    }

    #[test]
    fn a_browsers_launcher_pin_takes_the_browsers_window() {
        let edge = r"c:\program files (x86)\microsoft\edge\application\msedge.exe";
        assert!(same_program(r"c:\program files (x86)\microsoft\edge\application\msedge_proxy.exe", edge));
        assert!(same_program(r"c:\program files\google\chrome\application\chrome_proxy.exe", r"c:\program files\google\chrome\application\chrome.exe"));
    }

    #[test]
    fn the_same_install_under_another_folder_spelling_is_one_program() {
        assert!(same_program(r"c:\program files\microsoft\edge\application\msedge.exe", r"c:\program files (x86)\microsoft\edge\application\msedge.exe"));
        assert!(same_program(r"c:\progra~2\microsoft\edge\application\msedge_proxy.exe", r"c:\program files (x86)\microsoft\edge\application\msedge.exe"));
    }

    #[test]
    fn different_programs_never_match() {
        let edge = r"c:\program files (x86)\microsoft\edge\application\msedge.exe";
        assert!(!same_program(r"c:\program files\google\chrome\application\chrome_proxy.exe", edge));
        assert!(!same_program(r"c:\windows\notepad.exe", r"c:\windows\system32\notepad.exe")); // too short a tail to be sure
        assert!(!same_program("", edge));
        assert!(!same_program(edge, ""));
        assert!(!same_program(r"c:\a\b\c\_proxy.exe", r"c:\a\b\c\x.exe"));
    }
}
