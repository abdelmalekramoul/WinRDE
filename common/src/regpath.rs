//! Per-user registry paths, independent of Win32: `reg.exe` arguments and
//! native registry calls both go through them.

pub const SID_ENV: &str = "WINRUST_SID";

pub fn valid_sid(s: &str) -> bool {
    s.starts_with("S-1-") && s.len() > 4 && s.chars().all(|c| c.is_ascii_digit() || c == '-' || c == 'S')
}

/// A registry key path aimed at the user `sid`: `HKCU\x` becomes `HKU\<sid>\x`. Anything else (HKLM, values, flags) is unchanged.
pub fn for_user(arg: &str, sid: &str) -> String {
    let rest = ["HKCU", "HKEY_CURRENT_USER"].iter().find_map(|p| arg.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with('\\')));
    rest.map_or_else(|| arg.to_string(), |r| format!("HKU\\{sid}{r}"))
}

/// `for_user` for a known SID, if it is a valid one; else `path` as it is.
pub fn aim(path: &str, sid: Option<&str>) -> String {
    sid.filter(|s| valid_sid(s)).map_or_else(|| path.to_string(), |s| for_user(path, s))
}

/// `for_user` for the SID the installer passed in the environment; the path as it is when it passed none.
pub fn user_path(path: &str) -> String {
    aim(path, std::env::var(SID_ENV).ok().as_deref())
}

/// `for_user` for every argument; the arguments as they are when no SID was passed.
pub fn user_args(args: &[&str]) -> Vec<String> {
    let sid = std::env::var(SID_ENV).ok().filter(|s| valid_sid(s));
    args.iter().map(|a| sid.as_deref().map_or_else(|| a.to_string(), |s| for_user(a, s))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aims_hkcu_at_the_given_user() {
        assert_eq!(for_user(r"HKCU\Software\X", "S-1-5-21-1-2-3-1001"), r"HKU\S-1-5-21-1-2-3-1001\Software\X");
        assert_eq!(for_user("HKEY_CURRENT_USER", "S-1-5-21-9"), r"HKU\S-1-5-21-9");
        assert_eq!(for_user(r"HKLM\SOFTWARE\X", "S-1-5-21-9"), r"HKLM\SOFTWARE\X");
        assert_eq!(for_user(r"HKCUX\a", "S-1-5-21-9"), r"HKCUX\a");
        assert_eq!(for_user("/v", "S-1-5-21-9"), "/v");
        assert!(valid_sid("S-1-5-21-1-2-3-1001") && !valid_sid("S-1-5-x; calc") && !valid_sid(""));
    }

    #[test]
    fn native_calls_follow_the_signed_in_user() {
        let sid = "S-1-5-21-1-2-3-1001";
        assert_eq!(aim(r"HKCU\Software\rs-shell", Some(sid)), format!(r"HKU\{sid}\Software\rs-shell"));
        assert_eq!(aim(r"HKCU\Software\rs-shell", None), r"HKCU\Software\rs-shell");
        assert_eq!(aim(r"HKCU\Software\rs-shell", Some("not a sid")), r"HKCU\Software\rs-shell");
        assert_eq!(aim(r"HKLM\SOFTWARE\X", Some(sid)), r"HKLM\SOFTWARE\X");
    }
}
