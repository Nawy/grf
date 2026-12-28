//! System calls. Every `unsafe` block for macOS is here and in `delete`.

use std::{
    env,
    ffi::{CStr, CString, OsStr},
    fs::{self, File},
    io, mem,
    os::{
        fd::AsRawFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};

use objc2_foundation::{NSFileManager, NSString, NSURL};

use crate::drive::Drive;

/// File times count from 1601, as on Windows.
const SECONDS_TO_1970: i64 = 11_644_473_600;
const UNITS_PER_SECOND: i64 = 10_000_000;

/// The home folder, as a real path.
pub fn home() -> Option<PathBuf> {
    fs::canonicalize(env::var_os("HOME")?).ok()
}

/// Whether macOS itself is on this disk.
pub fn is_system_drive(drive: &Drive) -> bool {
    drive.root == "/"
}

/// Lists local disks that show in the Finder.
pub fn drives() -> Vec<Drive> {
    let mut drives: Vec<Drive> = drive(Path::new("/"), startup_name()).into_iter().collect();
    let volumes = fs::read_dir("/Volumes").into_iter().flatten().flatten();
    let mut others: Vec<Drive> = volumes
        // The startup disk is a link here.
        .filter(|volume| volume.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|volume| {
            drive(&volume.path(), volume.file_name().to_string_lossy().into_owned())
        })
        .collect();
    others.sort_by(|a, b| a.root.cmp(&b.root));
    drives.extend(others);
    drives
}

fn startup_name() -> String {
    let volumes = fs::read_dir("/Volumes").into_iter().flatten().flatten();
    volumes
        .filter(|volume| fs::read_link(volume.path()).is_ok_and(|target| target == Path::new("/")))
        .map(|volume| volume.file_name().to_string_lossy().into_owned())
        .next()
        .unwrap_or_else(|| "Startup disk".to_owned())
}

fn drive(root: &Path, label: String) -> Option<Drive> {
    let path = c_path(root).ok()?;
    // SAFETY: all-zero is a valid value of this struct of numbers and arrays.
    let mut info: libc::statfs = unsafe { mem::zeroed() };
    // SAFETY: the path ends with a zero and the buffer has the right type.
    if unsafe { libc::statfs(path.as_ptr(), &mut info) } != 0 {
        return None;
    }
    let is_mounted_here = text(&info.f_mntonname) == root.as_os_str().as_bytes();
    if !is_mounted_here || info.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return None;
    }
    let block = u64::from(info.f_bsize);
    Some(Drive {
        root: root.to_string_lossy().into_owned(),
        label,
        filesystem: String::from_utf8_lossy(text(&info.f_fstypename)).into_owned(),
        total: info.f_blocks * block,
        free: info.f_bavail * block,
    })
}

/// The part before the first zero.
fn text(buffer: &[libc::c_char]) -> &[u8] {
    // SAFETY: `c_char` and `u8` have the same size and any value is valid for both.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len()) };
    CStr::from_bytes_until_nul(bytes).map_or(bytes, CStr::to_bytes)
}

pub fn c_path(path: impl AsRef<OsStr>) -> io::Result<CString> {
    Ok(CString::new(path.as_ref().as_bytes())?)
}

/// Where an open file really is.
pub fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: the call writes at most `PATH_MAX` bytes, which is how long the buffer is.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let length = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
    buffer.truncate(length);
    Ok(std::ffi::OsString::from_vec(buffer).into())
}

/// A file time from seconds since 1970; 0 for anything before 1601.
pub fn file_time(seconds: i64, nanoseconds: i64) -> u64 {
    let units = seconds
        .checked_add(SECONDS_TO_1970)
        .and_then(|seconds| seconds.checked_mul(UNITS_PER_SECOND))
        .and_then(|units| units.checked_add(nanoseconds / 100));
    units.and_then(|units| units.try_into().ok()).unwrap_or(0)
}

/// The current time as a file time.
pub fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    file_time(now.as_secs() as i64, now.subsec_nanos().into())
}

/// Local midnight at the start of a year, as a file time.
pub fn year_start(year: u16) -> u64 {
    // SAFETY: all-zero is a valid value; the time zone pointer is not read.
    let mut start: libc::tm = unsafe { mem::zeroed() };
    start.tm_year = i32::from(year) - 1900;
    start.tm_mday = 1;
    start.tm_isdst = -1;
    // SAFETY: the pointer is valid for the call.
    file_time(unsafe { libc::mktime(&mut start) }, 0)
}

/// Reads a time like `2024-05-01 10:00:00 +0000`.
pub fn parse_utc(text: &str) -> Option<u64> {
    let mut numbers = text.strip_suffix(" +0000")?.split(['-', ' ', ':']).map(str::parse::<i32>);
    let mut next = || numbers.next()?.ok();
    // SAFETY: all-zero is a valid value; the time zone pointer is not read.
    let mut time: libc::tm = unsafe { mem::zeroed() };
    time.tm_year = next()? - 1900;
    time.tm_mon = next()? - 1;
    time.tm_mday = next()?;
    time.tm_hour = next()?;
    time.tm_min = next()?;
    time.tm_sec = next()?;
    // SAFETY: the pointer is valid for the call.
    Some(file_time(unsafe { libc::timegm(&mut time) }, 0))
}

fn local(time: u64) -> libc::tm {
    let seconds = (time / UNITS_PER_SECOND as u64) as i64 - SECONDS_TO_1970;
    // SAFETY: all-zero is a valid value, which stays if the call fails.
    let mut local: libc::tm = unsafe { mem::zeroed() };
    // SAFETY: both pointers are valid for the call.
    unsafe { libc::localtime_r(&seconds, &mut local) };
    local
}

/// Date and time now, such as `2024-05-01` and `10:00:00`.
pub fn local_time() -> (String, String) {
    let now = now();
    let time = local(now);
    (date(now), format!("{:02}:{:02}:{:02}", time.tm_hour, time.tm_min, time.tm_sec))
}

/// The local date of a file time.
pub fn date(time: u64) -> String {
    let time = local(time);
    format!("{:04}-{:02}-{:02}", time.tm_year + 1900, time.tm_mon + 1, time.tm_mday)
}

pub fn current_year() -> u16 {
    (local(now()).tm_year + 1900) as u16
}

/// Whether the terminal has full disk access. Only then can this file be opened, and
/// trying does not make macOS ask the user.
pub fn is_elevated() -> bool {
    home().is_some_and(|home| {
        File::open(home.join("Library/Application Support/com.apple.TCC/TCC.db")).is_ok()
    })
}

/// Moves a file or folder to the Trash, like the Finder does.
pub fn trash(path: &Path) -> io::Result<()> {
    let text = path.to_str().ok_or_else(|| io::Error::other("the name is not valid text"))?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(
        |error| {
            // NSFileReadNoPermissionError and NSFileWriteNoPermissionError.
            let kind = match error.code() {
                257 | 513 => io::ErrorKind::PermissionDenied,
                _ => io::ErrorKind::Other,
            };
            io::Error::new(kind, error.localizedDescription().to_string())
        },
    )
}

/// Opens a folder without following a link anywhere on the way.
pub fn open_folder(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)
}

/// What a name in an open folder stands for, never what a link points to.
pub fn stat_in(folder: &File, name: &CStr) -> io::Result<libc::stat> {
    // SAFETY: all-zero is a valid value of this struct of numbers.
    let mut found: libc::stat = unsafe { mem::zeroed() };
    // SAFETY: the descriptor is open, the name ends with a zero, the buffer is right.
    let result = unsafe {
        libc::fstatat(
            folder.as_raw_fd(),
            name.as_ptr(),
            ptr::from_mut(&mut found),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        Ok(found)
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Removes a name from an open folder: a file, a link or, if asked for, an empty folder.
pub fn unlink_in(folder: &File, name: &CStr, is_folder: bool) -> io::Result<()> {
    let flags = if is_folder { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: the descriptor is open and the name ends with a zero.
    if unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_convert_both_ways() {
        let time = parse_utc("2024-05-01 12:00:00 +0000").unwrap();
        assert_eq!(time, file_time(1_714_564_800, 0));
        assert_eq!(date(time), "2024-05-01");
        assert_eq!(parse_utc("(null)"), None);
        assert_eq!(date(year_start(2020)), "2020-01-01");
        assert_eq!(file_time(-SECONDS_TO_1970 - 1, 0), 0);
        assert!(date(now()).starts_with(&current_year().to_string()));
    }

    #[test]
    fn the_startup_disk_comes_first() {
        let drives = drives();
        assert!(is_system_drive(&drives[0]) && drives[0].total > drives[0].free);
        assert!(!drives[0].label.is_empty());
    }
}
