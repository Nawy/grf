//! Windows API access. Every `unsafe` block of the crate lives here and in `registry`.

pub mod registry;

use std::{
    ffi::{c_void, OsStr, OsString},
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    ERROR_SUCCESS, FILETIME, SYSTEMTIME,
};
use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileDispositionInfoEx, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetFileInformationByHandle, GetFinalPathNameByHandleW, GetLogicalDrives, GetVolumeInformationW,
    SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_FORCE_IMAGE_SECTION_CHECK,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_INFO_BY_HANDLE_CLASS,
};
use windows_sys::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::{
    Shell::{
        SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
        FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
    },
    WindowsAndMessaging::SW_SHOWNORMAL,
};

use crate::format;

/// A mounted local disk.
#[derive(Debug, Clone)]
pub struct Drive {
    /// Root path, for example `C:\`.
    pub root: String,
    pub label: String,
    pub filesystem: String,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn used_ratio(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        self.total.saturating_sub(self.free) as f64 / self.total as f64
    }
}

/// Lists fixed drives, leaving out any that cannot be queried (locked, unformatted).
pub fn drives() -> Vec<Drive> {
    // SAFETY: takes no arguments and only returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .filter_map(|bit| query_drive(format!("{}:\\", char::from(b'A' + bit))))
        .collect()
}

fn query_drive(root: String) -> Option<Drive> {
    let wide_root = wide(&root);
    // SAFETY: `wide_root` is a NUL-terminated string that outlives the call.
    if unsafe { GetDriveTypeW(wide_root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }

    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: the string is NUL-terminated and both out pointers refer to live locals.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide_root.as_ptr(), ptr::null_mut(), &mut total, &mut free) };
    if ok == 0 {
        return None;
    }

    let (mut label, mut filesystem) = ([0u16; 261], [0u16; 261]);
    // SAFETY: both buffers are live and passed with their exact lengths; unused outputs may be null.
    let ok = unsafe {
        GetVolumeInformationW(
            wide_root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }

    Some(Drive { root, label: from_wide(&label), filesystem: from_wide(&filesystem), total, free })
}

/// Whether a root such as `C:\` is a disk that is built in, as far as Windows knows.
pub fn is_fixed_drive(root: &str) -> bool {
    let root = wide(root);
    // SAFETY: `root` is a NUL-terminated string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

/// The real location of an open file or folder, in `\\?\X:\...` form.
pub fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: the handle is open for the lifetime of `file`; the buffer is live
        // and passed with its exact length. Flags 0 ask for the drive letter form.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        match length {
            0 => return Err(io::Error::last_os_error()),
            // On success the length excludes the NUL, so it is always smaller.
            _ if length < buffer.len() => {
                return Ok(OsString::from_wide(&buffer[..length]).into());
            }
            _ => buffer.resize(length + 1, 0),
        }
    }
}

/// The names (hard links) that share one file.
#[derive(Debug, Clone, Copy)]
pub struct Links {
    pub count: u32,
    /// The same for all links of a file, unique within a drive.
    pub file_id: u64,
}

pub fn links(file: &File) -> io::Result<Links> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the lifetime of `file` and `info` is a live local.
    match unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(Links {
            count: info.nNumberOfLinks,
            file_id: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        }),
    }
}

/// Whether any program uses one of these files, including as a loaded library.
/// Slow, but unlike opening a file it also works for read-only ones. If Windows
/// cannot tell, assumes that they are used.
pub fn any_in_use(files: &[PathBuf]) -> bool {
    if files.is_empty() {
        return false;
    }
    let names: Vec<Vec<u16>> = files.iter().map(|file| wide(&*format::path(file))).collect();
    let pointers: Vec<*const u16> = names.iter().map(|name| name.as_ptr()).collect();
    let mut session = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let (mut needed, mut count, mut reasons) = (0, 0, 0);
    // SAFETY: the key buffer has the documented size; `pointers` refers to
    // NUL-terminated strings in `names`, which outlives the calls; unused inputs are
    // null with a length of 0; the session is ended exactly once if it was started.
    unsafe {
        if RmStartSession(&mut session, 0, key.as_mut_ptr()) != ERROR_SUCCESS {
            return true;
        }
        let mut result = RmRegisterResources(
            session,
            pointers.len() as u32,
            pointers.as_ptr(),
            0,
            ptr::null(),
            0,
            ptr::null(),
        );
        if result == ERROR_SUCCESS {
            // Without room for results this fails with "more data" if there are any.
            result = RmGetList(session, &mut needed, &mut count, ptr::null_mut(), &mut reasons);
        }
        RmEndSession(session);
        result != ERROR_SUCCESS || needed > 0
    }
}

/// Deletes an open file or empty folder. The handle needs `DELETE` access.
pub fn delete_on_close(file: &File) -> io::Result<()> {
    let modern = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_FORCE_IMAGE_SECTION_CHECK
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    let result = set_information(file, FileDispositionInfoEx, &modern);
    let unsupported = [ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED];
    match result {
        // FAT and exFAT only know the classic form.
        Err(error) if unsupported.iter().any(|&code| error.raw_os_error() == Some(code as i32)) => {
            let classic = FILE_DISPOSITION_INFO { DeleteFile: 1 };
            set_information(file, FileDispositionInfo, &classic)
        }
        result => result,
    }
}

fn set_information<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, info: &T) -> io::Result<()> {
    // SAFETY: the handle is open for the lifetime of `file`; `info` is a live value
    // passed with its exact size, and the two callers pair each class with its type.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            class,
            ptr::from_ref(info).cast::<c_void>(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Current time as a Windows file time (100 ns since 1601).
pub fn now() -> u64 {
    const UNIX_EPOCH_AS_FILE_TIME: u64 = 116_444_736_000_000_000;
    let since_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH_AS_FILE_TIME + (since_unix.as_nanos() / 100) as u64
}

/// Midnight on 1 January, local time, as a file time.
pub fn year_start(year: u16) -> u64 {
    let local = SYSTEMTIME { wYear: year, wMonth: 1, wDay: 1, ..SYSTEMTIME::default() };
    let mut utc = SYSTEMTIME::default();
    let mut time = FILETIME::default();
    // SAFETY: all pointers refer to live locals; null means the current time zone.
    let converted = unsafe {
        TzSpecificLocalTimeToSystemTime(ptr::null(), &local, &mut utc) != 0
            && SystemTimeToFileTime(&utc, &mut time) != 0
    };
    assert!(converted, "years since 1601 are valid");
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Local date and time as (`2026-12-27`, `15:04:05`).
pub fn local_time() -> (String, String) {
    let mut time = SYSTEMTIME::default();
    // SAFETY: `time` is a live local that the call fills in.
    unsafe { GetLocalTime(&mut time) };
    (
        format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay),
        format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond),
    )
}

/// Local date of a file time, such as `2026-12-27`.
pub fn date(time: u64) -> String {
    let time = FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: all pointers refer to live locals; null means the current time zone.
    let converted = unsafe {
        FileTimeToSystemTime(&time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(ptr::null(), &utc, &mut local) != 0
    };
    if !converted {
        return "unknown".to_owned();
    }
    format!("{:04}-{:02}-{:02}", local.wYear, local.wMonth, local.wDay)
}

pub fn current_year() -> u16 {
    let mut time = SYSTEMTIME::default();
    // SAFETY: `time` is a live local that the call fills in.
    unsafe { GetLocalTime(&mut time) };
    time.wYear
}

/// Whether this process runs with administrator rights.
pub fn is_elevated() -> bool {
    let mut token = ptr::null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    // SAFETY: the pseudo handle of the current process is always valid; the token is
    // used only if opening it worked and is closed once; `elevation` is a live local
    // passed with its exact size.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            ptr::from_mut(&mut elevation).cast::<c_void>(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

/// Starts this program again in a window of its own, after Windows asked for consent.
pub fn run_as_administrator(arguments: &str) -> io::Result<()> {
    execute("runas", std::env::current_exe()?.as_os_str(), arguments)
}

/// Starts a program in a window of its own. If it needs administrator rights, Windows
/// asks for consent.
pub fn start(program: &Path, arguments: &str) -> io::Result<()> {
    execute("open", program.as_os_str(), arguments)
}

fn execute(verb: &str, program: &OsStr, arguments: &str) -> io::Result<()> {
    let (verb, program, arguments) = (wide(verb), wide(program), wide(arguments));
    // SAFETY: all strings are NUL-terminated and outlive the call; the window and the
    // folder are optional.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            program.as_ptr(),
            arguments.as_ptr(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Not a real handle: values up to 32 are errors.
    if result as usize > 32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Moves a file or folder to the Recycle Bin. If it does not fit in there, Windows asks
/// the user whether to delete it for good.
pub fn recycle(path: &Path) -> io::Result<()> {
    // The list of paths ends with a second NUL.
    let mut from = wide(&*format::path(path));
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        fFlags: (FOF_ALLOWUNDO
            | FOF_NOCONFIRMATION
            | FOF_WANTNUKEWARNING
            | FOF_SILENT
            | FOF_NOERRORUI) as u16,
        ..SHFILEOPSTRUCTW::default()
    };
    // SAFETY: `from` is a live list of one path that ends with two NULs; everything else
    // is optional; COM is closed only if it was opened here.
    let result = unsafe {
        let opened = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let result = SHFileOperationW(&mut operation);
        if opened >= 0 {
            CoUninitialize();
        }
        result
    };
    if result != 0 {
        return Err(io::Error::other(format!("Windows could not move it (code {result})")));
    }
    if operation.fAnyOperationsAborted != 0 || path.symlink_metadata().is_ok() {
        return Err(io::Error::other("it was not moved"));
    }
    Ok(())
}

/// Whether Windows Update is active. If it cannot be determined, assumes it is.
pub fn update_service_running() -> bool {
    may_be_running(service_state("wuauserv"))
}

fn may_be_running(state: Option<u32>) -> bool {
    state != Some(SERVICE_STOPPED)
}

fn service_state(name: &str) -> Option<u32> {
    let name = wide(name);
    // SAFETY: null names select the local machine and default database; `name` is
    // NUL-terminated; every handle is checked before use and closed exactly once.
    unsafe {
        let manager = OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return None;
        }
        let service = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS);
        let mut status = SERVICE_STATUS::default();
        let ok = !service.is_null() && QueryServiceStatus(service, &mut status) != 0;
        if !service.is_null() {
            CloseServiceHandle(service);
        }
        CloseServiceHandle(manager);
        ok.then_some(status.dwCurrentState)
    }
}

/// Text in the 8-bit encoding of this PC.
pub fn ansi_text(bytes: &[u8]) -> String {
    let Ok(length) = i32::try_from(bytes.len()) else { return String::new() };
    // Never more characters than bytes.
    let mut units = vec![0u16; bytes.len()];
    if bytes.is_empty() {
        return String::new();
    }
    // SAFETY: both buffers are live and passed with their exact lengths.
    let count = unsafe {
        MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), length, units.as_mut_ptr(), length)
    };
    String::from_utf16_lossy(&units[..count.max(0) as usize])
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_state_is_known_for_real_services_only() {
        assert!(service_state("wuauserv").is_some());
        assert_eq!(service_state("grf-no-such-service"), None);
        assert!(may_be_running(None) && !may_be_running(Some(SERVICE_STOPPED)));
    }

    #[test]
    fn system_drive_is_listed_with_plausible_sizes() {
        let system = std::env::var("SystemDrive").unwrap();
        let drives = drives();
        let drive = drives.iter().find(|drive| drive.root.starts_with(&system)).unwrap();
        assert!(drive.total > 0 && drive.free <= drive.total);
        assert!(!drive.filesystem.is_empty());
    }
}
