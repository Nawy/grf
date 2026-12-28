//! Moves files of apps to the Recycle Bin, together with their registry records.

use std::{
    collections::BTreeMap,
    convert::Infallible,
    fs::{File, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::Result;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

use super::{
    api,
    files::{self, Item, Places, Subject, What},
    gate,
    in_use::InUse,
    records::{Record, Registry, Tool},
    remove,
};
use crate::{clean::Log, delete::Mode, format};

/// What the user chose on the page of files.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub items: Vec<Item>,
    /// Entries in the list of installed apps.
    pub records: Vec<Record>,
}

#[derive(Debug)]
pub struct Outcome {
    pub mode: Mode,
    /// Files and folders moved, or that would be.
    pub moved: usize,
    pub bytes: u64,
    /// Files and folders left alone, by reason.
    pub kept: BTreeMap<&'static str, usize>,
    /// What became of the records, if any were selected.
    pub records: Option<remove::Outcome>,
    /// Records left alone because their app folder has to stay.
    pub records_kept: usize,
    /// App folders that could not be moved although their records are gone.
    pub without_record: usize,
    pub log: PathBuf,
    /// Why the run ended early, if it did.
    pub stopped: Option<String>,
}

pub const NO_PERMISSION: &str = "no permission";
const CHANGED: &str = "changed since the search";
const RUNNING: &str = "used by a running program";
const LINK: &str = "behind a link";
const OTHER: &str = "error, see the log";

/// Removes what was selected among the files of `subject`. `recycle` moves one path to
/// the Recycle Bin.
pub fn run(
    registry: &Registry,
    places: &Places,
    subject: &Subject,
    selection: Selection,
    mode: Mode,
    log_folder: &Path,
    recycle: fn(&Path) -> io::Result<()>,
) -> Result<Outcome> {
    let mut log = Log::create_in(log_folder, Path::new("Files of apps"), mode)?;
    // The app may have been installed again in the meantime. This has to come before the
    // records go, because they are what connects the files to the app.
    let groups = files::search(registry, places, subject)?;
    let is_same = |item: &Item| {
        groups.iter().flat_map(|group| &group.items).any(|current| {
            current.path == item.path && current.created == item.created && current.keep.is_none()
        })
    };
    let (ready, changed): (Vec<_>, Vec<_>) = selection.items.into_iter().partition(is_same);

    // Without its record nobody would find the app folder again, so both go or none.
    let stuck: Vec<&Path> = changed
        .iter()
        .chain(ready.iter().filter(|item| {
            item.what == What::Program && move_away(item, Mode::DryRun, recycle).is_err()
        }))
        .filter(|item| item.what == What::Program)
        .map(|item| item.path.as_path())
        .collect();
    let (kept, removable): (Vec<_>, Vec<_>) = selection.records.into_iter().partition(|record| {
        files::app_folder(record).is_some_and(|folder| stuck.contains(&folder.as_path()))
    });
    for record in &kept {
        log.line(format_args!("KEPT  {}: its app folder stays", record.place))?;
    }
    let removed: Vec<PathBuf> = removable.iter().filter_map(files::app_folder).collect();
    let records = match removable {
        records if records.is_empty() => None,
        records => Some(remove::run(registry, Tool::Apps, records, mode, log_folder)?),
    };
    let mut outcome = Outcome {
        mode,
        moved: 0,
        bytes: 0,
        kept: BTreeMap::new(),
        records,
        records_kept: kept.len(),
        without_record: 0,
        log: log.path().to_owned(),
        stopped: None,
    };
    let checked = ready.into_iter().map(|item| {
        let result = move_away(&item, mode, recycle);
        (item, result)
    });
    let changed = changed.into_iter().map(|item| (item, Err(Problem::from(CHANGED))));
    for (item, result) in changed.chain(checked) {
        let path = format::path(&item.path);
        let logged = match result {
            Ok(()) => {
                outcome.moved += 1;
                outcome.bytes += item.size.bytes;
                let verb = if mode == Mode::DryRun { "would move" } else { "moved" };
                log.line(format_args!("{verb} to the Recycle Bin  {path}"))
            }
            Err(Problem { reason, detail }) => {
                *outcome.kept.entry(reason).or_default() += 1;
                if removed.contains(&item.path) {
                    outcome.without_record += 1;
                }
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
            _ => OTHER,
        };
        Problem { reason, detail: error.to_string() }
    }
}

/// Moves one item after checking that it is still the one that was found.
pub fn move_away(
    item: &Item,
    mode: Mode,
    recycle: fn(&Path) -> io::Result<()>,
) -> Result<(), Problem> {
    let path = &item.path;
    if !gate::may_recycle(path) {
        return Err("protected".into());
    }
    // As long as these are open, nobody can replace a folder on the way by a link. The
    // last part may be replaced, but moving a link leaves its target alone.
    let _parents = hold_parents(path)?;
    // Asks for the right to move it, and shows what is really there.
    let itself = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = itself.metadata()?;
    if metadata.is_symlink() || !is_at(&itself, path)? {
        return Err(LINK.into());
    }
    if metadata.creation_time() != item.created {
        return Err(CHANGED.into());
    }
    drop(itself);
    let is_used = if metadata.is_dir() {
        let Ok(used) = InUse::now().any_below(path, || Ok::<(), Infallible>(()));
        used
    } else {
        super::delete::is_in_use(path)
            .unwrap_or_else(|| api::any_in_use(std::slice::from_ref(path)))
    };
    if is_used {
        return Err(RUNNING.into());
    }
    if mode == Mode::Delete {
        recycle(path)?;
    }
    Ok(())
}

/// Opens all folders above in a way that keeps them from being renamed or removed.
fn hold_parents(path: &Path) -> Result<Vec<File>, Problem> {
    let mut held = Vec::new();
    // Nobody can replace the drive.
    for folder in path.ancestors().skip(1).filter(|folder| folder.parent().is_some()) {
        let folder_itself = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(folder)?;
        if folder_itself.metadata()?.is_symlink() {
            return Err(LINK.into());
        }
        held.push(folder_itself);
    }
    Ok(held)
}

fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    let actual = api::final_path(file)?;
    Ok(format::path(&actual).to_lowercase() == format::path(path).to_lowercase())
}
