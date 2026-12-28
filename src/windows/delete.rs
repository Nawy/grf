//! Deletes through an open handle.
//!
//! Checking a path and then deleting it by path leaves a gap: another user can
//! swap a parent folder for a junction in between and redirect the delete. So the
//! item is opened first, all checks run on the open handle, and the delete goes
//! through that same handle.

use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
        ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
    },
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_WRITE_DATA,
    },
};

use super::{api, gate};
use crate::{
    delete::{Links, Mode, Refusal},
    scan::Stamp,
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// Deletes a file if it is still the one that was scanned. Returns its hard link
/// information from before: the space is freed only with the last link.
///
/// `path` must be a real path as produced by the scanner.
pub fn file(path: &Path, stamp: Stamp, mode: Mode) -> Result<Links, Refusal> {
    // Sharing nothing makes this fail if anyone else has the file open.
    let file = open_verified(path, 0)?;
    let metadata = file.metadata()?;
    if metadata.is_dir() || Stamp::of(&metadata) != stamp {
        return Err(Refusal::Changed);
    }
    let links = api::links(&file)?;
    if mode == Mode::Delete {
        api::delete_on_close(&file).map_err(|error| match Refusal::from(error) {
            // The handle was granted delete access, so the only thing in the way is
            // that the file is loaded as a program or library.
            Refusal::AccessDenied => Refusal::InUse,
            refusal => refusal,
        })?;
    }
    Ok(links)
}

/// Whether any program has this file open or runs it. `None` means that the file
/// denies the check; ask [`api::any_in_use`], which is much slower.
pub fn is_in_use(path: &Path) -> Option<bool> {
    // Loading a program closes its file but blocks writing, so ask for that too.
    let writable = OpenOptions::new()
        .access_mode(DELETE | FILE_WRITE_DATA)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(Refusal::from);
    match writable {
        Err(Refusal::AccessDenied) => None,
        result => Some(matches!(result, Err(Refusal::InUse))),
    }
}

/// Deletes a folder if it is empty.
pub fn empty_folder(path: &Path) -> Result<(), Refusal> {
    let folder = open_verified(path, SHARE_ALL)?;
    if !folder.metadata()?.is_dir() {
        return Err(Refusal::Changed);
    }
    Ok(api::delete_on_close(&folder)?)
}

/// Deletes a symlink or junction, leaving its target alone.
pub fn link(path: &Path) -> Result<(), Refusal> {
    let link = open_in_place(path, SHARE_ALL)?;
    if !link.metadata()?.is_symlink() {
        return Err(Refusal::Changed);
    }
    Ok(api::delete_on_close(&link)?)
}

/// Opens a file or folder that is not a link.
fn open_verified(path: &Path, share: u32) -> Result<File, Refusal> {
    let file = open_in_place(path, share)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Refusal::Redirected);
    }
    Ok(file)
}

/// Opens the item itself, never a link's target, and makes sure it is where we think.
fn open_in_place(path: &Path, share: u32) -> Result<File, Refusal> {
    if gate::is_protected(path) {
        return Err(Refusal::Protected);
    }
    let file = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(share)
        // Backup semantics is what allows opening folders.
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let actual = api::final_path(&file)?;
    if !actual.as_os_str().eq_ignore_ascii_case(path.as_os_str()) {
        return Err(Refusal::Redirected);
    }
    Ok(file)
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Refusal {
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_USER_MAPPED_FILE) => {
                Refusal::InUse
            }
            Some(ERROR_ACCESS_DENIED) => Refusal::AccessDenied,
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Refusal::Missing,
            Some(ERROR_DIR_NOT_EMPTY) => Refusal::NotEmpty,
            _ => Refusal::Other(error),
        }
    }
}
