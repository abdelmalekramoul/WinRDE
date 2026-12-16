//! Ctrl+Shift+C "Copy as path": what goes on the clipboard, and which key press means which clipboard action.

use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ClipAction { Copy, Cut, CopyPath }

/// What a Ctrl (or Ctrl+Shift) key press in the file list means. None: not a clipboard shortcut.
pub fn clip_action(vk: u32, ctrl: bool, shift: bool) -> Option<ClipAction> {
    if !ctrl { return None; }
    match vk {
        0x43 if shift => Some(ClipAction::CopyPath), // Ctrl+Shift+C, Explorer's "Copy as path"
        0x43 => Some(ClipAction::Copy),
        0x58 => Some(ClipAction::Cut), // Shift does not change cut, as before
        _ => None,
    }
}

/// The clipboard text of "Copy as path": every path quoted, one per line, like Explorer.
pub fn clipboard_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf { PathBuf::from(s) }

    #[test]
    fn ctrl_shift_c_is_copy_path() {
        assert_eq!(clip_action(0x43, true, true), Some(ClipAction::CopyPath));
    }

    #[test]
    fn plain_ctrl_c_and_x_stay_copy_and_cut() {
        assert_eq!(clip_action(0x43, true, false), Some(ClipAction::Copy));
        assert_eq!(clip_action(0x58, true, false), Some(ClipAction::Cut));
        assert_eq!(clip_action(0x58, true, true), Some(ClipAction::Cut));
    }

    #[test]
    fn other_keys_are_not_clipboard_actions() {
        assert_eq!(clip_action(0x43, false, true), None); // no Ctrl
        assert_eq!(clip_action(0x56, true, true), None); // Ctrl+Shift+V
    }

    #[test]
    fn one_quoted_path_per_line_like_explorer() {
        assert_eq!(clipboard_text(&[p("C:\\a.txt"), p("C:\\b c.txt")]), "\"C:\\a.txt\"\r\n\"C:\\b c.txt\"");
    }

    #[test]
    fn single_path_and_empty_selection() {
        assert_eq!(clipboard_text(&[p("D:\\dir\\file.zip")]), "\"D:\\dir\\file.zip\"");
        assert_eq!(clipboard_text(&[]), "");
    }
}
