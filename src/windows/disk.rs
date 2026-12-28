//! What is in a folder. Windows sends sizes, times and attributes along with the names.

use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT,
};

use crate::{
    rules::Entry,
    scan::{Listing, Stamp},
};

/// Links lead elsewhere; the others are cloud files whose data is not on this disk.
/// Windows hides the reparse flag of cloud files from most programs, hence the rest.
const SKIPPED_ATTRIBUTES: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

pub fn stamp(metadata: &fs::Metadata) -> Stamp {
    Stamp {
        size: metadata.file_size(),
        created: metadata.creation_time(),
        modified: metadata.last_write_time(),
    }
}

/// Turns user input such as `C`, `C:` or `.\folder` into the real path of a folder.
pub fn resolve(target: &str) -> Result<PathBuf> {
    let target = match target.trim_end_matches(['\\', '/']).as_bytes() {
        [letter] | [letter, b':'] if letter.is_ascii_alphabetic() => {
            format!("{}:\\", char::from(letter.to_ascii_uppercase()))
        }
        _ => target.to_owned(),
    };
    let path = fs::canonicalize(&target).with_context(|| format!("cannot open {target}"))?;
    if !path.is_dir() {
        bail!("{target} is not a folder");
    }
    Ok(path)
}

pub(crate) fn list(folder: &Path) -> io::Result<Listing> {
    let mut listing = Listing::default();
    for item in fs::read_dir(folder)? {
        let item = item?;
        let metadata = item.metadata()?;
        let Stamp { size, created, modified } = stamp(&metadata);
        let entry = Entry { name: item.file_name(), size, created, modified };
        let kind = if metadata.is_symlink() {
            &mut listing.links
        } else if metadata.file_attributes() & SKIPPED_ATTRIBUTES != 0 {
            &mut listing.online
        } else if metadata.is_dir() {
            &mut listing.folders
        } else {
            &mut listing.files
        };
        kind.push(entry);
    }
    Ok(listing)
}
