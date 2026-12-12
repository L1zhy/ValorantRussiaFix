//! Portable Riot Fix only. Discovery reads public metadata; saving a file is
//! a separate, explicit operation. No install, launch, elevation or replacement.
use crate::locale::text;
use curl::easy::Easy;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/L1zhy/ValorantRussiaFix/releases";
const API: &str = "https://api.github.com/repos/L1zhy/ValorantRussiaFix/releases";
const LATEST: &str = "https://api.github.com/repos/L1zhy/ValorantRussiaFix/releases/latest";
const EXE: &str = "riot-fix.exe";
const MAX_JSON: u64 = 512 * 1024;
const MAX_BINARY: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    pub version: String,
    pub bytes: u64,
    asset_id: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Network,
    Metadata,
    Changed,
    Integrity,
    Folder,
    Exists,
    Elevated,
}

impl Failure {
    fn message(self) -> String {
        match self {
            Self::Network => text(
                "Нет ответа от GitHub. Повтори позже.",
                "GitHub unavailable. Try again later.",
            ),
            Self::Metadata => text(
                "Не удалось проверить релиз GitHub.",
                "Could not verify the GitHub release.",
            ),
            Self::Changed => text(
                "Релиз изменился. Проверь обновления ещё раз.",
                "Release changed. Check for updates again.",
            ),
            Self::Integrity => text(
                "Файл не прошёл проверку. Загрузка отменена.",
                "File verification failed. Download discarded.",
            ),
            Self::Folder => text(
                "Не удалось безопасно сохранить файл в «Загрузки». Открой GitHub.",
                "Could not safely save to Downloads. Open GitHub.",
            ),
            Self::Exists => text(
                "Файл с таким именем уже есть в «Загрузках». Перемести его и повтори.",
                "That name already exists in Downloads. Move the file and retry.",
            ),
            Self::Elevated => text(
                "Для скачивания открой Riot Fix без прав администратора.",
                "Run Riot Fix without administrator privileges to download.",
            ),
        }
        .into()
    }
}

type ResultOf<T> = Result<T, Failure>;

// Accept only the repository's stable vMAJOR.MINOR.PATCH convention. A bad
// version must not silently behave like 0.0.0 (especially for local builds).
fn version(s: &str) -> ResultOf<[u32; 3]> {
    let mut fields = s.split('.');
    let mut out = [0; 3];
    for n in &mut out {
        let v = fields.next().ok_or(Failure::Metadata)?;
        if !v.bytes().all(|b| b.is_ascii_digit()) || (v.len() > 1 && v.starts_with('0')) {
            return Err(Failure::Metadata);
        }
        *n = v.parse().map_err(|_| Failure::Metadata)?;
    }
    if fields.next().is_some() {
        return Err(Failure::Metadata);
    }
    Ok(out)
}

fn asset_url(version: &str) -> String {
    format!("{RELEASES}/download/v{version}/{EXE}")
}

fn parse(body: &[u8], installed: &str) -> ResultOf<Option<Release>> {
    use Failure::Metadata as bad;
    if body.len() as u64 > MAX_JSON {
        return Err(bad);
    }
    let doc: Value = serde_json::from_slice(body).map_err(|_| bad)?;
    let id = doc["id"].as_u64().filter(|n| *n > 0).ok_or(bad)?;
    let tag = doc["tag_name"].as_str().ok_or(bad)?;
    let v = tag.strip_prefix('v').ok_or(bad)?;
    if doc["draft"] != false
        || doc["prerelease"] != false
        || doc["url"] != format!("{API}/{id}")
        || doc["html_url"] != format!("{RELEASES}/tag/{tag}")
        || doc["published_at"].as_str().is_none_or(str::is_empty)
    {
        return Err(bad);
    }
    if version(v)? <= version(installed)? {
        return Ok(None);
    }

    let mut assets = doc["assets"]
        .as_array()
        .ok_or(bad)?
        .iter()
        .filter(|a| a["name"] == EXE);
    let asset = assets.next().ok_or(bad)?;
    let asset_id = asset["id"].as_u64().filter(|n| *n > 0).ok_or(bad)?;
    if assets.next().is_some()
        || asset["state"] != "uploaded"
        || asset["url"] != format!("{API}/assets/{asset_id}")
        || asset["browser_download_url"] != asset_url(v)
    {
        return Err(bad);
    }
    let bytes = asset["size"]
        .as_u64()
        .filter(|n| (1024..=MAX_BINARY).contains(n))
        .ok_or(bad)?;
    // GitHub's HTTPS metadata binds these bytes to this asset. The digest
    // verifies file integrity; it is NOT a publisher/Authenticode signature.
    let hex = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(bad)?;
    let mut sha256 = [0_u8; 32];
    for (i, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad)?;
    }
    Ok(Some(Release {
        version: v.to_owned(),
        bytes,
        asset_id,
        sha256,
    }))
}

#[derive(Debug)]
enum Response {
    Complete,
    Redirect(String),
}

type Fetch<'a> = dyn FnMut(&str, u64, &mut dyn Write) -> ResultOf<Response> + 'a;

fn fetch(url: &str, limit: u64, output: &mut dyn Write) -> ResultOf<Response> {
    let mut req = Easy::new();
    let transport = |_| Failure::Network;
    req.url(url).map_err(transport)?;
    req.useragent(concat!("Riot-Fix/", env!("CARGO_PKG_VERSION")))
        .map_err(transport)?;
    req.follow_location(false).map_err(transport)?;
    req.ssl_verify_peer(true).map_err(transport)?;
    req.ssl_verify_host(true).map_err(transport)?;
    req.connect_timeout(Duration::from_secs(5))
        .map_err(transport)?;
    req.timeout(Duration::from_secs(if url == LATEST { 10 } else { 90 }))
        .map_err(transport)?;
    req.max_filesize(limit).map_err(transport)?;
    let mut remaining = limit;
    let mut failure = None;
    let result = {
        let mut transfer = req.transfer();
        transfer
            .write_function(|chunk| {
                if chunk.len() as u64 > remaining {
                    failure = Some(Failure::Integrity);
                } else if output.write_all(chunk).is_err() {
                    failure = Some(Failure::Folder);
                } else {
                    remaining -= chunk.len() as u64;
                    return Ok(chunk.len());
                }
                Ok(0)
            })
            .map_err(transport)?;
        transfer.perform()
    };
    result.map_err(|_| failure.unwrap_or(Failure::Network))?;
    match req.response_code().map_err(transport)? {
        200 => Ok(Response::Complete),
        301 | 302 | 303 | 307 | 308 => req
            .redirect_url()
            .map_err(transport)?
            .map(|s| Response::Redirect(s.to_owned()))
            .ok_or(Failure::Metadata),
        _ => Err(Failure::Network),
    }
}

fn latest(request: &mut Fetch<'_>) -> ResultOf<Option<Release>> {
    let mut metadata = Vec::new();
    if !matches!(
        request(LATEST, MAX_JSON, &mut metadata)?,
        Response::Complete
    ) {
        return Err(Failure::Metadata);
    }
    parse(&metadata, CURRENT)
}

pub fn check() -> Result<Option<Release>, String> {
    latest(&mut fetch).map_err(Failure::message)
}

fn github_cdn(url: &str) -> bool {
    // Limit redirects to this repository's release asset store, never a URL
    // supplied by the release body. Do not log signed redirect query strings.
    const PREFIX: &str =
        "https://release-assets.githubusercontent.com/github-production-release-asset/1463112608/";
    url.len() <= 8192
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && url.strip_prefix(PREFIX).is_some_and(|tail| {
            let path = tail.split('?').next().unwrap_or_default();
            !path.is_empty() && path.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        })
}

fn verify(file: &mut File, release: &Release) -> io::Result<bool> {
    if file.metadata()?.len() != release.bytes {
        return Ok(false);
    }
    file.rewind()?;
    let mut digest = Sha256::new();
    io::copy(file, &mut digest)?;
    if digest.finalize()[..] != release.sha256 {
        return Ok(false);
    }
    // Packaging sanity check, not a claim of binary authenticity or safety.
    let mut dos = [0; 64];
    file.rewind()?;
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    let mut pe = [0; 94];
    if &dos[..2] != b"MZ" || offset < 64 || offset + pe.len() as u64 > release.bytes {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut pe)?;
    let flags = u16::from_le_bytes([pe[22], pe[23]]);
    Ok(
        &pe[..6] == b"PE\0\0\x64\x86" && flags & 0x2002 == 2 // AMD64 EXE, not DLL
        && pe[24..26] == [0x0b, 0x02] && pe[92..94] == [2, 0],
    ) // PE32+, Windows GUI
}

fn stage(
    selected: &Release,
    folder: &Path,
    request: &mut Fetch<'_>,
    mark: impl FnOnce(&Path) -> io::Result<()>,
) -> ResultOf<PathBuf> {
    // The release may have been withdrawn or replaced since the user saw it.
    if latest(request)?.as_ref() != Some(selected) {
        return Err(Failure::Changed);
    }
    let dest = folder.join(format!("riot-fix-{}.exe", selected.version));
    match dest.symlink_metadata() {
        Ok(_) => return Err(Failure::Exists),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(_) => return Err(Failure::Folder),
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".riot-fix-")
        .suffix(".part")
        .tempfile_in(folder)
        .map_err(|_| Failure::Folder)?;
    let file = temp.as_file_mut();
    let url = asset_url(&selected.version);
    if let Response::Redirect(next) = request(&url, selected.bytes, file)? {
        if !github_cdn(&next) {
            return Err(Failure::Metadata);
        }
        file.set_len(0)
            .and_then(|_| file.rewind())
            .map_err(|_| Failure::Folder)?;
        if !matches!(request(&next, selected.bytes, file)?, Response::Complete) {
            return Err(Failure::Metadata);
        }
    }
    file.sync_all().map_err(|_| Failure::Folder)?;
    if !verify(file, selected).map_err(|_| Failure::Folder)? {
        return Err(Failure::Integrity);
    }
    mark(temp.path()).map_err(|_| Failure::Folder)?;
    temp.persist_noclobber(&dest).map_err(|err| {
        if err.error.kind() == io::ErrorKind::AlreadyExists {
            Failure::Exists
        } else {
            Failure::Folder
        }
    })?;
    Ok(dest)
}

#[cfg(windows)]
fn local_folder(folder: &Path) -> bool {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};
    let mut parts = folder.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_))
        || parts.next() != Some(Component::RootDir)
        || folder.file_name().is_none()
    {
        return false;
    }
    let Some(root) = folder.ancestors().last() else {
        return false;
    };
    let wide: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL-terminated drive root, no UNC/device paths. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return false;
    }
    // Check each parent *before* opening its children. Redirected and cloud
    // folders are better handled by the user's browser than by this updater.
    let mut checked = root.to_path_buf();
    parts.all(|part| {
        let Component::Normal(name) = part else {
            return false;
        };
        if name.encode_wide().any(|u| u == u16::from(b':')) {
            return false;
        }
        checked.push(name);
        checked
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    })
}

#[cfg(windows)]
fn downloads() -> ResultOf<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::Shell::{FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
    };
    if crate::windows::is_elevated().unwrap_or(true) {
        return Err(Failure::Elevated);
    }
    let mut path = ptr::null_mut();
    // SAFETY: the shell returns a NUL-terminated, COM-allocated UTF-16 path for
    // this user. Copy it before freeing, even freeing non-null output on failure.
    unsafe {
        if CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err(Failure::Folder);
        }
        let hr = SHGetKnownFolderPath(
            &FOLDERID_Downloads,
            KF_FLAG_DONT_VERIFY as u32,
            ptr::null_mut(),
            &mut path,
        );
        let folder = if hr >= 0 && !path.is_null() {
            let mut len = 0;
            while *path.add(len) != 0 {
                len += 1;
            }
            Some(PathBuf::from(OsString::from_wide(
                std::slice::from_raw_parts(path, len),
            )))
        } else {
            None
        };
        CoTaskMemFree(path.cast());
        CoUninitialize();
        folder.filter(|p| local_folder(p)).ok_or(Failure::Folder)
    }
}

#[cfg(windows)]
fn mark_internet(path: &Path) -> io::Result<()> {
    // Set Mark of the Web on the temporary file before a same-volume rename.
    // If this filesystem does not support NTFS streams, let the browser handle it.
    let mut zone = path.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    let mut stream = File::create_new(zone)?;
    stream.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
    stream.sync_all()
}

pub fn download(release: &Release) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        downloads()
            .and_then(|folder| stage(release, &folder, &mut fetch, mark_internet))
            .map_err(Failure::message)
    }
    #[cfg(not(windows))]
    {
        let _ = release;
        Err(Failure::Folder.message())
    }
}

#[cfg(test)]
#[path = "app_update_tests.rs"]
mod tests;
