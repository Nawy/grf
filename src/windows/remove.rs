//! Removes registry entries, after writing them to a file that restores them.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use windows_sys::Win32::System::Registry::{REG_BINARY, REG_DWORD, REG_SZ};

use super::{
    records::{Contents, Record, Registry, Tool},
    registry::{Access, Key, Value},
};
use crate::{
    clean::{create_checked, Log},
    delete::Mode,
};

#[derive(Debug)]
pub struct Outcome {
    pub mode: Mode,
    /// Entries removed, or that would be.
    pub removed: usize,
    /// Entries left alone, by reason.
    pub kept: BTreeMap<&'static str, usize>,
    /// Opening this file restores what was removed.
    pub backup: Option<PathBuf>,
    pub log: PathBuf,
    /// Why the run ended early, if it did.
    pub stopped: Option<String>,
}

pub const NO_PERMISSION: &str = "no permission";
const CHANGED: &str = "changed since the search";
const NO_BACKUP: &str = "cannot be backed up";
const OTHER: &str = "error, see the log";

/// Removes `selected`, which `tool` found earlier. Fails before anything is removed if
/// there can be no log or no backup.
pub fn run(
    registry: &Registry,
    tool: Tool,
    selected: Vec<Record>,
    mode: Mode,
    log_folder: &Path,
) -> Result<Outcome> {
    let mut log = Log::create_in(log_folder, Path::new(tool.title()), mode)?;
    let mut outcome = Outcome {
        mode,
        removed: 0,
        kept: BTreeMap::new(),
        backup: None,
        log: log.path().to_owned(),
        stopped: None,
    };

    // An app may have been installed again while the user was looking at the list.
    let current = tool.find(registry)?;
    let mut ready = Vec::new();
    for record in selected {
        let keys = if !record.section.info().removable || !current.contains(&record) {
            Err(CHANGED.into())
        } else if !is_restorable(&record) {
            Err(NO_BACKUP.into())
        } else {
            open(registry, &record).map_err(Problem::from)
        };
        match keys {
            Ok(keys) => ready.push((record, keys)),
            Err(problem) => outcome.keep(&mut log, &record, problem)?,
        }
    }

    if mode == Mode::Delete && !ready.is_empty() {
        let bytes = backup(ready.iter().map(|(record, _)| record));
        let path = write_backup(&log_folder.with_file_name("backups"), &bytes)?;
        log.line(format_args!("Backup: {}\n", crate::format::path(&path)))?;
        outcome.backup = Some(path);
    }
    for (record, keys) in ready {
        let logged = match remove(&record, keys, mode) {
            Ok(()) => {
                outcome.removed += 1;
                let verb = if mode == Mode::DryRun { "would remove" } else { "removed" };
                log.line(format_args!("{verb}  {}  ({})", record.place, record.reason))
            }
            Err(error) => outcome.keep(&mut log, &record, error.into()),
        };
        if let Err(error) = logged {
            outcome.stopped = Some(format!("the log cannot be written: {error}"));
            break;
        }
    }
    // The run is over; a missing footer changes nothing.
    let _ = log.line(format_args!("\nTotal: {} entries", outcome.removed));
    Ok(outcome)
}

/// Why an entry stays: in short for the user, and in full for the log.
struct Problem {
    reason: &'static str,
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

impl Outcome {
    fn keep(&mut self, log: &mut Log, record: &Record, problem: Problem) -> io::Result<()> {
        *self.kept.entry(problem.reason).or_default() += 1;
        log.line(format_args!("KEPT  {}: {}", record.place, problem.detail))
    }
}

/// Opens everything that has to go, so that missing rights show before the first change.
/// Inner keys come first, because Windows only deletes keys without any below.
fn open(registry: &Registry, record: &Record) -> io::Result<Vec<Key>> {
    let root = registry.root(record.place.root);
    if record.place.value.is_some() {
        return Ok(vec![root.open_itself(&record.place.key, Access::Change)?]);
    }
    fn open_all(
        parent: &Key,
        path: &str,
        contents: &Contents,
        out: &mut Vec<Key>,
    ) -> io::Result<()> {
        let key = parent.open_itself(path, Access::Delete)?;
        for (name, inner) in &contents.keys {
            open_all(&key, name, inner, out)?;
        }
        out.push(key);
        Ok(())
    }
    let mut keys = Vec::new();
    open_all(root, &record.place.key, &record.contents, &mut keys)?;
    Ok(keys)
}

fn remove(record: &Record, keys: Vec<Key>, mode: Mode) -> io::Result<()> {
    if mode == Mode::DryRun {
        return Ok(());
    }
    match &record.place.value {
        Some(value) => keys.iter().try_for_each(|key| key.delete_value(value)),
        None => keys.into_iter().try_for_each(Key::delete),
    }
}

fn write_backup(folder: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let write = || -> Result<PathBuf> {
        let (path, mut file) = create_checked(folder, "registry", "reg")?;
        file.write_all(bytes)?;
        file.sync_all()?;
        ensure!(fs::read(&path)? == bytes, "it was not written correctly");
        Ok(path)
    };
    write().with_context(|| {
        format!("nothing was removed: cannot write a backup in {}", crate::format::path(folder))
    })
}

/// The file format has no way to write names with line breaks.
fn is_restorable(record: &Record) -> bool {
    fn is_fine(contents: &Contents) -> bool {
        let names = contents.values.iter().map(|value| &value.name);
        let names = names.chain(contents.keys.iter().map(|(name, _)| name));
        names.into_iter().all(|name| !name.contains(char::is_control))
            && contents.keys.iter().all(|(_, inner)| is_fine(inner))
    }
    !record.place.key.contains(char::is_control) && is_fine(&record.contents)
}

/// Content of a `.reg` file that restores these records.
pub fn backup<'a>(records: impl Iterator<Item = &'a Record>) -> Vec<u8> {
    let mut text = "\u{feff}Windows Registry Editor Version 5.00\r\n".to_owned();
    for record in records {
        write_key(&record.place.full_key(), &record.contents, &mut text);
    }
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn write_key(path: &str, contents: &Contents, out: &mut String) {
    let _ = write!(out, "\r\n[{path}]\r\n");
    for value in &contents.values {
        let name = match value.name.as_str() {
            "" => "@".to_owned(),
            name => quoted(name),
        };
        let _ = write!(out, "{name}={}\r\n", data(value));
    }
    for (name, inner) in &contents.keys {
        write_key(&format!(r"{path}\{name}"), inner, out);
    }
}

fn data(value: &Value) -> String {
    match value.kind {
        // Only if this gives exactly the same bytes; anything unusual is written as is.
        REG_SZ => {
            let text = value.as_text().filter(|text| {
                !text.contains(char::is_control) && Value::text("", text).data == value.data
            });
            if let Some(text) = text {
                return quoted(&text);
            }
        }
        REG_DWORD => {
            if let Some(number) = value.as_number() {
                return format!("dword:{number:08x}");
            }
        }
        _ => {}
    }
    let kind = match value.kind {
        REG_BINARY => String::new(),
        kind => format!("({kind:x})"),
    };
    let bytes: Vec<String> = value.data.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("hex{kind}:{}", bytes.join(","))
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}
