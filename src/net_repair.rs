//! Narrow, opt-in recovery of legacy Riot Fix entries. This module cannot
//! assign a new address, change DNS servers or write to a user-provided path.
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

const BOM: &[u8] = b"\xef\xbb\xbf";
const LIMIT: usize = 2 * 1024 * 1024;
const VOICE: &[u8] = b"euc-prod.pp.sgp.pvp.net";
const PERMISSIONS: &[u8] = b"permissions.sgp.pvp.net";
// Closed list from the 0.1.x network module. Never trust hostnames in logs,
// suffix matches, wildcard entries or a tag alone as proof of ownership.
const DOMAINS: &[&[u8]] = &[
    b"clientconfig.rpg.riotgames.com",
    b"auth.riotgames.com",
    b"authenticate.riotgames.com",
    b"entitlements.auth.riotgames.com",
    b"account.riotgames.com",
    b"api.account.riotgames.com",
    b"data.riotgames.com",
    b"riot-geo.pas.si.riotgames.com",
    b"sieve.services.riotcdn.net",
    b"valorant.secure.dyn.riotcdn.net",
    b"ks-foundation.secure.dyn.riotcdn.net",
    PERMISSIONS,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Connection,
    Voice,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Self::Connection => "connection",
            Self::Voice => "voice",
        }
    }

    fn known(self, host: &[u8]) -> bool {
        match self {
            Self::Voice => host.eq_ignore_ascii_case(VOICE),
            Self::Connection => DOMAINS.iter().any(|d| d.eq_ignore_ascii_case(host)),
        }
    }

    fn owns(self, host: &[u8], tag: &[u8]) -> bool {
        self.known(host)
            && match self {
                Self::Voice => tag == b"# riot-fix-voice",
                Self::Connection => {
                    tag == b"# riot-fix"
                        || (host.eq_ignore_ascii_case(PERMISSIONS)
                            && tag == b"# riot-fix-permissions-test")
                }
            }
    }
}

type Hash = [u8; 32];

fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

#[derive(Clone, Debug)]
pub struct Preview {
    pub scope: Scope,
    pub count: usize,
    /// An independent entry exists for a known host. Leave it untouched.
    pub manual_conflict: bool,
    before: Hash,
    after: Hash,
}

#[derive(Clone, Debug)]
pub struct Receipt {
    pub scope: Scope,
    pub backup: PathBuf,
    pub dns_flushed: bool,
    edit: Edit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Invalid,
    Unreadable,
    Unsafe,
    Drift,
    NoChange,
    Busy,
    Backup,
    Write,
    Unconfirmed,
    Cancelled,
    Denied,
    Cache,
    Game,
}

type ResultOf<T> = Result<T, Failure>;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Line {
    Managed,
    Manual,
    Unrelated,
}

fn classify(line: &[u8], scope: Scope) -> Line {
    let line = line.trim_ascii();
    let (entry, tag) = line.split_at(line.iter().position(|b| *b == b'#').unwrap_or(line.len()));
    let mut fields = entry
        .split(u8::is_ascii_whitespace)
        .filter(|f| !f.is_empty());
    let Some(address) = fields.next().and_then(|b| std::str::from_utf8(b).ok()) else {
        return Line::Unrelated;
    };
    let Some(host) = fields.next() else {
        return Line::Unrelated;
    };
    // Only the single-name IPv4 form ever emitted by the old writer.
    // Preserve aliases, comments, unknown names, IPv6 and tag lookalikes.
    if fields.clone().next().is_none()
        && address.parse::<Ipv4Addr>().is_ok()
        && entry.last().is_some_and(u8::is_ascii_whitespace)
        && scope.owns(host, tag)
    {
        Line::Managed
    } else if address.parse::<IpAddr>().is_ok()
        && std::iter::once(host)
            .chain(fields)
            .any(|h| scope.known(h.strip_suffix(b".").unwrap_or(h)))
    {
        Line::Manual
    } else {
        Line::Unrelated
    }
}

fn plan(data: &[u8], scope: Scope) -> ResultOf<(Preview, Vec<u8>)> {
    if data.len() > LIMIT
        || data
            .iter()
            .any(|b| b.is_ascii_control() && !matches!(*b, b'\t' | b'\n' | b'\r'))
        || data.starts_with(b"\xff\xfe")
        || data.starts_with(b"\xfe\xff")
    {
        return Err(Failure::Unsafe);
    }
    let body = data.strip_prefix(BOM).unwrap_or(data);
    let mut next = Vec::with_capacity(data.len());
    next.extend_from_slice(&data[..data.len() - body.len()]);
    let mut count = 0;
    let mut manual_conflict = false;
    for raw in body.split_inclusive(|b| *b == b'\n') {
        let line = raw.strip_suffix(b"\r\n").unwrap_or(raw);
        if line.contains(&b'\r') {
            return Err(Failure::Unsafe);
        }
        match classify(line, scope) {
            Line::Managed => {
                count += 1;
                continue;
            }
            Line::Manual => manual_conflict = true,
            Line::Unrelated => {}
        }
        next.extend_from_slice(raw);
    }
    let preview = Preview {
        scope,
        count,
        manual_conflict,
        before: digest(data),
        after: digest(&next),
    };
    Ok((preview, next))
}

// Only an enum, nonce and two byte digests cross the elevation boundary.
// No helper operation can supply hosts contents, a path or a command.
const HELPER: &str = "--riot-fix-system";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edit {
    scope: Scope,
    nonce: u128,
    before: Hash,
    after: Hash,
    undo: bool,
}

impl Edit {
    fn new(p: &Preview, nonce: u128) -> ResultOf<Self> {
        if p.count == 0 || p.before == p.after {
            return Err(Failure::NoChange);
        }
        Ok(Self {
            scope: p.scope,
            nonce,
            before: p.before,
            after: p.after,
            undo: false,
        })
    }

    fn backup_name(self) -> String {
        format!(
            "hosts.riot-fix-{}-{:032x}.bak",
            self.scope.label(),
            self.nonce
        )
    }

    fn calculate(self, original: &[u8]) -> ResultOf<Vec<u8>> {
        if digest(original) != self.before {
            return Err(Failure::Drift);
        }
        let (p, cleaned) = plan(original, self.scope)?;
        if p.count == 0 || p.after != self.after {
            return Err(Failure::Drift);
        }
        Ok(cleaned)
    }

    fn restore(self, live: &[u8], backup: &[u8]) -> ResultOf<()> {
        // A valid backup is not enough: its ONLY difference from the live
        // file must still be exactly the approved, scope-specific deletions.
        if digest(live) != self.after || self.calculate(backup)?.as_slice() != live {
            return Err(Failure::Drift);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    Flush,
    Hosts(Edit),
}

fn parse_hash(value: &str) -> Option<Hash> {
    if value.len() != 64 || !value.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(hash)
}

fn parse_command(args: &[OsString]) -> Option<ResultOf<Request>> {
    if args.first()? != HELPER {
        return None;
    }
    Some(parse_parameters(args).ok_or(Failure::Invalid))
}

fn parse_parameters(args: &[OsString]) -> Option<Request> {
    match args {
        [_, verb] if verb == "flush-cache" => Some(Request::Flush),
        [_, verb, section, nonce, before, after] => {
            let undo = match verb.to_str()? {
                "undo" => true,
                "clean" => false,
                _ => return None,
            };
            let scope = match section.to_str()? {
                "connection" => Scope::Connection,
                "voice" => Scope::Voice,
                _ => return None,
            };
            let hex = nonce.to_str()?;
            if hex.len() != 32 || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let nonce = u128::from_str_radix(hex, 16).ok()?;
            let before = parse_hash(before.to_str()?)?;
            let after = parse_hash(after.to_str()?)?;
            (before != after).then_some(Request::Hosts(Edit {
                scope,
                nonce,
                before,
                after,
                undo,
            }))
        }
        _ => None,
    }
}

impl Request {
    fn parameters(self) -> String {
        use std::fmt::Write;
        match self {
            Self::Flush => format!("{HELPER} flush-cache"),
            Self::Hosts(edit) => {
                let verb = if edit.undo { "undo" } else { "clean" };
                let mut args =
                    format!("{HELPER} {verb} {} {:032x}", edit.scope.label(), edit.nonce);
                for hash in [edit.before, edit.after] {
                    args.push(' ');
                    for byte in hash {
                        write!(args, "{byte:02x}").expect("writing to a string");
                    }
                }
                args
            }
        }
    }
}

fn is_game(value: &[u16]) -> bool {
    ["VALORANT.exe", "VALORANT-Win64-Shipping.exe"]
        .iter()
        .any(|name| {
            value.len() == name.len()
                && value.iter().zip(name.bytes()).all(|(&wide, ascii)| {
                    u8::try_from(wide).is_ok_and(|byte| byte.eq_ignore_ascii_case(&ascii))
                })
        })
}

// Compare each ordered access-control entry (ACE), not free ACL padding.
// Windows may mark a copied entry explicit rather than inherited. The
// INHERITED_ACE bit only records provenance; no other flag, mask, SID,
// condition, ACE type or ordering is ignored.
fn acl_entries(mut acl: Vec<u8>) -> ResultOf<Vec<u8>> {
    if acl.len() < 8 {
        return Err(Failure::Unsafe);
    }
    let count = u16::from_le_bytes([acl[4], acl[5]]);
    let mut at = 8;
    for _ in 0..count {
        let header = acl.get_mut(at..at + 4).ok_or(Failure::Unsafe)?;
        let len = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if len < 4 || !len.is_multiple_of(4) || at + len > acl.len() {
            return Err(Failure::Unsafe);
        }
        acl[at + 1] &= !0x10;
        at += len;
    }
    acl.truncate(at);
    acl[2..4].fill(0); // storage capacity, not an access right
    Ok(acl)
}

#[cfg(windows)]
pub use platform::{apply, dispatch_helper, flush_dns, preview, undo};

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::{locale::text, windows::is_elevated};
    use std::ffi::{OsStr, OsString};
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Component, Path, Prefix};
    use std::ptr::{null, null_mut};
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::{
        ERROR_CANCELLED, ERROR_NO_MORE_FILES, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetSecurityDescriptorControl,
        GetSecurityDescriptorDacl, IsValidAcl, IsValidSecurityDescriptor, SE_DACL_PROTECTED,
        SE_SELF_RELATIVE, SECURITY_ATTRIBUTES, SetSecurityDescriptorControl,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_TYPE_DISK, GetDriveTypeW, GetFileInformationByHandle, GetFileType,
        MOVEFILE_WRITE_THROUGH, MoveFileExW, ReplaceFileW,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_sys::core::w;

    #[link(name = "dnsapi")]
    unsafe extern "system" {
        fn DnsFlushResolverCache() -> i32;
    }

    impl Failure {
        fn message(self) -> String {
            match self {
                Self::Invalid | Self::Denied => text("Windows не разрешила действие. Диагностика по-прежнему доступна.", "Windows did not allow the operation. Diagnostics are still available."),
                Self::Unreadable => text("Не удалось прочитать системный файл hosts. Повтори проверку позже.", "Could not read the system hosts file. Try checking again later."),
                Self::Unsafe => text("Расположение, тип или формат файла не поддерживаются. Изменения не применены.", "Unsupported location, file type or format. No changes were applied."),
                Self::Drift => text("Файл изменился или копия не совпадает. Запусти новую проверку: чужие правки не откатываются.", "The file changed or its backup does not match. Check again; unrelated changes cannot be reverted."),
                Self::NoChange => text("Подходящих записей Riot Fix нет. Файл не менялся.", "No matching Riot Fix entries. The file is unchanged."),
                Self::Busy => text("Другой ремонт уже выполняется или файл занят. Повтори позже.", "Another repair is in progress or the file is in use. Try again later."),
                Self::Backup => text("Нельзя создать или подтвердить резервную копию. Ремонт остановлен.", "Unable to create or verify the backup. Repair stopped."),
                Self::Write => text("Не удалось заменить hosts. Исходный файл проверен, изменения не применены.", "Could not replace hosts. The original file was verified; no changes were applied."),
                Self::Unconfirmed => text("Не удалось подтвердить результат. Перед повтором проверь hosts и резервную копию.", "Result could not be verified. Check hosts and the backup before retrying."),
                Self::Cancelled => text("Запрос прав отменён. Изменения не применены.", "Elevation cancelled. No changes were applied."),
                Self::Game => text("Игра запущена или её закрытие не подтверждено. Выйди из VALORANT и повтори позже.", "The game is open or its status is unknown. Exit VALORANT and try again later."),
                Self::Cache => text("Windows не подтвердила очистку кэша DNS. Повтори позже.", "Windows could not confirm the DNS cache flush. Try later."),
            }.into()
        }
    }

    // A name-only snapshot is a conservative safety guard, not a match
    // detector. No process is opened, read from or terminated.
    fn game_closed() -> ResultOf<()> {
        // SAFETY: ToolHelp returns an owned snapshot on success; its
        // structure size must be initialized before the FirstW call.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(Failure::Game);
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            return Err(Failure::Game);
        }
        loop {
            let name = entry
                .szExeFile
                .split(|&v| v == 0)
                .next()
                .unwrap_or_default();
            if is_game(name) {
                return Err(Failure::Game);
            }
            if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
                return if io::Error::last_os_error().raw_os_error()
                    == Some(ERROR_NO_MORE_FILES as i32)
                {
                    Ok(())
                } else {
                    Err(Failure::Game)
                };
            }
        }
    }

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain([0]).collect()
    }

    fn system_dir() -> ResultOf<PathBuf> {
        let mut buf = vec![0_u16; 32768];
        // SAFETY: count matches writable buffer, truncation checked below.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return Err(Failure::Unsafe);
        }
        Ok(PathBuf::from(OsString::from_wide(&buf[..len])))
    }

    fn file_info(file: &File, directory: bool) -> ResultOf<BY_HANDLE_FILE_INFORMATION> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let handle = file.as_raw_handle();
        // SAFETY: file remains open, info is writable.
        if unsafe { GetFileType(handle) } != FILE_TYPE_DISK
            || unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
            || (!directory && info.nNumberOfLinks != 1)
        {
            return Err(Failure::Unsafe);
        }
        Ok(info)
    }

    /// Reject redirected locations, hold each checked ancestor without
    /// FILE_SHARE_DELETE until the operation (or launch) is complete.
    fn local_parents(file: &Path) -> ResultOf<Vec<File>> {
        let mut parts = file.parent().ok_or(Failure::Unsafe)?.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(Failure::Unsafe);
        };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
            return Err(Failure::Unsafe);
        }
        let root = file.ancestors().last().ok_or(Failure::Unsafe)?;
        let drive = wide(root.as_os_str());
        // SAFETY: root is a NUL-terminated drive root, DRIVE_FIXED = 3.
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
            return Err(Failure::Unsafe);
        }
        let mut path = root.to_path_buf();
        let mut held = Vec::new();
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(Failure::Unsafe);
            };
            path.push(name);
            let dir = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)
                .map_err(|_| Failure::Unsafe)?;
            file_info(&dir, true)?;
            held.push(dir);
        }
        Ok(held)
    }

    struct Location {
        path: PathBuf,
        _held: Vec<File>,
    }

    impl Location {
        fn system() -> ResultOf<Self> {
            let path = system_dir()?.join(r"drivers\etc\hosts");
            Ok(Self {
                _held: local_parents(&path)?,
                path,
            })
        }

        fn backup(&self, edit: Edit) -> PathBuf {
            self.path.with_file_name(edit.backup_name())
        }
    }

    /// No following final links, no simultaneous writer. ReplaceFileW needs
    /// read+delete sharing on its old file, but no open handle on its input.
    fn read(path: &Path) -> ResultOf<(File, Vec<u8>)> {
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| Failure::Unreadable)?;
        let info = file_info(&file, false)?;
        if info.nFileSizeHigh != 0 || info.nFileSizeLow as usize > LIMIT {
            return Err(Failure::Unsafe);
        }
        let mut data = Vec::with_capacity(info.nFileSizeLow as usize);
        std::io::Read::by_ref(&mut file)
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut data)
            .map_err(|_| Failure::Unreadable)?;
        if data.len() != info.nFileSizeLow as usize {
            return Err(Failure::Drift);
        }
        Ok((file, data))
    }

    struct Dacl {
        raw: Vec<u32>,
        entries: Vec<u8>,
        protected: bool,
    }

    impl Dacl {
        fn from_file(file: &File) -> ResultOf<Self> {
            let mut size = 0;
            let handle = file.as_raw_handle();
            // SAFETY: size query on the open, checked file handle. We do not
            // read the owner/SACL or modify the source security descriptor.
            unsafe {
                GetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION, null_mut(), 0, &mut size)
            };
            if !(20..=131072).contains(&size) {
                return Err(Failure::Backup);
            }
            let mut raw = vec![0_u32; (size as usize).div_ceil(4)];
            let sd = raw.as_mut_ptr().cast();
            let mut returned = 0;
            let mut control = 0;
            let mut revision = 0;
            let mut present = 0;
            let mut defaulted = 0;
            let mut acl = null_mut();
            // SAFETY: DWORD-aligned size-bounded buffer; Windows returns a
            // self-relative descriptor, so its DACL lives inside this buffer.
            let entries = unsafe {
                if GetKernelObjectSecurity(
                    handle,
                    DACL_SECURITY_INFORMATION,
                    sd,
                    size,
                    &mut returned,
                ) == 0
                    || returned > size
                    || IsValidSecurityDescriptor(sd) == 0
                    || GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
                    || control & SE_SELF_RELATIVE == 0
                    || GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0
                    || present == 0
                    || acl.is_null()
                    || IsValidAcl(acl) == 0
                {
                    return Err(Failure::Backup);
                }
                let len = usize::from((*acl).AclSize);
                let offset = (acl as usize)
                    .checked_sub(sd as usize)
                    .ok_or(Failure::Backup)?;
                if len < 8
                    || offset
                        .checked_add(len)
                        .is_none_or(|end| end > returned as usize)
                {
                    return Err(Failure::Backup);
                }
                acl_entries(std::slice::from_raw_parts(acl.cast::<u8>(), len).to_vec())?
            };
            Ok(Self {
                raw,
                entries,
                protected: control & SE_DACL_PROTECTED != 0,
            })
        }

        fn check(&self, file: &File, copy: bool) -> ResultOf<()> {
            let actual = Self::from_file(file)?;
            if self.entries != actual.entries || (copy || self.protected) && !actual.protected {
                return Err(Failure::Backup);
            }
            Ok(())
        }

        fn new_file(&self, path: &Path) -> ResultOf<File> {
            let mut copy = self.raw.clone();
            let sd = copy.as_mut_ptr().cast();
            // SAFETY: alter the in-memory copy only. Do not merge any newly
            // inherited grants from the etc directory when creating a copy.
            if unsafe { SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) }
                == 0
            {
                return Err(Failure::Backup);
            }
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let name = wide(path.as_os_str());
            // SAFETY: name and self-relative descriptor outlive CreateFileW.
            // CREATE_NEW refuses collisions. No sharing until verification.
            let raw = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    &sa,
                    CREATE_NEW,
                    FILE_FLAG_OPEN_REPARSE_POINT,
                    null_mut(),
                )
            };
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return Err(Failure::Backup);
            }
            let file = unsafe { File::from_raw_handle(raw) };
            file_info(&file, false)?;
            // No hosts data is written until the effective DACL is verified.
            self.check(&file, true)?;
            Ok(file)
        }
    }

    fn create(path: &Path, contents: &[u8], acl: &Dacl) -> ResultOf<()> {
        let mut file = acl.new_file(path)?;
        file.write_all(contents)
            .and_then(|()| file.sync_all())
            .map_err(|_| Failure::Backup)?;
        drop(file);
        let (saved, bytes) = read(path)?;
        acl.check(&saved, true)?;
        if bytes != contents {
            return Err(Failure::Backup);
        }
        Ok(())
    }

    fn replace(loc: &Location, live: &[u8], next: &[u8], edit: Edit, acl: &Dacl) -> ResultOf<()> {
        let stem = edit.backup_name();
        let verb = if edit.undo { "undo" } else { "clean" };
        let temp = loc.path.with_file_name(format!("{stem}.{verb}.tmp"));
        let displaced = loc.path.with_file_name(format!("{stem}.{verb}.previous"));
        if !matches!(displaced.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(Failure::Busy);
        }
        create(&temp, next, acl)?;
        let result = (|| {
            let dst = wide(loc.path.as_os_str());
            let src = wide(temp.as_os_str());
            let undo = wide(displaced.as_os_str());
            game_closed()?;
            // Revalidate both sides just before committing. Never write an
            // unchecked old snapshot on failure/timeout. The displaced file
            // captures any external replacement during the final rename.
            let (guard, current) = read(&loc.path)?;
            acl.check(&guard, false)?;
            let (temp_guard, staged) = read(&temp)?;
            acl.check(&temp_guard, true)?;
            drop(temp_guard);
            if current != live || staged != next {
                return Err(Failure::Drift);
            }
            // SAFETY: fixed, local, NUL-terminated paths; preserve ACLs and
            // attributes. A unique backup of the displaced file is requested
            // in addition to the verified pre-write copy.
            let ok = unsafe {
                ReplaceFileW(dst.as_ptr(), src.as_ptr(), undo.as_ptr(), 0, null(), null())
            };
            if ok == 0 {
                // In the rare partial-move failure Windows may have renamed
                // the old file already. Move it back ONLY to an absent path,
                // never replacing another edit. Otherwise leave both copies.
                if matches!(loc.path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
                    && read(&displaced).is_ok_and(|(_, bytes)| bytes == live)
                {
                    // SAFETY: no MOVEFILE_REPLACE_EXISTING.
                    unsafe {
                        MoveFileExW(undo.as_ptr(), dst.as_ptr(), MOVEFILE_WRITE_THROUGH);
                    }
                }
                return if read(&loc.path).is_ok_and(|(_, bytes)| bytes == live) {
                    Err(Failure::Write)
                } else {
                    Err(Failure::Unconfirmed)
                };
            }
            if !read(&displaced).is_ok_and(|(_, bytes)| bytes == live)
                || !read(&loc.path)
                    .is_ok_and(|(file, bytes)| bytes == next && acl.check(&file, false).is_ok())
            {
                return Err(Failure::Unconfirmed);
            }
            let _ = std::fs::remove_file(displaced);
            Ok(())
        })();
        if result.is_err() && read(&temp).is_ok_and(|(_, bytes)| bytes == next) {
            let _ = std::fs::remove_file(temp);
        }
        result
    }

    fn commit(edit: Edit) -> ResultOf<()> {
        let loc = Location::system()?;
        // Cross-process gate; the temporary lock is deleted on handle close,
        // including a crash. Never open or truncate a pre-existing lock.
        let _lock = OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(loc.path.with_file_name("hosts.riot-fix.lock"))
            .map_err(|_| Failure::Busy)?;
        let (live_guard, live) = read(&loc.path)?;
        let acl = Dacl::from_file(&live_guard)?;
        let backup = loc.backup(edit);
        if edit.undo {
            let (backup_guard, original) = read(&backup).map_err(|_| Failure::Backup)?;
            acl.check(&backup_guard, true)?;
            edit.restore(&live, &original)?;
            replace(&loc, &live, &original, edit, &acl)?;
        } else {
            let cleaned = edit.calculate(&live)?;
            create(&backup, &live, &acl)?;
            let (backup_guard, saved) = read(&backup).map_err(|_| Failure::Backup)?;
            acl.check(&backup_guard, true)?;
            edit.restore(&cleaned, &saved)?;
            replace(&loc, &live, &cleaned, edit, &acl)?;
        }
        Ok(())
    }

    // Distinct non-zero result codes prevent an unrelated clean exit being
    // mistaken for a completed action. DNS failure is a *partial* result.
    const DONE: u8 = 70;
    const FILE_ONLY: u8 = 71;
    const REJECTED: u8 = 72;
    const DRIFT: u8 = 73;
    const COPY: u8 = 74;
    const NO_WRITE: u8 = 75;
    const UNSURE: u8 = 76;
    const LOCKED: u8 = 77;
    const CACHE_FAILED: u8 = 78;
    const GAME_OPEN: u8 = 79;

    fn handle(req: Request) -> u8 {
        if !is_elevated().unwrap_or(false) {
            return REJECTED;
        }
        if game_closed().is_err() {
            return GAME_OPEN;
        }
        if let Request::Hosts(edit) = req {
            match commit(edit) {
                Ok(()) => {}
                Err(Failure::Drift | Failure::NoChange) => return DRIFT,
                Err(Failure::Backup) => return COPY,
                Err(Failure::Busy) => return LOCKED,
                Err(Failure::Game) => return GAME_OPEN,
                Err(Failure::Write) => return NO_WRITE,
                Err(Failure::Unconfirmed) => return UNSURE,
                Err(_) => return REJECTED,
            }
        }
        // SAFETY: Windows DNS Client API, no command line or external files.
        match (unsafe { DnsFlushResolverCache() } != 0, req) {
            (true, _) => DONE,
            (false, Request::Flush) => CACHE_FAILED,
            (false, Request::Hosts(_)) => FILE_ONLY,
        }
    }

    pub fn dispatch_helper() -> Option<u8> {
        let args: Vec<_> = std::env::args_os().skip(1).take(7).collect();
        parse_command(&args).map(|result| result.map_or(REJECTED, handle))
    }

    fn invoke(req: Request) -> ResultOf<bool> {
        game_closed()?;
        let exe = std::env::current_exe().map_err(|_| Failure::Denied)?;
        let _held = local_parents(&exe)?;
        let exe_guard = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&exe)
            .map_err(|_| Failure::Denied)?;
        file_info(&exe_guard, false)?;
        let program = wide(exe.as_os_str());
        let params = wide(OsStr::new(&req.parameters()));
        let directory = wide(system_dir()?.as_os_str());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: program.as_ptr(),
            lpParameters: params.as_ptr(),
            lpDirectory: directory.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // A fresh worker thread invokes the shell; some shell extensions
        // require COM. Balance both S_OK and S_FALSE on this same thread.
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        if unsafe { CoInitializeEx(null(), flags) } < 0 {
            return Err(Failure::Denied);
        }
        // SAFETY: only the current executable is launched, with fixed/hex
        // arguments. All buffers outlive ShellExecuteExW and hProcess is owned.
        let launched = unsafe { ShellExecuteExW(&mut info) };
        let launch_error = io::Error::last_os_error().raw_os_error();
        unsafe { CoUninitialize() };
        if launched == 0 {
            return Err(if launch_error == Some(ERROR_CANCELLED as i32) {
                Failure::Cancelled
            } else {
                Failure::Denied
            });
        }
        if info.hProcess.is_null() {
            return Err(Failure::Unconfirmed);
        }
        let child = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        let mut code = 0;
        // SAFETY: worker thread only; do not timeout and tell the user that an
        // in-flight privileged operation has already failed or completed.
        if unsafe { WaitForSingleObject(child.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0
            || unsafe { GetExitCodeProcess(child.as_raw_handle(), &mut code) } == 0
        {
            return Err(Failure::Unconfirmed);
        }
        match u8::try_from(code).map_err(|_| Failure::Unconfirmed)? {
            DONE => Ok(true),
            FILE_ONLY if matches!(req, Request::Hosts(_)) => Ok(false),
            DRIFT => Err(Failure::Drift),
            COPY => Err(Failure::Backup),
            NO_WRITE => Err(Failure::Write),
            LOCKED => Err(Failure::Busy),
            REJECTED => Err(Failure::Denied),
            CACHE_FAILED => Err(Failure::Cache),
            GAME_OPEN => Err(Failure::Game),
            _ => Err(Failure::Unconfirmed),
        }
    }

    pub fn preview(scope: Scope) -> Result<Preview, String> {
        let loc = Location::system().map_err(Failure::message)?;
        let (_, data) = read(&loc.path).map_err(Failure::message)?;
        plan(&data, scope).map(|p| p.0).map_err(Failure::message)
    }

    fn verify(loc: &Location, edit: Edit) -> ResultOf<()> {
        let (_, live) = read(&loc.path)?;
        let (_, backup) = read(&loc.backup(edit))?;
        let expected = edit.calculate(&backup)?;
        if (!edit.undo && live == expected) || (edit.undo && live == backup) {
            Ok(())
        } else {
            Err(Failure::Unconfirmed)
        }
    }

    fn transact(edit: Edit) -> Result<(PathBuf, bool), String> {
        let loc = Location::system().map_err(Failure::message)?;
        let backup = loc.backup(edit);
        let unsure = || format!("{} {}", Failure::Unconfirmed.message(), backup.display());
        let flushed = match invoke(Request::Hosts(edit)) {
            Ok(value) => value,
            Err(Failure::Unconfirmed) => return Err(unsure()),
            Err(other) => return Err(other.message()),
        };
        verify(&loc, edit).map_err(|_| unsure())?;
        Ok((backup, flushed))
    }

    pub fn apply(preview: &Preview) -> Result<Receipt, String> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Failure::Invalid.message())?
            .as_nanos();
        let edit = Edit::new(preview, nonce).map_err(Failure::message)?;
        let (backup, dns_flushed) = transact(edit)?;
        Ok(Receipt {
            scope: edit.scope,
            edit,
            backup,
            dns_flushed,
        })
    }

    pub fn undo(receipt: &Receipt) -> Result<bool, String> {
        let edit = Edit {
            undo: true,
            ..receipt.edit
        };
        if edit.scope != receipt.scope {
            return Err(Failure::Invalid.message());
        }
        transact(edit).map(|(_, flushed)| flushed)
    }

    pub fn flush_dns() -> Result<(), String> {
        invoke(Request::Flush).map(|_| ()).map_err(Failure::message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GAME_LINE: &[u8] = b"192.0.2.1 auth.riotgames.com # riot-fix\r\n";
    const VOICE_LINE: &[u8] = b"192.0.2.4 euc-prod.pp.sgp.pvp.net # riot-fix-voice\n";
    const MANUAL_LINE: &[u8] = b"198.51.100.1 auth.riotgames.com # manual entry";
    const UNKNOWN: &[u8] = b"203.0.113.1 unrelated.example # riot-fix\r\n";

    #[test]
    fn copied_dacl_cannot_expand_grants_or_accept_truncation() {
        let sample = vec![2, 0, 16, 0, 1, 0, 0, 0, 0, 16, 8, 0, 1, 0, 0, 0];
        let reference = acl_entries(sample.clone()).unwrap();
        let mut copied = sample.clone();
        copied[9] = 0; // inheritance provenance has no access semantics
        assert_eq!(acl_entries(copied.clone()).unwrap(), reference);
        for at in [8, 9, 12, 14] {
            let mut tampered = copied.clone();
            tampered[at] ^= 1;
            assert_ne!(acl_entries(tampered).unwrap(), reference);
        }
        for truncated in [0, 7, 8, 11, 15] {
            assert_eq!(
                acl_entries(sample[..truncated].to_vec()),
                Err(Failure::Unsafe)
            );
        }
    }

    #[test]
    fn scopes_are_distinct_and_byte_preserving() {
        let data = [BOM, GAME_LINE, VOICE_LINE, UNKNOWN, MANUAL_LINE].concat();
        for (scope, remaining, manual) in [
            (Scope::Connection, VOICE_LINE, true),
            (Scope::Voice, GAME_LINE, false),
        ] {
            let (p, next) = plan(&data, scope).unwrap();
            assert_eq!(p.scope, scope);
            assert_eq!(p.count, 1);
            assert_eq!(p.manual_conflict, manual);
            assert_eq!(next, [BOM, remaining, UNKNOWN, MANUAL_LINE].concat());
            let (again, duplicate) = plan(&next, scope).unwrap();
            assert_eq!(again.count, 0);
            assert_eq!(duplicate, next);
            assert_eq!(Edit::new(&again, 1), Err(Failure::NoChange));
        }
    }

    #[test]
    fn no_implicit_ownership_by_tag_name_suffix_or_alias() {
        let bytes = b"# 192.0.2.4 auth.riotgames.com # riot-fix\n\
            ::1 auth.riotgames.com # riot-fix\n\
            192.0.2.4 auth.riotgames.com. # riot-fix\n\
            192.0.2.4 auth.riotgames.com alias.test # riot-fix\n\
            192.0.2.4 auth.riotgames.com # riot-fix-permissions-test\n\
            192.0.2.4 auth.riotgames.com # riot-fix-other\n\
            192.0.2.4 auth.riotgames.com # Riot-Fix\n\
            192.0.2.4 auth.riotgames.com # riot-fix # manual\n\
            192.0.2.4 auth.riotgames.com# riot-fix\n\
            192.0.2.4 auth.riotgames.com # riot-fix-voice\n\
            192.0.2.4 euc-prod.pp.sgp.pvp.net # riot-fix\n\
            192.0.2.4 euc-prod.pp.sgp.pvp.net.attacker.invalid # riot-fix-voice\n\
            192.0.2.4 unrelated.invalid # riot-fix-voice\n\
            malformed auth.riotgames.com # riot-fix";
        for scope in [Scope::Voice, Scope::Connection] {
            let (p, next) = plan(bytes, scope).unwrap();
            assert_eq!(p.count, 0);
            assert!(p.manual_conflict);
            assert_eq!(next, bytes);
        }
    }

    #[test]
    fn exact_permissions_tag_only_for_permissions_and_connection() {
        let data = b"198.51.100.2 PERMISSIONS.SGP.PVP.NET # riot-fix-permissions-test";
        let (p, cleaned) = plan(data, Scope::Connection).unwrap();
        assert_eq!(p.count, 1);
        assert!(cleaned.is_empty());
        assert_eq!(plan(data, Scope::Voice).unwrap().1, data);
    }

    #[test]
    fn empty_oversize_and_binary_are_not_rewritten() {
        let (p, same) = plan(b"", Scope::Voice).unwrap();
        assert_eq!(p.count, 0);
        assert!(same.is_empty());
        for malformed in [
            b"\x00".as_slice(),
            b"\x0b",
            b"\x0c",
            b"\x7f",
            b"\xff\xfeanything",
            b"\xfe\xffanything",
            b"abc\rdata\n",
            &vec![b'a'; LIMIT + 1],
        ] {
            assert!(matches!(
                plan(malformed, Scope::Voice),
                Err(Failure::Unsafe)
            ));
        }
        let preserved = [b"# corrupted comment \xff\x80\n".as_slice(), VOICE_LINE].concat();
        assert_eq!(
            plan(&preserved, Scope::Voice).unwrap().1,
            b"# corrupted comment \xff\x80\n"
        );
    }

    #[test]
    fn approval_depends_on_both_hashes_and_exact_generated_diff() {
        let original = [GAME_LINE, VOICE_LINE, MANUAL_LINE].concat();
        let (p, next) = plan(&original, Scope::Connection).unwrap();
        let edit = Edit::new(&p, 5).unwrap();
        assert_eq!(edit.calculate(&original).unwrap(), next);
        assert_eq!(edit.restore(&next, &original), Ok(()));
        assert_eq!(edit.calculate(&next), Err(Failure::Drift));
        let changed_live = [next.as_slice(), b"\n# later edit"].concat();
        let changed_backup = [b"# later change\r\n".as_slice(), &original].concat();
        assert_eq!(edit.restore(&changed_live, &original), Err(Failure::Drift));
        assert_eq!(edit.restore(&next, &changed_backup), Err(Failure::Drift));
        // Even swapping BOTH declared hashes cannot authorize any other diff.
        let forged = Edit {
            after: digest(b""),
            ..edit
        };
        assert_eq!(forged.restore(b"", &original), Err(Failure::Drift));
        let other_scope = Edit {
            scope: Scope::Voice,
            ..edit
        };
        assert_eq!(other_scope.restore(&next, &original), Err(Failure::Drift));
    }

    fn command(line: &str) -> Option<ResultOf<Request>> {
        parse_command(
            &line
                .split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn only_a_fixed_verb_scope_nonce_and_two_hashes_cross_uac() {
        let (p, _) = plan(VOICE_LINE, Scope::Voice).unwrap();
        let edit = Edit::new(&p, 123).unwrap();
        let file_name = edit.backup_name();
        assert!(file_name.starts_with("hosts.riot-fix-voice-"));
        assert!(!file_name.contains(['\\', '/', ':']));
        for request in [
            Request::Flush,
            Request::Hosts(edit),
            Request::Hosts(Edit { undo: true, ..edit }),
        ] {
            let params = request.parameters();
            assert_eq!(command(&params), Some(Ok(request)));
            assert_eq!(
                command(&format!("{params} --gui")),
                Some(Err(Failure::Invalid))
            );
        }
        assert_eq!(command(""), None);
        assert_eq!(command("--check"), None);
        assert_eq!(command("--riot-fix-system"), Some(Err(Failure::Invalid)));
        let good = Request::Hosts(edit).parameters();
        for bad in [
            good.replace("clean", "run"),
            good.replace("voice", "ALL"),
            good.replace("voice", "C:\\hosts"),
            good.replace(&format!("{:032x}", edit.nonce), "../other"),
            good.trim_end_matches(char::is_alphanumeric).to_string(),
            format!("{good}2"),
            format!("{good}Ж"),
        ] {
            assert_eq!(command(&bad), Some(Err(Failure::Invalid)), "{bad}");
        }
    }

    #[test]
    fn only_the_actual_game_names_block_repair() {
        for name in ["Valorant.EXE", "VALORANT-Win64-Shipping.exe"] {
            assert!(is_game(&name.encode_utf16().collect::<Vec<_>>()));
        }
        for other in [
            "RiotClientServices.exe",
            "VALORANT.exe.bak",
            "notVALORANT.exe",
            "",
        ] {
            assert!(!is_game(&other.encode_utf16().collect::<Vec<_>>()));
        }
    }
}
