//! Thin wrappers around the Windows APIs the manager needs.
//!
//! This is the only module allowed to use `unsafe`; the crate root denies it
//! everywhere else. Every unsafe block states the requirements it relies on.

#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE,
    HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWINDOWATTRIBUTE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW,
    GetLogicalDrives, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, MB_ICONERROR, MB_ICONINFORMATION,
    MB_OK, MessageBoxW, SW_SHOWNORMAL, WS_OVERLAPPEDWINDOW,
};

/// `GetDriveTypeW` result for a fixed disk (WinBase `DRIVE_FIXED`).
const DRIVE_FIXED: u32 = 3;

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Steam's installation folder from the current user's registry.
pub fn steam_path() -> Option<String> {
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Valve\\Steam")
        .ok()?;
    let path: String = key.get_value("SteamPath").ok()?;
    let path = path.replace('/', "\\");
    (!path.trim().is_empty()).then_some(path)
}

/// Root paths such as `C:\` for every fixed drive.
pub fn fixed_drives() -> Vec<String> {
    // SAFETY: GetLogicalDrives takes no arguments and only returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|root| {
            let name = wide(root);
            // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
            unsafe { GetDriveTypeW(name.as_ptr()) == DRIVE_FIXED }
        })
        .collect()
}

pub fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.file_type().is_symlink()
}

/// True when a process with this executable name (e.g. `StarWarsG.exe`) is running.
pub fn process_running(exe_name: &str) -> bool {
    // SAFETY: the snapshot handle is checked before use and closed exactly once;
    // `entry` is a zeroed POD struct whose `dwSize` is set as the API requires, and
    // `szExeFile` is read only up to its own length.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot as isize == -1 {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snapshot, &mut entry) != 0;
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case(exe_name) {
                found = true;
                break;
            }
            ok = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

/// Open a folder, file or URL with its default program.
pub fn shell_open(target: &str) -> Result<(), String> {
    let (verb, file) = (wide("open"), wide(target));
    // SAFETY: both strings are NUL-terminated and live until the call returns;
    // the optional parameters are documented as nullable.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open {target}."))
    }
}

pub fn message_box(title: &str, text: &str, error: bool) {
    let style = MB_OK
        | if error {
            MB_ICONERROR
        } else {
            MB_ICONINFORMATION
        };
    let (text, title) = (wide(text), wide(title));
    // SAFETY: both strings are NUL-terminated and outlive the call; a null owner is allowed.
    unsafe {
        MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), style);
    }
}

/// Major, minor, build and revision from an executable's version resource.
pub fn file_version(path: &std::path::Path) -> Option<(u16, u16, u16, u16)> {
    let name = wide(&path.to_string_lossy());
    // SAFETY: `name` is NUL-terminated and outlives the call; the handle argument is optional.
    let size = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), null_mut()) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` is a writable buffer of exactly `size` bytes.
    if unsafe { GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let mut info: *mut core::ffi::c_void = null_mut();
    let mut length = 0u32;
    let root = wide("\\");
    // SAFETY: `data` holds the version block filled above and stays alive and unmoved
    // while `info` is interpreted; VerQueryValueW only writes the two out-parameters.
    let found =
        unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut length) };
    if found == 0 || info.is_null() {
        return None;
    }
    // The returned pointer must point inside our own buffer; compute its offset with
    // checked arithmetic and let the safe parser validate the full structure range.
    let offset = (info as usize).checked_sub(data.as_ptr() as usize)?;
    fixed_version(&data, offset, length as usize)
}

/// Validate and read a `VS_FIXEDFILEINFO` located at `offset` with the reported
/// `length` inside an owned version-information buffer. Reads are byte-wise, so
/// the structure needs no particular alignment.
pub fn fixed_version(buffer: &[u8], offset: usize, length: usize) -> Option<(u16, u16, u16, u16)> {
    let size = std::mem::size_of::<VS_FIXEDFILEINFO>();
    if length < size {
        return None;
    }
    let end = offset.checked_add(size)?;
    let block = buffer.get(offset..end)?;
    let field = |index: usize| {
        let start = index * 4;
        block
            .get(start..start + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    // Field order: dwSignature, dwStrucVersion, dwFileVersionMS, dwFileVersionLS, ...
    if field(0)? != VS_FFI_SIGNATURE as u32 {
        return None;
    }
    let (ms, ls) = (field(2)?, field(3)?);
    Some((
        (ms >> 16) as u16,
        (ms & 0xffff) as u16,
        (ls >> 16) as u16,
        (ls & 0xffff) as u16,
    ))
}

fn filetime(value: FILETIME) -> u64 {
    ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64
}

/// Creation time of the current process, used to identify it to the update helper.
/// `None` when Windows cannot report a valid time.
pub fn current_process_start() -> Option<u64> {
    // SAFETY: GetCurrentProcess returns a pseudo-handle that is always valid for the
    // current process and never needs closing.
    unsafe { process_start(GetCurrentProcess()) }.filter(|t| *t != 0)
}

/// # Safety
/// `handle` must be a valid process handle with query access for the duration of the call.
unsafe fn process_start(handle: HANDLE) -> Option<u64> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the caller guarantees the handle; the four out-parameters are valid locals.
    (unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0)
        .then(|| filetime(created))
}

/// What waiting for a specific process instance established.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessWait {
    /// The process exited, or no process with that id exists any more.
    Exited,
    /// The id now belongs to a process with a different creation time, so the
    /// original instance has exited.
    Reused,
    /// Windows refused access to the process; its state is unknown.
    AccessDenied,
    /// The supplied id or creation time cannot identify a process.
    InvalidIdentity,
    /// The process could be opened but its identity could not be read.
    QueryFailed,
    /// The process was still running when the timeout elapsed.
    Timeout,
    /// Waiting on the process handle failed.
    WaitFailed,
}

impl ProcessWait {
    /// Only a confirmed exit or a proven id reuse allows replacing the parent's files.
    pub fn confirmed_gone(self) -> bool {
        matches!(self, ProcessWait::Exited | ProcessWait::Reused)
    }
}

/// Wait for a specific process instance (pid + creation time) to exit.
pub fn wait_for_process_exit(pid: u32, started: u64, timeout_ms: u32) -> ProcessWait {
    if pid == 0 || started == 0 {
        return ProcessWait::InvalidIdentity;
    }
    // SAFETY: OpenProcess has no pointer arguments; the handle is checked for null,
    // used only while open and closed exactly once below.
    unsafe {
        let handle = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            return match GetLastError() {
                // No process has this id any more.
                ERROR_INVALID_PARAMETER => ProcessWait::Exited,
                ERROR_ACCESS_DENIED => ProcessWait::AccessDenied,
                _ => ProcessWait::QueryFailed,
            };
        }
        let outcome = match process_start(handle) {
            None => ProcessWait::QueryFailed,
            Some(time) if time != started => ProcessWait::Reused,
            Some(_) => match WaitForSingleObject(handle, timeout_ms) {
                WAIT_OBJECT_0 => ProcessWait::Exited,
                WAIT_TIMEOUT => ProcessWait::Timeout,
                _ => ProcessWait::WaitFailed,
            },
        };
        CloseHandle(handle);
        outcome
    }
}

/// Monitor work area (physical pixels) and DPI for the monitor nearest a rectangle.
pub fn monitor_for(rect: crate::prefs::PixelRect) -> Option<(crate::prefs::PixelRect, i32)> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let r = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    // SAFETY: `r` and `info` are valid locals; `info.cbSize` is set before the call and
    // the monitor handle is checked for null before use.
    unsafe {
        let monitor = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) != 0 {
            dpi_x = 96;
        }
        let w = info.rcWork;
        Some((
            crate::prefs::PixelRect {
                left: w.left,
                top: w.top,
                right: w.right,
                bottom: w.bottom,
            },
            dpi_x as i32,
        ))
    }
}

/// Width and height (physical pixels) that a standard top-level window's frame
/// and caption add around its client area at `dpi`.
pub fn frame_size(dpi: i32) -> Option<(i32, i32)> {
    use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 100,
        bottom: 100,
    };
    // SAFETY: `r` is a valid local rectangle the call adjusts in place.
    let ok = unsafe { AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, 0, 0, dpi as u32) };
    (ok != 0).then(|| ((r.right - r.left) - 100, (r.bottom - r.top) - 100))
}

/// Give this process's visible top-level windows the navy caption of the theme.
pub fn style_title_bars() {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    unsafe extern "system" fn visit(window: HWND, _: LPARAM) -> i32 {
        // SAFETY: EnumWindows passes a valid window handle; each attribute value is a
        // live 4-byte local whose size is passed alongside its pointer.
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            if pid == std::process::id() && IsWindowVisible(window) != 0 {
                let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| {
                    DwmSetWindowAttribute(
                        window,
                        attribute as u32,
                        (&value as *const u32).cast(),
                        4,
                    );
                };
                set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
                set(DWMWA_CAPTION_COLOR, 0x0026_1A12); // BGR of 18,26,38
                set(DWMWA_TEXT_COLOR, 0x00F7_F0EB);
                set(DWMWA_BORDER_COLOR, 0x004C_3A2C);
            }
            1
        }
    }
    // SAFETY: `visit` matches the WNDENUMPROC signature and ignores its LPARAM.
    unsafe {
        EnumWindows(Some(visit), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(signature: u32, ms: u32, ls: u32) -> Vec<u8> {
        let mut block = vec![0u8; std::mem::size_of::<VS_FIXEDFILEINFO>()];
        block[0..4].copy_from_slice(&signature.to_le_bytes());
        block[8..12].copy_from_slice(&ms.to_le_bytes());
        block[12..16].copy_from_slice(&ls.to_le_bytes());
        block
    }

    #[test]
    fn reads_valid_fixed_version() {
        let mut buffer = vec![0xAAu8; 3]; // Unaligned offset.
        buffer.extend(fixed(VS_FFI_SIGNATURE as u32, 0x0002_0001, 0x0003_0004));
        let size = std::mem::size_of::<VS_FIXEDFILEINFO>();
        assert_eq!(fixed_version(&buffer, 3, size), Some((2, 1, 3, 4)));
    }

    #[test]
    fn rejects_invalid_fixed_version() {
        let size = std::mem::size_of::<VS_FIXEDFILEINFO>();
        let good = fixed(VS_FFI_SIGNATURE as u32, 1, 2);
        assert_eq!(fixed_version(&[], 0, size), None, "missing information");
        assert_eq!(fixed_version(&good, 0, size - 1), None, "short length");
        assert_eq!(fixed_version(&good, 1, size), None, "range past buffer");
        assert_eq!(
            fixed_version(&good, usize::MAX, size),
            None,
            "overflowing offset"
        );
        assert_eq!(
            fixed_version(&fixed(0, 1, 2), 0, size),
            None,
            "bad signature"
        );
    }

    #[test]
    fn reads_this_executable() {
        let exe = std::env::current_exe().unwrap();
        let version = file_version(&exe).expect("test binary has a version resource");
        let expected = crate::updater::current_version();
        assert_eq!(
            (version.0 as u32, version.1 as u32, version.2 as u32),
            (expected.0, expected.1, expected.2)
        );
        assert_eq!(file_version(&exe.with_file_name("missing.exe")), None);
    }

    #[test]
    fn identifies_processes() {
        let start = current_process_start().expect("current process start time");
        assert_eq!(
            wait_for_process_exit(0, start, 0),
            ProcessWait::InvalidIdentity
        );
        assert_eq!(
            wait_for_process_exit(std::process::id(), 0, 0),
            ProcessWait::InvalidIdentity
        );
        assert_eq!(
            wait_for_process_exit(std::process::id(), start, 0),
            ProcessWait::Timeout
        );
        assert_eq!(
            wait_for_process_exit(std::process::id(), start + 1, 0),
            ProcessWait::Reused
        );
    }
}
