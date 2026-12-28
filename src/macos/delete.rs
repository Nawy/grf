//! Deletes relative to an open folder.
//!
//! Checking a path and then deleting it by path leaves a gap: another program can swap a
//! folder on the way for a link in between and redirect the delete. So the folder is
//! opened first, refusing links anywhere on the way, and everything else happens inside
//! of what is open.

use std::{ffi::CString, fs::File, io, path::Path};

use super::{
    api::{c_path, file_time, open_folder, stat_in, unlink_in},
    disk, gate,
};
use crate::{
    delete::{Links, Mode, Refusal},
    scan::Stamp,
};

/// Deletes a file if it is still the one that was scanned. Returns its hard link
/// information from before: the space is freed only with the last link.
///
/// `path` must be a real path as produced by the scanner.
pub fn file(path: &Path, stamp: Stamp, mode: Mode) -> Result<Links, Refusal> {
    let (folder, name) = open_parent(path)?;
    let found = stat_in(&folder, &name)?;
    match found.st_mode & libc::S_IFMT {
        libc::S_IFREG => {}
        libc::S_IFLNK => return Err(Refusal::Redirected),
        _ => return Err(Refusal::Changed),
    }
    if stamp_of(&found) != stamp {
        return Err(Refusal::Changed);
    }
    if mode == Mode::Delete {
        unlink_in(&folder, &name, false)?;
    }
    Ok(Links { count: found.st_nlink.into(), file_id: found.st_ino })
}

/// Deletes a folder if it is empty.
pub fn empty_folder(path: &Path) -> Result<(), Refusal> {
    let (folder, name) = open_parent(path)?;
    Ok(unlink_in(&folder, &name, true)?)
}

/// Deletes a symlink, leaving its target alone.
pub fn link(path: &Path) -> Result<(), Refusal> {
    let (folder, name) = open_parent(path)?;
    if stat_in(&folder, &name)?.st_mode & libc::S_IFMT != libc::S_IFLNK {
        return Err(Refusal::Changed);
    }
    Ok(unlink_in(&folder, &name, false)?)
}

fn open_parent(path: &Path) -> Result<(File, CString), Refusal> {
    if gate::is_protected(path) {
        return Err(Refusal::Protected);
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Refusal::Protected);
    };
    Ok((open_folder(parent)?, c_path(name)?))
}

fn stamp_of(found: &libc::stat) -> Stamp {
    Stamp {
        size: disk::allocated(found.st_blocks.try_into().unwrap_or(0)),
        created: file_time(found.st_birthtime, found.st_birthtime_nsec),
        modified: file_time(found.st_mtime, found.st_mtime_nsec),
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Refusal {
        match error.raw_os_error() {
            Some(libc::EPERM | libc::EACCES) => Refusal::AccessDenied,
            Some(libc::ENOENT | libc::ENOTDIR) => Refusal::Missing,
            Some(libc::ENOTEMPTY) => Refusal::NotEmpty,
            Some(libc::ELOOP) => Refusal::Redirected,
            Some(libc::EBUSY | libc::ETXTBSY) => Refusal::InUse,
            _ => Refusal::Other(error),
        }
    }
}
