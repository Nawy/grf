//! What Docker keeps without need: how risky it is to remove, and removing it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::Ordering::Relaxed,
};

use anyhow::Result;
pub use grf_docker::{Docker, Error, Item, Kind};

use crate::{
    clean::{Log, Progress},
    delete::Mode,
    records::one_line,
    rules::RiskLevel,
};

pub struct KindInfo {
    pub title: &'static str,
    pub hint: &'static str,
    pub level: RiskLevel,
}

pub fn info(kind: Kind) -> KindInfo {
    let (title, hint, level) = match kind {
        Kind::UntaggedImage => {
            ("Untagged images", "Left over from builds, nothing uses them", RiskLevel::Safe)
        }
        Kind::BuildCache => {
            ("Build cache", "The next builds take longer without it", RiskLevel::Caution)
        }
        Kind::UnusedImage => (
            "Unused images",
            "No container has them. They must be downloaded or built again",
            RiskLevel::Caution,
        ),
        Kind::StoppedContainer => (
            "Stopped containers",
            "Files that they wrote outside of volumes are lost",
            RiskLevel::Review,
        ),
        Kind::UnusedVolume => (
            "Unused volumes",
            "May hold the only copy of data, such as a database",
            RiskLevel::Review,
        ),
    };
    KindInfo { title, hint, level }
}

/// Lists what can be removed, with texts that fit for a terminal.
pub fn find(docker: &Docker) -> Result<Vec<Item>> {
    let mut items = docker.unused()?;
    for item in &mut items {
        item.name = one_line(&item.name);
        item.detail = one_line(&item.detail);
    }
    Ok(items)
}

#[derive(Debug)]
pub struct Outcome {
    pub mode: Mode,
    /// Items removed, or that would be, and the space that frees.
    pub removed: usize,
    pub bytes: u64,
    /// Items left alone, by reason.
    pub kept: BTreeMap<&'static str, usize>,
    pub log: PathBuf,
    /// Why the run ended early, if it did.
    pub stopped: Option<String>,
}

/// Removes `selected`, which [`find`] returned earlier. Fails before anything is removed
/// if there can be no log.
pub fn run(
    docker: &Docker,
    selected: &[Item],
    mode: Mode,
    log_folder: &Path,
    progress: &Progress,
) -> Result<Outcome> {
    let mut log = Log::create_in(log_folder, Path::new("Docker"), mode)?;
    let mut outcome = Outcome {
        mode,
        removed: 0,
        bytes: 0,
        kept: BTreeMap::new(),
        log: log.path().to_owned(),
        stopped: None,
    };
    // Something may have started while the user was looking at the list.
    let current = find(docker)?;
    for item in selected {
        if progress.cancel.load(Relaxed) {
            outcome.stopped = Some("stopped by you".to_owned());
            break;
        }
        let result = match current.iter().find(|other| other.is_same(item)) {
            None => Err(Error::Changed),
            Some(now) if mode == Mode::DryRun => Ok(now.size.unwrap_or(0)),
            Some(now) => docker.remove(now),
        };
        let what = format!("{}: {}  {}", info(item.kind).title, item.name, item.id);
        let logged = match &result {
            Ok(bytes) => {
                outcome.removed += 1;
                outcome.bytes += bytes;
                let verb = if mode == Mode::DryRun { "would remove" } else { "removed" };
                log.line(format_args!("{verb}  {bytes:>12}  {what}"))
            }
            Err(error) => {
                *outcome.kept.entry(error.reason()).or_default() += 1;
                log.line(format_args!("KEPT  {what}: {}", one_line(&error.to_string())))
            }
        };
        progress.files.fetch_add(1, Relaxed);
        if let Err(error) = logged {
            outcome.stopped = Some(format!("the log cannot be written: {error}"));
            break;
        }
        if let Err(error) = result {
            if error.is_fatal() {
                outcome.stopped = Some(error.to_string());
                break;
            }
        }
    }
    // The run is over; a missing footer changes nothing.
    let _ = log.line(format_args!(
        "\r\nTotal: {} items, about {} bytes freed",
        outcome.removed, outcome.bytes
    ));
    Ok(outcome)
}
