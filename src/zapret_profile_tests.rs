use super::*;
use tempfile::{TempDir, tempdir};

fn profile(data: &[u8]) -> (TempDir, PathBuf) {
    let root = tempdir().unwrap();
    let lists = root.path().join("lists");
    fs::create_dir(&lists).unwrap();
    fs::write(root.path().join("winws.exe"), b"fixture only").unwrap();
    let path = lists.join("list-exclude.txt");
    fs::write(&path, data).unwrap();
    (root, path)
}

fn count_files(path: &Path) -> usize {
    fs::read_dir(path.parent().unwrap()).unwrap().count()
}

// Windows CI sometimes runs as administrator. The production guard must still
// refuse profile operations in that case; Linux runs all transaction fixtures.
fn denied(root: &Path) -> bool {
    if user_context().is_err() {
        assert!(preview(root).is_err());
        return true;
    }
    false
}

#[test]
fn filters_only_the_two_bare_records_and_preserves_every_other_byte() {
    let input = "\u{feff} RiotGames.com\t\r\n# русский текст\n; riotcdn.net\nnotriotgames.com\nriotcdn.net # custom\r\n.RIOTCDN.NET\nriotcdn.net\nriotgames.com";
    let (bytes, count) = edit(input.as_bytes()).unwrap();
    assert_eq!(count, 3);
    assert_eq!(bytes, "\u{feff}# русский текст\n; riotcdn.net\nnotriotgames.com\nriotcdn.net # custom\r\n.RIOTCDN.NET\n".as_bytes());
    assert_eq!(edit(&bytes), Ok((bytes, 0)));
    assert_eq!(edit(b"riotcdn.net"), Ok((Vec::new(), 1)));
    assert_eq!(edit(b"").unwrap().1, 0);
}

#[test]
fn rejects_partial_records_unsupported_encoding_and_oversize_lists() {
    for input in [
        &b"riotcdn.net\rmalformed"[..],
        b"\x00r\x00i",
        b"\xff\xfe",
        b"\x1a",
    ] {
        assert!(edit(input).is_err());
    }
    assert!(edit(&vec![b'a'; (MAX_LIST + 1) as usize]).is_err());
}

#[test]
fn preview_then_apply_then_undo_preserves_profile_and_non_target_files() {
    let bytes = b"\xef\xbb\xbfmy-setting\nriotgames.com\r\nriotcdn.net\r\nmanual";
    let (root, path) = profile(bytes);
    if denied(root.path()) {
        return;
    }
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::rename(root.path().join("winws.exe"), bin.join("winws2.exe")).unwrap();
    let other = path.with_file_name("other.txt");
    fs::write(&other, "keep").unwrap();
    let plan = preview(root.path()).unwrap();
    assert_eq!(plan.count, 2);
    assert_eq!(plan.path, path);
    assert_eq!(count_files(&path), 2);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let receipt = apply(&plan).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbfmy-setting\nmanual");
    assert_eq!(fs::read(&receipt.backup).unwrap(), bytes);
    assert_eq!(preview(root.path()).unwrap().count, 0);
    assert!(apply(&plan).is_err());
    assert_eq!(count_files(&path), 3);
    undo(&receipt).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert_eq!(fs::read(&receipt.backup).unwrap(), bytes);
    assert!(undo(&receipt).is_err());
    assert_eq!(count_files(&path), 3);
}

#[test]
fn no_op_creates_no_files_and_refuses_foreign_folders() {
    let (root, path) = profile(b"example.org\n");
    if denied(root.path()) {
        return;
    }
    let plan = preview(root.path()).unwrap();
    assert_eq!(plan.count, 0);
    assert!(apply(&plan).is_err());
    assert_eq!(count_files(&path), 1);
    assert!(preview(Path::new("relative")).is_err());
    fs::remove_file(root.path().join("winws.exe")).unwrap();
    assert!(preview(root.path()).is_err());
    fs::write(root.path().join("winws.exe"), b"").unwrap();
    assert!(preview(root.path()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"example.org\n");
}

#[test]
fn changed_or_replaced_after_preview_never_overwrites_or_creates_a_backup() {
    let bytes = b"riotcdn.net\n";
    let (root, path) = profile(bytes);
    if denied(root.path()) {
        return;
    }
    let plan = preview(root.path()).unwrap();
    fs::write(&path, "different").unwrap();
    assert!(apply(&plan).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"different");
    assert_eq!(count_files(&path), 1);
    fs::rename(&path, path.with_extension("other")).unwrap();
    fs::write(&path, bytes).unwrap();
    assert!(apply(&plan).is_err());
    assert_eq!(count_files(&path), 2);
}

#[test]
fn undo_rejects_later_edits_and_corrupt_or_swapped_backups() {
    for mode in 0..3 {
        let (root, path) = profile(b"riotcdn.net\nmanual\n");
        if denied(root.path()) {
            return;
        }
        let receipt = apply(&preview(root.path()).unwrap()).unwrap();
        match mode {
            0 => fs::write(&path, b"later").unwrap(),
            1 => fs::write(&receipt.backup, b"corrupt").unwrap(),
            _ => {
                let copy = receipt.backup.with_extension("old");
                fs::rename(&receipt.backup, &copy).unwrap();
                fs::copy(copy, &receipt.backup).unwrap();
            }
        }
        let before = fs::read(&path).unwrap();
        assert!(undo(&receipt).is_err());
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn rejects_hard_links_and_mutated_preview_destination() {
    let (root, path) = profile(b"riotgames.com");
    if denied(root.path()) {
        return;
    }
    let mut plan = preview(root.path()).unwrap();
    let alias = path.with_extension("alias");
    plan.path = alias.clone();
    assert!(apply(&plan).is_err());
    fs::hard_link(&path, &alias).unwrap();
    assert!(preview(root.path()).is_err());
    assert_eq!(fs::read(alias).unwrap(), b"riotgames.com");
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_parents_and_list() {
    use std::os::unix::fs::symlink;
    let (root, path) = profile(b"riotgames.com");
    let alien = tempdir().unwrap();
    let redirect = alien.path().join("redirect");
    symlink(root.path(), &redirect).unwrap();
    assert!(preview(&redirect).is_err());
    let lists = root.path().join("lists");
    let moved = root.path().join("real-lists");
    fs::rename(&lists, &moved).unwrap();
    symlink(&moved, &lists).unwrap();
    assert!(preview(root.path()).is_err());
    fs::remove_file(&lists).unwrap();
    fs::rename(&moved, &lists).unwrap();
    let actual = path.with_extension("real");
    fs::rename(&path, &actual).unwrap();
    symlink(actual, path).unwrap();
    assert!(preview(root.path()).is_err());
}

#[test]
fn displaced_different_editor_snapshot_is_retained_and_reported() {
    let (root, path) = profile(b"riotgames.com\n");
    if denied(root.path()) {
        return;
    }
    let approved = read_snapshot(&path).unwrap();
    let previous = path.with_extension("previous");
    fs::write(&previous, b"concurrent editor change").unwrap();
    let error = check_displaced(&previous, &approved.stamp).unwrap_err();
    assert!(error.contains("previous"));
    assert_eq!(fs::read(&previous).unwrap(), b"concurrent editor change");
}
