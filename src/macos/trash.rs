//! Moves apps and their files to the Trash.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use anyhow::Result;

use super::{
    api::{c_path, open_folder, stat_in},
    apps::Places,
    files::{self, Item, Subject},
    gate::may_trash,
    in_use::InUse,
};
use crate::{clean::Log, delete::Mode, format};

#[derive(Debug)]
pub struct Outcome {
    pub mode: Mode,
    /// Files and folders moved, or that would be.
    pub moved: usize,
    pub bytes: u64,
    /// Files and folders left alone, by reason.
    pub kept: BTreeMap<&'static str, usize>,
    pub log: PathBuf,
    /// Why the run ended early, if it did.
    pub stopped: Option<String>,
}

pub const NO_PERMISSION: &str = "no permission";
const CHANGED: &str = "changed since the search";
const RUNNING: &str = "used by a running program";
const LINK: &str = "behind a link";
const OTHER: &str = "error, see the log";

/// Moves what was selected among the files of `subject`. `trash` moves one path.
pub fn run(
    places: &Places,
    subject: &Subject,
    selection: Vec<Item>,
    mode: Mode,
    log_folder: &Path,
    trash: fn(&Path) -> io::Result<()>,
) -> Result<Outcome> {
    let mut log = Log::create_in(log_folder, Path::new("Files of apps"), mode)?;
    // The app may be back or running by now.
    let in_use = InUse::now();
    let groups = files::find(places, subject, &in_use);
    let is_same = |item: &Item| {
        groups.iter().flat_map(|group| &group.items).any(|current| {
            current.path == item.path && current.identity == item.identity && current.keep.is_none()
        })
    };
    let mut outcome = Outcome {
        mode,
        moved: 0,
        bytes: 0,
        kept: BTreeMap::new(),
        log: log.path().to_owned(),
        stopped: None,
    };
    for item in selection {
        let result = if is_same(&item) {
            move_away(&item, mode, &in_use, trash)
        } else {
            Err(CHANGED.into())
        };
        let path = format::path(&item.path);
        let logged = match result {
            Ok(()) => {
                outcome.moved += 1;
                outcome.bytes += item.size.bytes;
                let verb = if mode == Mode::DryRun { "would move" } else { "moved" };
                log.line(format_args!("{verb} to the Trash  {path}"))
            }
            Err(Problem { reason, detail }) => {
                *outcome.kept.entry(reason).or_default() += 1;
                log.line(format_args!("KEPT  {path}: {detail}"))
            }
        };
        if let Err(error) = logged {
            outcome.stopped = Some(format!("the log cannot be written: {error}"));
            break;
        }
    }
    // The run is over; a missing footer changes nothing.
    let _ = log.line(format_args!("\nTotal: {} items", outcome.moved));
    Ok(outcome)
}

/// Why an item stays: in short for the user, and in full for the log.
#[derive(Debug)]
pub struct Problem {
    pub reason: &'static str,
    detail: String,
}

impl From<&'static str> for Problem {
    fn from(reason: &'static str) -> Problem {
        Problem { reason, detail: reason.to_owned() }
    }
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Problem {
        let reason = match error.kind() {
            io::ErrorKind::PermissionDenied => NO_PERMISSION,
            io::ErrorKind::NotFound => CHANGED,
            _ if error.raw_os_error() == Some(libc::ELOOP) => LINK,
            _ => OTHER,
        };
        Problem { reason, detail: error.to_string() }
    }
}

/// Moves one item after checking that it is still the one that was found.
pub fn move_away(
    item: &Item,
    mode: Mode,
    in_use: &InUse,
    trash: fn(&Path) -> io::Result<()>,
) -> Result<(), Problem> {
    let path = &item.path;
    if !may_trash(path) {
        return Err("protected".into());
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err("protected".into());
    };
    // Fails if any folder on the way is a link.
    let found = stat_in(&open_folder(parent)?, &c_path(name)?)?;
    if found.st_mode & libc::S_IFMT == libc::S_IFLNK {
        return Err(LINK.into());
    }
    if (found.st_dev as u64, found.st_ino) != item.identity {
        return Err(CHANGED.into());
    }
    if in_use.is_used(path) {
        return Err(RUNNING.into());
    }
    if mode == Mode::Delete {
        trash(path)?;
    }
    Ok(())
}
