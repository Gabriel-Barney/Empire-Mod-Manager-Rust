//! Thin wrappers around the Windows APIs the manager needs.

#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, GetLogicalDrives,
    VS_FIXEDFILEINFO, VerQueryValueW,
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
    MB_OK, MessageBoxW, SW_SHOWNORMAL,
};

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
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|root| unsafe { GetDriveTypeW(wide(root).as_ptr()) } == 3) // DRIVE_FIXED
        .collect()
}

pub fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0 || metadata.file_type().is_symlink()
}

/// True when a process with this executable name (e.g. `StarWarsG.exe`) is running.
pub fn process_running(exe_name: &str) -> bool {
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
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(target).as_ptr(),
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
    unsafe {
        MessageBoxW(null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), style);
    }
}

/// Major, minor, build and revision from an executable's version resource.
pub fn file_version(path: &std::path::Path) -> Option<(u16, u16, u16, u16)> {
    let name = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), null_mut());
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut core::ffi::c_void = null_mut();
        let mut length = 0u32;
        if VerQueryValueW(
            data.as_ptr().cast(),
            wide("\\").as_ptr(),
            &mut info,
            &mut length,
        ) == 0
            || info.is_null()
        {
            return None;
        }
        let info = &*(info as *const VS_FIXEDFILEINFO);
        Some((
            (info.dwFileVersionMS >> 16) as u16,
            (info.dwFileVersionMS & 0xffff) as u16,
            (info.dwFileVersionLS >> 16) as u16,
            (info.dwFileVersionLS & 0xffff) as u16,
        ))
    }
}

fn filetime(value: FILETIME) -> u64 {
    ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64
}

/// Creation time of the current process, used to identify it to the update helper.
pub fn current_process_start() -> u64 {
    unsafe { process_start(GetCurrentProcess()).unwrap_or_default() }
}

unsafe fn process_start(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    (unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0)
        .then(|| filetime(created))
}

/// Wait for a specific process instance (pid + start time) to exit.
/// Returns false when it is still running after the timeout.
pub fn wait_for_process_exit(pid: u32, started: u64, timeout_ms: u32) -> bool {
    unsafe {
        let handle = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            return true; // Already exited.
        }
        let same = process_start(handle) == Some(started);
        let exited = !same || WaitForSingleObject(handle, timeout_ms) == 0;
        CloseHandle(handle);
        exited
    }
}

/// Monitor work area (physical pixels) and DPI for the monitor nearest a rectangle.
pub fn monitor_for(rect: crate::prefs::PixelRect) -> Option<(crate::prefs::PixelRect, i32)> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let r = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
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

/// Give this process's visible top-level windows the navy caption of the theme.
pub fn style_title_bars() {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    unsafe extern "system" fn visit(window: HWND, _: LPARAM) -> i32 {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            if pid == std::process::id() && IsWindowVisible(window) != 0 {
                let set = |attribute: u32, value: u32| {
                    DwmSetWindowAttribute(window, attribute, (&value as *const u32).cast(), 4);
                };
                set(20, 1); // Immersive dark mode
                set(35, 0x0026_1A12); // Caption colour (BGR of 18,26,38)
                set(36, 0x00F7_F0EB); // Caption text
                set(34, 0x004C_3A2C); // Border
            }
            1
        }
    }
    unsafe {
        EnumWindows(Some(visit), 0);
    }
}
