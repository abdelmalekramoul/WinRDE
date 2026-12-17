//! rust-explorer: Ctrl+Z — the stack of file operations made through this window that can be undone
//! (rename, new folder / file, delete to the Recycle Bin, and paste when the destination is known).
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

const MAX: usize = 64;

pub(super) enum UndoAction {
    Rename { from: PathBuf, to: PathBuf }, // undo: to -> from
    Recycle(Vec<recycle::Item>), // undo: put the $R files back where they came from
    Created(PathBuf), // undo: remove a folder / empty file just made
    Move(Vec<(PathBuf, PathBuf)>), // (original, now): undo moves each back
    Copy(Vec<PathBuf>), // top-level items made by paste: undo deletes them
    Unsupported, // a finished operation we cannot reverse: stop Ctrl+Z here
}

thread_local! {
    static STACK: RefCell<Vec<UndoAction>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn record(action: UndoAction) {
    STACK.with_borrow_mut(|s| {
        s.push(action);
        if s.len() > MAX { s.remove(0); }
    });
}

pub(super) fn record_unsupported() { record(UndoAction::Unsupported); }

pub(super) fn record_created(path: &Path) { record(UndoAction::Created(path.to_path_buf())); }

pub(super) fn record_rename(from: &Path, new: &str) {
    if from.file_name().is_some_and(|n| n != std::ffi::OsStr::new(new)) {
        record(UndoAction::Rename { from: from.to_path_buf(), to: from.with_file_name(new) });
    }
}

/// `paths` moved / copied into `dir` by the shell; remembers the destinations when the result is unambiguous
/// (local paths, no name clash: the shell asks about those, so the new name is not known here).
pub(super) fn shell_paste(h: HWND, cut: bool, paths: &[PathBuf], dir: &Path) {
    let plan: Vec<(PathBuf, PathBuf)> = if jobs::clashes(paths, dir) {
        Vec::new()
    } else {
        paths.iter().filter_map(|p| p.file_name().map(|n| (p.clone(), dir.join(n)))).collect()
    };
    let r = sh::fileop(h, if cut { sh::Op::Move } else { sh::Op::Copy }, paths, &dir.to_path_buf());
    if r.is_ok() {
        if plan.len() == paths.len() && plan.iter().all(|(src, dst)| !same_path(src, dst) && fs::symlink_metadata(dst).is_ok()) {
            if cut { record(UndoAction::Move(plan)); }
            else { record(UndoAction::Copy(plan.into_iter().map(|(_, dst)| dst).collect())); }
        } else {
            record_unsupported();
        }
    }
}

/// Moves items into a folder through the shell and records the undo (drag onto a folder icon, a tab, ...).
pub(super) fn move_to(h: HWND, paths: &[PathBuf], dir: &Path) { shell_paste(h, true, paths, dir); }

/// Delete to the Recycle Bin through the shell, recording the bin entries that appeared for the undo.
/// The shell reports its own failures; this only remembers what it did.
pub(super) fn delete_to_bin(h: HWND, paths: &[PathBuf], dir: &Path) {
    let before: Vec<PathBuf> = recycle::list().into_iter().map(|it| it.info).collect();
    let r = sh::fileop(h, sh::Op::Delete, paths, &dir.to_path_buf());
    let fresh: Vec<recycle::Item> = recycle::list().into_iter()
        .filter(|it| !before.iter().any(|p| same_path(p, &it.info)) && paths.iter().any(|p| same_path(p, &it.orig)))
        .collect();
    if !fresh.is_empty() {
        record(UndoAction::Recycle(fresh));
    } else if r.is_ok() && paths.iter().any(|p| fs::symlink_metadata(p).is_err()) {
        record_unsupported(); // went somewhere we cannot put back (a phone, a permanent delete)
    }
}

/// Paths are compared the way NTFS does: ASCII case aside.
fn same_path(a: &Path, b: &Path) -> bool { a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) }

/// Removes a folder / empty file made by New folder / New text document, never anything that has been filled in since.
fn remove_created(path: &Path) -> Result<(), String> {
    let md = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if md.is_dir() {
        let empty = fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?.next().is_none();
        if !empty { return Err(tf!("Папка {} не пуста", "The folder {} is not empty", zh: "文件夹 {} 不为空", path.display())); }
        fs::remove_dir(path).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        if md.len() != 0 { return Err(tf!("Файл {} был изменён", "The file {} has been changed", zh: "文件 {} 已被修改", path.display())); }
        fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Moves the top-level items a paste moved back to their old places.
fn move_back(h: HWND, pairs: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    for (orig, cur) in pairs {
        if fs::symlink_metadata(orig).is_ok() {
            return Err(tf!("Уже существует: {}", "Already exists: {}", zh: "已存在：{}", orig.display()));
        }
        if fs::symlink_metadata(cur).is_err() {
            return Err(tf!("Перемещённый объект не найден: {}", "The moved item is no longer there: {}", zh: "找不到被移动的项目：{}", cur.display()));
        }
        let parent = orig.parent().ok_or_else(|| orig.display().to_string())?;
        if !parent.exists() { fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?; }
        sh::fileop(h, sh::Op::Move, std::slice::from_ref(cur), &parent.to_path_buf()).map_err(|e| e.message())?;
        if let (Some(cur_name), Some(orig_name)) = (cur.file_name(), orig.file_name()) {
            if cur_name != orig_name {
                let now = parent.join(cur_name);
                sh::rename(h, &now, &orig_name.to_string_lossy()).map_err(|e| e.message())?;
            }
        }
    }
    Ok(())
}

fn perform(h: HWND, action: &UndoAction) -> Result<(), String> {
    match action {
        UndoAction::Rename { from, to } => {
            let name = from.file_name().ok_or_else(|| from.display().to_string())?.to_string_lossy().into_owned();
            if fs::symlink_metadata(to).is_err() {
                return Err(tf!("Не найдено: {}", "Not found: {}", zh: "找不到：{}", to.display()));
            }
            sh::rename(h, to, &name).map_err(|e| e.message())
        }
        UndoAction::Recycle(items) => {
            let failed: Vec<String> = items.iter().filter_map(|it| recycle::restore(it).err().map(|e| format!("{}: {e}", it.orig.display()))).collect();
            if failed.is_empty() { Ok(()) } else { Err(tf!("Не удалось восстановить:\n{}", "Couldn't restore:\n{}", zh: "无法还原：\n{}", failed.join("\n"))) }
        }
        UndoAction::Created(path) => remove_created(path),
        UndoAction::Move(pairs) => move_back(h, pairs),
        UndoAction::Copy(created) => {
            let existing: Vec<PathBuf> = created.iter().filter(|p| fs::symlink_metadata(p).is_ok()).cloned().collect();
            if existing.is_empty() { return Ok(()); }
            let unused = PathBuf::new();
            sh::fileop(h, sh::Op::Delete, &existing, &unused).map_err(|e| e.message())
        }
        UndoAction::Unsupported => Err(t!("Это действие нельзя отменить", "This action can't be undone", zh: "此操作无法撤销").to_string()),
    }
}

/// Ctrl+Z: undo the last operation recorded by this window.
pub(super) fn undo_last(h: HWND) {
    if jobs::busy() {
        warn(h, t!("Дождитесь окончания текущей операции", "Wait for the current file operation to finish", zh: "请等待当前文件操作完成"));
        return;
    }
    let Some(action) = STACK.with_borrow_mut(|s| s.pop()) else { return; };
    if matches!(&action, UndoAction::Unsupported) {
        warn(h, t!("Это действие нельзя отменить", "This action can't be undone", zh: "此操作无法撤销"));
        return;
    }
    if let Err(text) = perform(h, &action) {
        record(action); // keep it for a retry after the obstacle is gone
        warn(h, &text);
    }
    reload(h);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_paths_ignore_ascii_case() {
        assert!(same_path(Path::new(r"C:\A\b"), Path::new(r"c:\a\B")));
        assert!(!same_path(Path::new(r"C:\a"), Path::new(r"C:\b")));
    }

    #[test]
    fn created_is_removed_only_while_empty() {
        let d = std::env::temp_dir().join(format!("rx-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let dir = d.join("new folder");
        fs::create_dir(&dir).unwrap();
        assert!(remove_created(&dir).is_ok() && !dir.exists());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("kept.txt"), "x").unwrap();
        assert!(remove_created(&dir).is_err() && dir.exists());
        let file = d.join("new.txt");
        fs::write(&file, "").unwrap();
        assert!(remove_created(&file).is_ok() && !file.exists());
        fs::write(&file, "text").unwrap();
        assert!(remove_created(&file).is_err() && file.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
