//! Everything that differs between Windows and the other systems the code can be tried on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub fn downloads() -> PathBuf {
    dirs::download_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"))
}

pub fn documents() -> PathBuf {
    dirs::document_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Documents"))
}

/// Where the system keeps each kind of file. Asked one by one, because OneDrive moves some of
/// these folders and not others.
pub fn media(kind: crate::rules::Kind) -> Option<PathBuf> {
    use crate::rules::Kind;
    match kind {
        Kind::Video => dirs::video_dir(),
        Kind::Audio => dirs::audio_dir(),
        Kind::Picture => dirs::picture_dir(),
        Kind::Document => Some(documents()),
    }
}

/// Opens a folder in the file manager.
pub fn open_folder(folder: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(folder).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(folder).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = folder;
}

pub fn state_file() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default()).join("Shipyard").join("state.json")
}

/// Opens the file manager with the file selected.
pub fn reveal(file: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", file.display())).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(file).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = file;
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::RegKey;

    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Programs listed in "Installed apps", with when each entry last changed. Windows
    /// updates the entry on every install and update.
    pub fn installed_apps() -> HashMap<String, SystemTime> {
        let mut out = HashMap::new();
        let roots = [
            (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_64KEY),
            (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_32KEY),
            (HKEY_CURRENT_USER, KEY_READ),
        ];
        for (root, flags) in roots {
            let Ok(list) = RegKey::predef(root).open_subkey_with_flags(UNINSTALL, flags) else { continue };
            for id in list.enum_keys().flatten() {
                let Ok(entry) = list.open_subkey_with_flags(&id, flags) else { continue };
                let Ok(display) = entry.get_value::<String, _>("DisplayName") else { continue };
                let name = crate::rules::app_name(&display);
                let Ok(info) = entry.query_info() else { continue };
                let t = info.get_last_write_time_system();
                let when = chrono::NaiveDate::from_ymd_opt(t.wYear as i32, t.wMonth as u32, t.wDay as u32)
                    .and_then(|d| d.and_hms_opt(t.wHour as u32, t.wMinute as u32, t.wSecond as u32))
                    .map(|d| UNIX_EPOCH + Duration::from_secs(d.and_utc().timestamp().max(0) as u64))
                    .unwrap_or(UNIX_EPOCH);
                let latest = out.entry(name).or_insert(when);
                if when > *latest {
                    *latest = when;
                }
            }
        }
        out
    }

    /// The most recently deleted Recycle Bin item that came from this path.
    fn bin_item(original: &Path) -> Result<Option<trash::TrashItem>, String> {
        // The same folder can be written two ways (a short "RUNNER~1" form and the long one),
        // so folders are compared after Windows has resolved them.
        let same = |a: &Path, b: &Path| match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
            _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        };
        let (Some(folder), Some(name)) = (original.parent(), original.file_name()) else { return Ok(None) };
        let name = name.to_string_lossy();
        let items = trash::os_limited::list().map_err(|e| e.to_string())?;
        Ok(items
            .into_iter()
            .filter(|i| i.name.to_string_lossy().eq_ignore_ascii_case(&name) && same(&i.original_parent, folder))
            .max_by_key(|i| i.time_deleted))
    }

    /// Whether a file deleted from this path is still in the Recycle Bin. `None` when the
    /// Recycle Bin could not be read.
    pub fn in_bin(original: &Path) -> Option<bool> {
        bin_item(original).ok().map(|i| i.is_some())
    }

    /// Takes the most recently deleted file with this path back out of the Recycle Bin.
    /// `Ok(false)` when it is not there.
    pub fn restore_from_bin(original: &Path) -> Result<bool, String> {
        let Some(item) = bin_item(original)? else { return Ok(false) };
        trash::os_limited::restore_all([item]).map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn launches_at_login() -> Option<bool> {
        let run = RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN).ok()?;
        Some(run.get_value::<String, _>("Shipyard").is_ok())
    }

    pub fn set_launch_at_login(on: bool) -> Result<(), String> {
        let (run, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN).map_err(|e| e.to_string())?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            run.set_value("Shipyard", &format!("\"{}\"", exe.display())).map_err(|e| e.to_string())
        } else {
            run.delete_value("Shipyard").map_err(|e| e.to_string())
        }
    }

    /// False when another Shipyard is already running for this user.
    pub fn single_instance() -> bool {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        // The handle is kept open on purpose until the program exits.
        unsafe {
            CreateMutexW(std::ptr::null(), 0, wide("Local\\ShipyardSingleInstance").as_ptr());
            GetLastError() != ERROR_ALREADY_EXISTS
        }
    }

    /// Lets the command line flags print to the terminal they were typed in.
    pub fn attach_console() {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    /// Empties the Recycle Bin on every drive. Windows shows its own "are you sure" first.
    /// `Some` because this system can do it.
    pub fn empty_bin() -> Option<()> {
        use windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW;
        unsafe {
            SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 0);
        }
        Some(())
    }
    pub const CAN_EMPTY_BIN: bool = true;

    pub fn alert(message: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND};
        unsafe {
            MessageBoxW(std::ptr::null_mut(), wide(message).as_ptr(), wide("Shipyard").as_ptr(), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    /// Stands in for the Windows list of installed programs when trying the code elsewhere.
    pub fn installed_apps() -> HashMap<String, SystemTime> {
        HashMap::new()
    }
    pub fn in_bin(_original: &Path) -> Option<bool> {
        None
    }
    pub fn restore_from_bin(_original: &Path) -> Result<bool, String> {
        Err("Restoring from the bin is only built for Windows.".into())
    }
    pub fn launches_at_login() -> Option<bool> {
        None
    }
    pub fn set_launch_at_login(_on: bool) -> Result<(), String> {
        Err("Launch at login is only built for Windows.".into())
    }
    pub fn single_instance() -> bool {
        true
    }
    pub fn attach_console() {}
    pub fn empty_bin() -> Option<()> {
        None
    }
    pub const CAN_EMPTY_BIN: bool = false;
    pub fn alert(message: &str) {
        eprintln!("{message}");
    }
}

pub use imp::*;
