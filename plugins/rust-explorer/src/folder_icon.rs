//! A folder's own icon, as its desktop.ini asks for it (#629).
//!
//! A folder shows a custom icon when its desktop.ini has an `IconResource=` (or
//! `IconFile=` + `IconIndex=`) entry under `[.ShellClassInfo]`. The desktop asks the shell for
//! every folder's icon, but only with `SHGFI_USEFILEATTRIBUTES`, which never opens the folder
//! and so never reads desktop.ini. This decides whether a folder asks for an icon, so the
//! caller can pay for a real shell lookup only then.

/// The text of a desktop.ini: UTF-16 with a BOM (what Windows itself writes), UTF-8 with a BOM,
/// or else the bytes as they are (the ANSI code page: every key looked at here is ASCII).
fn text(ini: &[u8]) -> String {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = ini.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, true)
    } else if let Some(rest) = ini.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, false)
    } else {
        String::from_utf8_lossy(ini.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(ini)).into_owned()
    }
}

/// True when `ini` (the raw bytes of a desktop.ini) asks for a custom folder icon.
pub fn has_custom_icon(ini: &[u8]) -> bool {
    let text = text(ini);
    let mut in_shell_class_info = false;
    let mut icon_file = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[') {
            in_shell_class_info = section.split(']').next().unwrap_or_default().trim().eq_ignore_ascii_case(".ShellClassInfo");
            continue;
        }
        if !in_shell_class_info {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('"').trim();
        if value.is_empty() {
            continue;
        }
        let key = key.trim();
        if key.eq_ignore_ascii_case("IconResource") {
            return true;
        }
        if key.eq_ignore_ascii_case("IconFile") {
            icon_file = true; // IconIndex is optional (0 when absent), so the file alone counts
        }
    }
    icon_file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16le(s: &str) -> Vec<u8> {
        let mut v = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    #[test]
    fn icon_resource_in_a_utf16_desktop_ini() {
        let ini = utf16le("[.ShellClassInfo]\r\nIconResource=C:\\Icons\\folder.ico,0\r\n[ViewState]\r\nMode=\r\n");
        assert!(has_custom_icon(&ini));
    }

    #[test]
    fn plain_text_icon_resource() {
        assert!(has_custom_icon(b"[.ShellClassInfo]\nIconResource=C:\\Icons\\folder.ico,0\n"));
        assert!(has_custom_icon(b"[.ShellClassInfo]\r\nIconResource=\"C:\\Icons\\folder.ico\",1\r\n"));
    }

    #[test]
    fn icon_file_and_index() {
        assert!(has_custom_icon(b"[.ShellClassInfo]\nIconFile=%SystemRoot%\\system32\\shell32.dll\nIconIndex=3\n"));
        assert!(has_custom_icon(b"[.ShellClassInfo]\nIconFile=shell32.dll\n")); // index defaults to 0
    }

    #[test]
    fn keys_outside_the_shell_class_info_section_are_ignored() {
        assert!(!has_custom_icon(b"[ViewState]\nIconResource=C:\\Icons\\folder.ico,0\n"));
        assert!(!has_custom_icon(b"IconResource=C:\\Icons\\folder.ico,0\n"));
    }

    #[test]
    fn empty_values_and_other_keys_do_not_count() {
        assert!(!has_custom_icon(b"[.ShellClassInfo]\nIconResource=\n"));
        assert!(!has_custom_icon(b"[.ShellClassInfo]\nInfoTip=hello\n"));
        assert!(!has_custom_icon(b""));
    }

    #[test]
    fn section_and_key_case_do_not_matter() {
        assert!(has_custom_icon(b"[.shellclassinfo]\r\niconresource = C:\\i.ico, 2\r\n"));
    }

    #[test]
    fn a_utf8_bom_is_stripped() {
        let mut ini = vec![0xEF, 0xBB, 0xBF];
        ini.extend_from_slice(b"[.ShellClassInfo]\r\nIconResource=C:\\i.ico,0\r\n");
        assert!(has_custom_icon(&ini));
    }
}
