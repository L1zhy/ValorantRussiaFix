//! Manual compatibility for one explicitly selected, existing local profile.
//! Never discover drives, run a script, download a list or alter any other setting.
use crate::locale::text;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

const MAX_LIST: u64 = 4 * 1024 * 1024;
const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const BACKUP_PREFIX: &str = "list-exclude.txt.riotfix-";

#[derive(Clone, Debug)]
pub struct Preview {
    pub path: PathBuf,
    pub count: usize,
    root: PathBuf,
    before: Stamp,
}

#[derive(Clone, Debug)]
pub struct Receipt {
    pub path: PathBuf,
    pub backup: PathBuf,
    root: PathBuf,
    saved: Stamp,
    applied: Stamp,
}

// No file contents or untrusted strings are retained for rendering or logging.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Stamp {
    identity: (u64, u64),
    digest: [u8; 32],
}

struct Snapshot {
    _handle: File,
    bytes: Vec<u8>,
    stamp: Stamp,
}

struct Profile {
    // Keep parent directory handles open until the operation completes.
    _dirs: Vec<File>,
    path: PathBuf,
}

fn invalid() -> String {
    text(
        "Выбери папку установленного Zapret с программой и файлом lists/list-exclude.txt на локальном диске. Ссылки не поддерживаются.",
        "Select the installed Zapret folder with its program and lists/list-exclude.txt on a local disk. Links are not supported.",
    ).into()
}

fn conflict() -> String {
    text(
        "Файл, папка или копия изменились. Проверь профиль заново.",
        "The file, folder or backup changed. Check the profile again.",
    )
    .into()
}

fn write_error() -> String {
    text(
        "Запись не удалась. Проверь доступ к папке и закрой редактор списка.",
        "Write failed. Check folder permissions and close any editor using the list.",
    )
    .into()
}

fn user_context() -> Result<(), String> {
    #[cfg(windows)]
    if crate::windows::is_elevated().unwrap_or(true) {
        return Err(text(
            "Для работы с профилем запусти Riot Fix без прав администратора.",
            "Run Riot Fix without administrator privileges to work with a profile.",
        )
        .into());
    }
    Ok(())
}

pub fn preview(root: &Path) -> Result<Preview, String> {
    user_context()?;
    let profile = Profile::open(root)?;
    let old = read_snapshot(&profile.path)?;
    let (_, count) = edit(&old.bytes)?;
    Ok(Preview {
        path: profile.path,
        count,
        root: root.to_owned(),
        before: old.stamp,
    })
}

pub fn apply(plan: &Preview) -> Result<Receipt, String> {
    user_context()?;
    let profile = Profile::open(&plan.root)?;
    if plan.path != profile.path {
        return Err(conflict());
    }
    #[cfg(windows)]
    let _gate = writer_gate(&profile.path)?;
    let old = read_snapshot(&profile.path)?;
    if old.stamp != plan.before {
        return Err(conflict());
    }
    let (next, count) = edit(&old.bytes)?;
    if count == 0 || count != plan.count {
        return Err(conflict());
    }
    let (backup, saved) = backup(&profile.path, &old.bytes)?;
    let applied = publish(&profile.path, &old, &next)
        .map_err(|why| format!("{} {}: {}", why, text("Копия", "Backup"), backup.display()))?;
    Ok(Receipt {
        path: profile.path,
        backup,
        root: plan.root.clone(),
        saved: saved.stamp,
        applied,
    })
}

pub fn undo(receipt: &Receipt) -> Result<(), String> {
    user_context()?;
    let profile = Profile::open(&receipt.root)?;
    if receipt.path != profile.path
        || receipt.backup.parent() != profile.path.parent()
        || !receipt
            .backup
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| {
                s.starts_with(BACKUP_PREFIX)
                    && s.ends_with(".bak")
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
    {
        return Err(conflict());
    }
    #[cfg(windows)]
    let _gate = writer_gate(&profile.path)?;
    let current = read_snapshot(&profile.path)?;
    let saved = read_snapshot(&receipt.backup)?;
    if current.stamp != receipt.applied
        || saved.stamp != receipt.saved
        || edit(&saved.bytes)?.0 != current.bytes
    {
        return Err(conflict());
    }
    publish(&profile.path, &current, &saved.bytes)?;
    Ok(())
}

fn edit(original: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if original.len() as u64 > MAX_LIST
        || std::str::from_utf8(original).is_err()
        || original.iter().any(|b| *b < 32 && !b"\t\n\r".contains(b))
    {
        return Err(text(
            "Нужен обычный список UTF-8 размером до 4 МБ. Файл не изменён.",
            "Expected a plain UTF-8 list up to 4 MB. The file was not changed.",
        )
        .into());
    }
    let mut next = Vec::with_capacity(original.len());
    let mut count = 0;
    let body = if let Some(body) = original.strip_prefix(UTF8_BOM) {
        next.extend_from_slice(UTF8_BOM);
        body
    } else {
        original
    };
    for line in body.split_inclusive(|&b| b == b'\n') {
        let row = line
            .strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"))
            .unwrap_or(line);
        // Reject unsupported mixed control characters rather than treating two
        // physical records as one. Spaces/tabs around a bare entry are fine.
        if row.contains(&b'\r') {
            return Err(text(
                "Неподдерживаемый формат строк.",
                "Unsupported line endings.",
            )
            .into());
        }
        let entry = row.trim_ascii();
        if entry.eq_ignore_ascii_case(b"riotgames.com")
            || entry.eq_ignore_ascii_case(b"riotcdn.net")
        {
            count += 1;
        } else {
            next.extend_from_slice(line);
        }
    }
    Ok((next, count))
}

impl Profile {
    fn open(root: &Path) -> Result<Self, String> {
        if !root.is_absolute()
            || root.file_name().is_none()
            || root
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(invalid());
        }
        #[cfg(windows)]
        local_drive(root)?;
        let lists = root.join("lists");
        let mut dirs = Vec::new();
        // Validate every ancestor before examining the next subdirectory.
        let mut parts: Vec<_> = lists.ancestors().collect();
        parts.reverse();
        for path in parts.into_iter().skip(1) {
            dirs.push(plain(path, true).map_err(|_| invalid())?);
        }
        let has_marker = |folder: &Path| {
            ["winws.exe", "winws2.exe"].iter().any(|name| {
                plain(&folder.join(name), false)
                    .and_then(|f| f.metadata())
                    .is_ok_and(|m| m.len() > 0)
            })
        };
        if !has_marker(root) {
            let bin = root.join("bin");
            dirs.push(plain(&bin, true).map_err(|_| invalid())?);
            if !has_marker(&bin) {
                return Err(invalid());
            }
        }
        Ok(Self {
            _dirs: dirs,
            path: lists.join("list-exclude.txt"),
        })
    }
}

#[cfg(windows)]
fn local_drive(root: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Prefix;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let mut parts = root.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(invalid());
        };
        let Some(name) = name.to_str() else {
            return Err(invalid());
        };
        let base = name
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        if name.ends_with(['.', ' '])
            || name
                .chars()
                .any(|c| c.is_control() || r#":*?"<>|"#.contains(c))
            || matches!(
                base.as_str(),
                "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
            )
            || ((base.starts_with("COM") || base.starts_with("LPT"))
                && base.chars().count() == 4
                && base.ends_with([
                    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                ]))
        {
            return Err(invalid());
        }
    }
    let drive: Vec<u16> = root
        .ancestors()
        .last()
        .ok_or_else(invalid)?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: NUL-terminated drive root, no UNC/device paths. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
        return Err(invalid());
    }
    Ok(())
}

fn plain(path: &Path, dir: bool) -> io::Result<File> {
    let bad = || io::Error::other("Expected a plain profile entry");
    let meta = fs::symlink_metadata(path)?;
    if (dir && !meta.is_dir()) || (!dir && !meta.is_file()) {
        return Err(bad());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(bad());
        }
        if dir {
            opts.access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        } else {
            opts.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if (dir && !meta.is_dir()) || (!dir && !meta.is_file()) {
        return Err(bad());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(bad());
        }
    }
    if !dir {
        identity(&file)?;
    }
    Ok(file)
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: a live file handle and an initialized, writable result structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.nNumberOfLinks != 1 {
        return Err(io::Error::other("Unexpected hard link count"));
    }
    Ok((
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let info = file.metadata()?;
    if info.nlink() != 1 {
        return Err(io::Error::other("Unexpected hard link count"));
    }
    Ok((info.dev(), info.ino()))
}

fn read_snapshot(path: &Path) -> Result<Snapshot, String> {
    let mut file = plain(path, false).map_err(|_| invalid())?;
    let id = identity(&file).map_err(|_| invalid())?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_LIST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_LIST {
        return Err(text("Список больше 4 МБ.", "List is larger than 4 MB.").into());
    }
    let stamp = Stamp {
        identity: id,
        digest: Sha256::digest(&bytes).into(),
    };
    Ok(Snapshot {
        _handle: file,
        bytes,
        stamp,
    })
}

fn stage(target: &Path, bytes: &[u8], suffix: &str) -> Result<tempfile::NamedTempFile, String> {
    let mut temp = tempfile::Builder::new()
        .prefix(BACKUP_PREFIX)
        .suffix(suffix)
        .tempfile_in(target.parent().ok_or_else(invalid)?)
        .map_err(|_| write_error())?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|_| write_error())?;
    Ok(temp)
}

fn backup(target: &Path, bytes: &[u8]) -> Result<(PathBuf, Snapshot), String> {
    let (file, path) = stage(target, bytes, ".bak")?
        .keep()
        .map_err(|_| write_error())?;
    let id = identity(&file).map_err(|_| write_error())?;
    drop(file);
    let saved = read_snapshot(&path)?;
    if saved.bytes != bytes || saved.stamp.identity != id {
        return Err(conflict());
    }
    Ok((path, saved))
}

#[cfg(windows)]
fn writer_gate(path: &Path) -> Result<File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    // Serialize cooperating windows. Never truncate or take over another lock.
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path.with_file_name("list-exclude.txt.riotfix.lock"))
        .map_err(|_| {
            text(
                "Список занят или недоступен для записи.",
                "The list is busy or not writable.",
            )
            .into()
        })
}

fn check_displaced(previous: &Path, expected: &Stamp) -> Result<(), String> {
    if !read_snapshot(previous).is_ok_and(|s| s.stamp == *expected) {
        return Err(format!(
            "{}: {}",
            text(
                "Список изменился при замене. Проверь текущее содержимое и предыдущий файл",
                "The list changed during replacement. Check the current and displaced files",
            ),
            previous.display()
        ));
    }
    Ok(())
}

fn publish(path: &Path, expected: &Snapshot, bytes: &[u8]) -> Result<Stamp, String> {
    let temp = stage(path, bytes, ".tmp")?;
    let id = identity(temp.as_file()).map_err(|_| write_error())?;
    // keep() also clears FILE_ATTRIBUTE_TEMPORARY on Windows before publishing.
    let (writer, tmp) = temp.keep().map_err(|_| write_error())?;
    drop(writer);
    let result = (|| {
        let staged = read_snapshot(&tmp)?;
        if staged.stamp.identity != id || staged.bytes != bytes {
            return Err(conflict());
        }
        let checked = read_snapshot(path)?;
        if checked.stamp != expected.stamp {
            return Err(conflict());
        }
        let previous = tmp.with_extension("previous");
        if !fs::symlink_metadata(&previous).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            return Err(conflict());
        }
        // ReplaceFileW requires exclusive access to the staged file. Capture
        // the actual displaced file: another editor may rename at the very
        // last moment, after we have validated the original.
        drop(staged);
        if replace(path, &tmp, &previous).is_err() {
            if fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                && check_displaced(&previous, &expected.stamp).is_ok()
            {
                #[cfg(windows)]
                restore_missing(path, &previous);
            }
            if read_snapshot(path).is_ok_and(|s| s.stamp == expected.stamp) {
                return Err(write_error());
            }
            return Err(format!(
                "{}: {}",
                text(
                    "Не удалось подтвердить замену. Проверь список и возможную копию",
                    "Replacement not confirmed. Inspect the list and any displaced copy",
                ),
                previous.display()
            ));
        }
        check_displaced(&previous, &expected.stamp)?;
        let installed = read_snapshot(path)?;
        if installed.bytes != bytes || installed.stamp.identity != id {
            return Err(format!(
                "{}: {}",
                text(
                    "Новая версия списка не подтверждена. Проверь предыдущий файл",
                    "Could not verify the new list. Inspect the displaced file",
                ),
                previous.display()
            ));
        }
        // Keep the durable, verified .bak. A second copy is only needed if
        // the captured file differs from the pre-approved original.
        if check_displaced(&previous, &expected.stamp).is_ok() {
            let _ = fs::remove_file(previous);
        }
        Ok(installed.stamp)
    })();
    if result.is_err()
        && plain(&tmp, false)
            .and_then(|f| identity(&f))
            .is_ok_and(|key| key == id)
    {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
fn restore_missing(path: &Path, previous: &Path) {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    // SAFETY: local NUL-terminated paths. No MOVEFILE_REPLACE_EXISTING:
    // never overwrite a new file from another editor.
    unsafe {
        MoveFileExW(
            wide(previous).as_ptr(),
            wide(path).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        );
    }
}

#[cfg(windows)]
fn replace(path: &Path, tmp: &Path, previous: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
    // SAFETY: three NUL-terminated local paths in the verified directory.
    if unsafe {
        ReplaceFileW(
            wide(path).as_ptr(),
            wide(tmp).as_ptr(),
            wide(previous).as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn replace(path: &Path, tmp: &Path, previous: &Path) -> io::Result<()> {
    // Fixture host: simulate the displaced file retained by ReplaceFileW.
    fs::hard_link(path, previous)?;
    if let Err(error) = fs::rename(tmp, path) {
        let _ = fs::remove_file(previous);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
#[path = "zapret_profile_tests.rs"]
mod tests;
