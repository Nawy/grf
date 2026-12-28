//! What is in a folder.

use std::{
    fs, io,
    os::{darwin::fs::MetadataExt as _, unix::fs::MetadataExt as _},
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};

use super::api::file_time;
use crate::{
    rules::Entry,
    scan::{Listing, Stamp},
};

/// The content is only in the cloud, and reading it would bring it back.
const SF_DATALESS: u32 = 0x4000_0000;

pub fn stamp(metadata: &fs::Metadata) -> Stamp {
    Stamp {
        size: allocated(metadata.blocks()),
        created: file_time(metadata.st_birthtime(), metadata.st_birthtime_nsec()),
        modified: file_time(metadata.mtime(), metadata.mtime_nsec()),
    }
}

/// The space that a file takes, which is far less than its length if it has holes, as
/// disk images of virtual machines do.
pub fn allocated(blocks: u64) -> u64 {
    blocks * 512
}

/// Turns user input such as `/` or `./folder` into the real path of a folder.
pub fn resolve(target: &str) -> Result<PathBuf> {
    let path = fs::canonicalize(target).with_context(|| format!("cannot open {target}"))?;
    if !path.is_dir() {
        bail!("{target} is not a folder");
    }
    Ok(path)
}

pub(crate) fn list(folder: &Path) -> io::Result<Listing> {
    let volume = fs::symlink_metadata(folder)?.dev();
    let mut listing = Listing::default();
    for item in fs::read_dir(folder)? {
        let item = item?;
        let metadata = match item.metadata() {
            Ok(metadata) => metadata,
            // Gone since the folder was read, which is normal for temporary files.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let Stamp { size, created, modified } = stamp(&metadata);
        let entry = Entry { name: item.file_name(), size, created, modified };
        let is_elsewhere = metadata.dev() != volume || metadata.st_flags() & SF_DATALESS != 0;
        let kind = if metadata.is_symlink() {
            &mut listing.links
        } else if is_elsewhere {
            &mut listing.online
        } else if metadata.is_dir() {
            &mut listing.folders
        } else if metadata.is_file() {
            &mut listing.files
        } else {
            // Sockets, pipes and devices: some program expects them.
            &mut listing.online
        };
        kind.push(entry);
    }
    Ok(listing)
}
