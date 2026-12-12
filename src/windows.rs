use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_OK, MessageBoxW, SW_SHOWNORMAL,
};
use windows_sys::core::w;

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

pub fn attach_parent_console() {
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() && GetStdHandle(STD_ERROR_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

pub fn is_elevated() -> io::Result<bool> {
    let mut raw = null_mut();
    let mut status = TOKEN_ELEVATION::default();
    let mut size = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _owned = OwnedHandle::from_raw_handle(raw);
        if GetTokenInformation(
            raw,
            TokenElevation,
            (&mut status as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(status.TokenIsElevated != 0)
}

pub fn open_uri(url: &str) -> io::Result<()> {
    if !url.starts_with("https://")
        && !matches!(url, "ms-settings:sound" | "ms-settings:privacy-microphone")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unsupported URI",
        ));
    }
    let url = wide(OsStr::new(url));
    let code = unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            url.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(io::Error::other("Could not open the selected link"))
    }
}

pub fn pick_profile_folder() -> io::Result<Option<PathBuf>> {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
        SHGetPathFromIDListW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let title = wide(OsStr::new(crate::locale::text(
        "Выбери папку установленного Zapret",
        "Choose the installed Zapret folder",
    )));
    // The chooser runs on a worker; give it our foreground window as owner
    // only if the process identity matches. The returned path is validated
    // separately by the repair layer.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err(io::Error::other("Folder picker is unavailable"));
        }
        let foreground = GetForegroundWindow();
        let mut pid = 0;
        if !foreground.is_null() {
            GetWindowThreadProcessId(foreground, &mut pid);
        }
        let mut display_name = [0u16; 260];
        let browse = BROWSEINFOW {
            hwndOwner: if pid == std::process::id() {
                foreground
            } else {
                null_mut()
            },
            pszDisplayName: display_name.as_mut_ptr(),
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            ..Default::default()
        };
        let pidl = SHBrowseForFolderW(&browse);
        if pidl.is_null() {
            CoUninitialize();
            return Ok(None);
        }
        let mut path = [0u16; 260];
        let got_path = SHGetPathFromIDListW(pidl, path.as_mut_ptr()) != 0;
        CoTaskMemFree(pidl.cast());
        CoUninitialize();
        if !got_path {
            return Err(io::Error::other(
                "Select a filesystem folder or paste its path",
            ));
        }
        let count = path
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(path.len());
        if count == 0 || count == path.len() {
            return Err(io::Error::other("Invalid folder path"));
        }
        Ok(Some(PathBuf::from(OsString::from_wide(&path[..count]))))
    }
}

pub fn error_dialog(error: &str) {
    let message = wide(OsStr::new(error));
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            w!("Riot Fix"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn local_service_path(path: &[u16]) -> Option<PathBuf> {
    let path = path
        .strip_prefix(&[b'"'.into()])
        .map_or(Some(path), |rest| rest.strip_suffix(&[b'"'.into()]))?;
    if path
        .iter()
        .any(|&unit| matches!(unit, 0..=31 | 34 | 42 | 60 | 62 | 63 | 124))
    {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(path));
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_))
        || components.next() != Some(Component::RootDir)
        || components.any(|part| match part {
            Component::Normal(name) => name.encode_wide().any(|u| u == u16::from(b':')),
            _ => true,
        })
        || !path.file_name()?.eq_ignore_ascii_case("vgc.exe")
    {
        return None;
    }
    Some(path)
}

pub fn vanguard_version() -> Option<[u16; 4]> {
    let mut path = [0u16; 2048];
    let mut written = size_of_val(&path) as u32;
    if unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Services\vgc"),
            w!("ImagePath"),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            null_mut(),
            path.as_mut_ptr().cast(),
            &mut written,
        )
    } != 0
    {
        return None;
    }
    let path = local_service_path(path.split(|&u| u == 0).next()?)?;
    let root = path.ancestors().last()?;
    // DRIVE_FIXED = 3. No remote, device, relative or mapped paths.
    if unsafe { GetDriveTypeW(wide(root.as_os_str()).as_ptr()) } != 3 {
        return None;
    }
    file_version(&path)
}

fn file_version(path: &Path) -> Option<[u16; 4]> {
    let path = wide(path.as_os_str());
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if size == 0 || size > 1024 * 1024 {
            return None;
        }
        let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, buffer.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut version = null_mut();
        let mut length = 0;
        if VerQueryValueW(buffer.as_ptr().cast(), w!(r"\"), &mut version, &mut length) == 0
            || version.is_null()
            || (length as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let version = version.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        if version.dwSignature != 0xfeef04bd {
            return None;
        }
        Some([
            (version.dwFileVersionMS >> 16) as u16,
            version.dwFileVersionMS as u16,
            (version.dwFileVersionLS >> 16) as u16,
            version.dwFileVersionLS as u16,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_local_absolute_service_path_is_accepted() {
        let parsed = |s: &str| local_service_path(&s.encode_utf16().collect::<Vec<_>>());
        for path in [
            r"C:\Program Files\Riot Vanguard\vgc.exe",
            r#""C:\Program Files\Riot Vanguard\VGC.EXE""#,
        ] {
            assert!(parsed(path).is_some(), "{path}");
        }
        for path in [
            r"\\server\share\vgc.exe",
            r"\\?\C:\vgc.exe",
            r"vgc.exe",
            r"C:vgc.exe",
            r"C:\vgc.exe /flag",
            r#""C:\fake.exe""#,
            r"C:\foo\..\vgc.exe",
            r"C:\foo:stream\vgc.exe",
        ] {
            assert!(parsed(path).is_none(), "{path}");
        }
    }
}
