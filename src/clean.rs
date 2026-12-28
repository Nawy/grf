//! Runs a cleanup: deletes the selection, counts outcomes, writes the audit log.

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Mutex,
    },
};

use anyhow::{ensure, Context, Result};

use crate::{
    delete::{self, Links, Mode, Refusal},
    format,
    platform::{self, api, in_use::InUse},
    rules::{Category, CATEGORIES},
    scan::Stamp,
    tree::{NodeId, Step, Tally, Tree},
};

/// Shared with the thread that shows progress.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
    current: Mutex<PathBuf>,
}

impl Progress {
    pub fn current(&self) -> PathBuf {
        self.current.lock().map(|path| path.clone()).unwrap_or_default()
    }
}

#[derive(Debug)]
pub struct Summary {
    pub mode: Mode,
    /// Files deleted (or that would be) and the space that frees.
    pub removed: Tally,
    /// Files left alone, by reason.
    pub kept: BTreeMap<&'static str, u64>,
    pub log: PathBuf,
    /// Why the run ended early, if it did.
    pub stopped: Option<String>,
}

/// Deletes everything selected in `tree`. One bad file never stops the run; only
/// cancelling or a log that can no longer be written does.
pub fn run(tree: Tree, mode: Mode, log: Log, progress: &Progress) -> Summary {
    run_with(tree, mode, log, progress, Category::busy)
}

/// [`run`] with a replaceable check for what keeps a whole category from going.
pub fn run_with(
    mut tree: Tree,
    mode: Mode,
    log: Log,
    progress: &Progress,
    busy: fn(Category) -> Option<Refusal>,
) -> Summary {
    let mut run = Run {
        mode,
        log,
        progress,
        removed: Tally::default(),
        kept: BTreeMap::new(),
        links_seen: HashMap::new(),
        in_use: InUse::default(),
    };
    let result = CATEGORIES.iter().try_for_each(|info| {
        // Right before each category, because earlier ones may have taken a while.
        run.keep_busy_parts(&mut tree, info.category, busy)?;
        tree.steps_in(info.category as NodeId).try_for_each(|step| run.step(step))
    });

    let Run { mut log, removed, kept, .. } = run;
    let path = log.path.clone();
    let stopped = result.err().map(|stop| stop.to_string());
    let summary = Summary { mode, removed, kept, log: path, stopped };
    // The run is over; a missing footer changes nothing.
    let _ = log.footer(&summary);
    summary
}

/// Ends a run early.
#[derive(Debug)]
enum Stop {
    Cancelled,
    LogFailed(io::Error),
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Stop::Cancelled => write!(f, "stopped by you"),
            Stop::LogFailed(error) => write!(f, "the log cannot be written: {error}"),
        }
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Stop {
        Stop::LogFailed(error)
    }
}

struct Run<'a> {
    mode: Mode,
    log: Log,
    progress: &'a Progress,
    removed: Tally,
    kept: BTreeMap<&'static str, u64>,
    /// In a dry run links stay, so this counts how many would be gone, by file.
    links_seen: HashMap<u64, u32>,
    in_use: InUse,
}

impl Run<'_> {
    fn step(&mut self, step: Step) -> Result<(), Stop> {
        self.check_cancelled()?;
        match step {
            Step::File { path, stamp } => self.file(&path, stamp)?,
            Step::Link { .. } | Step::Folder { .. } if self.mode == Mode::DryRun => {}
            Step::Link { path } => match delete::link(&path) {
                Ok(()) => self.log.note(&path, "deleted link")?,
                Err(Refusal::Missing) => {}
                Err(refusal) => {
                    self.log.note(&path, &format!("KEPT link: {}", refusal.reason()))?
                }
            },
            Step::Folder { path } => match delete::empty_folder(&path) {
                Ok(()) => self.log.note(&path, "deleted folder")?,
                // Expected whenever something inside was kept or is new.
                Err(Refusal::NotEmpty | Refusal::Missing) => {}
                Err(refusal) => {
                    self.log.note(&path, &format!("KEPT folder: {}", refusal.reason()))?;
                }
            },
        }
        Ok(())
    }

    fn file(&mut self, path: &Path, stamp: Stamp) -> Result<(), Stop> {
        if let Ok(mut current) = self.progress.current.try_lock() {
            path.clone_into(&mut current);
        }
        let result = match self.in_use.has(path) {
            true => Err(Refusal::InUse),
            false => delete::file(path, stamp, self.mode),
        };
        let result = result.map(|links| if self.is_last_link(links) { stamp.size } else { 0 });
        match &result {
            Ok(freed) => self.removed += Tally { files: 1, bytes: *freed },
            Err(refusal) => self.keep(refusal, 1),
        }
        self.progress.files.fetch_add(1, Relaxed);
        self.progress.bytes.fetch_add(stamp.size, Relaxed);
        Ok(self.log.file(path, stamp.size, &result)?)
    }

    fn is_last_link(&mut self, links: Links) -> bool {
        if links.count == 1 || self.mode == Mode::Delete {
            return links.count == 1;
        }
        let seen = self.links_seen.entry(links.file_id).or_default();
        *seen += 1;
        *seen == links.count
    }

    fn keep(&mut self, refusal: &Refusal, files: u64) {
        *self.kept.entry(refusal.reason()).or_default() += files;
    }

    fn check_cancelled(&self) -> Result<(), Stop> {
        if self.progress.cancel.load(Relaxed) {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Takes parts out of the selection that must stay as a whole because someone is
    /// using them right now.
    fn keep_busy_parts(
        &mut self,
        tree: &mut Tree,
        category: Category,
        why_busy: fn(Category) -> Option<Refusal>,
    ) -> Result<(), Stop> {
        let mut busy = Vec::new();
        if tree.category_selected(category).files > 0 {
            self.in_use = InUse::now();
            busy.extend(why_busy(category).map(|refusal| (refusal, category as NodeId)));
            // Also those without any files to offer: their empty folders would go.
            for (node, folder) in tree.programs(category) {
                let is_affected =
                    tree.selected_in(node).files > 0 || tree.total_in(node).files == 0;
                if is_affected && self.is_program_running(folder)? {
                    busy.push((Refusal::ProgramRunning, node));
                }
            }
        }
        for (refusal, node) in busy {
            let Tally { files, bytes } = tree.selected_in(node);
            if files > 0 {
                self.keep(&refusal, files);
            }
            self.progress.files.fetch_add(files, Relaxed);
            self.progress.bytes.fetch_add(bytes, Relaxed);
            let outcome = format!("KEPT {}: {}", format::files(files), refusal.reason());
            self.log.note(&tree.path(node), &outcome)?;
            tree.exclude(node);
        }
        Ok(())
    }

    /// Programs unpack themselves into a folder in Temp and may run for days. Often
    /// only one file is in use, and not necessarily one that the scan offered, so this
    /// looks at everything on disk. Removing the rest would break the program.
    fn is_program_running(&self, folder: &Path) -> Result<bool, Stop> {
        self.in_use.any_below(folder, || self.check_cancelled())
    }
}

/// Plain-text record of every outcome. Each line is written through immediately,
/// so the log is accurate even if the process dies.
pub struct Log {
    file: Box<dyn Write + Send>,
    path: PathBuf,
    /// Folder of the previous line; names below it are listed without it.
    folder: PathBuf,
    mode: Mode,
}

impl Log {
    /// The usual folder for logs on this system, as a real path.
    pub fn default_folder() -> Result<PathBuf> {
        let (base, below) = platform::log_folder().context("there is no folder for logs")?;
        let base = fs::canonicalize(&base)
            .with_context(|| format!("cannot open {}", format::path(&base)))?;
        Ok(base.join(below))
    }

    /// Creates a new log. `folder` must be a real path: if it turns out to be a link,
    /// another program could make an administrator write somewhere else.
    pub fn create_in(folder: &Path, target: &Path, mode: Mode) -> Result<Log> {
        let create = || -> Result<Log> {
            let (path, file) = create_checked(folder, "cleanup", "log")?;
            let (date, time) = api::local_time();
            let note = if mode == Mode::DryRun { "  (dry run, nothing is deleted)" } else { "" };
            let target = format::path(target);
            let title = format!("grf {}  {date} {time}  {target}{note}", env!("CARGO_PKG_VERSION"));
            Ok(Log::start(Box::new(file), path, mode, &title)?)
        };
        create().with_context(|| format!("cannot create a log in {}", format::path(folder)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Starts a log on any writer.
    pub fn start(
        file: Box<dyn Write + Send>,
        path: PathBuf,
        mode: Mode,
        title: &str,
    ) -> io::Result<Log> {
        let mut log = Log { file, path, folder: PathBuf::new(), mode };
        log.line(format_args!("{title}"))?;
        Ok(log)
    }

    fn file(&mut self, path: &Path, size: u64, result: &Result<u64, Refusal>) -> io::Result<()> {
        let folder = path.parent().unwrap_or(path);
        if folder != self.folder {
            self.line(format_args!("\n{}", format::path(folder)))?;
            self.folder = folder.to_owned();
        }
        let name = format::one_line(&path.file_name().unwrap_or_default().to_string_lossy());
        match result {
            Ok(freed) => {
                let verb = if self.mode == Mode::DryRun { "would delete" } else { "deleted" };
                let note = if *freed < size { "  (still hard-linked elsewhere)" } else { "" };
                self.line(format_args!("  {verb}  {freed:>12}  {name}{note}"))
            }
            Err(Refusal::Other(error)) => self.line(format_args!("  KEPT  {name}: {error}")),
            Err(refusal) => self.line(format_args!("  KEPT  {name}: {}", refusal.reason())),
        }
    }

    /// Outcome for anything but a single file.
    fn note(&mut self, path: &Path, outcome: &str) -> io::Result<()> {
        self.folder.clear();
        self.line(format_args!("{}  ({outcome})", format::path(path)))
    }

    fn footer(&mut self, summary: &Summary) -> io::Result<()> {
        self.line(format_args!(
            "\nTotal: {} files, {} bytes freed",
            summary.removed.files, summary.removed.bytes
        ))?;
        for (reason, count) in &summary.kept {
            self.line(format_args!("Kept: {count} ({reason})"))?;
        }
        match &summary.stopped {
            Some(why) => self.line(format_args!("Ended early: {why}")),
            None => Ok(()),
        }
    }

    pub fn line(&mut self, text: std::fmt::Arguments) -> io::Result<()> {
        let text = format!("{text}\n").replace('\n', platform::LINE_END);
        self.file.write_all(text.as_bytes())
    }
}

/// Creates a file named after the current time in a folder that is not a link.
pub fn create_checked(folder: &Path, name: &str, extension: &str) -> Result<(PathBuf, File)> {
    fs::create_dir_all(folder)?;
    ensure!(fs::canonicalize(folder)? == folder, "the folder is a link");
    let (date, time) = api::local_time();
    let stem = format!("{name}_{date}_{}", time.replace(':', "-"));
    let (path, file) = create_unique(folder, &stem, extension)?;
    ensure!(api::final_path(&file)? == path, "the folder was replaced by a link");
    Ok((path, file))
}

/// Two runs can start within the same second.
fn create_unique(folder: &Path, stem: &str, extension: &str) -> io::Result<(PathBuf, File)> {
    let mut suffix = 1;
    loop {
        let name = match suffix {
            1 => format!("{stem}.{extension}"),
            _ => format!("{stem}_{suffix}.{extension}"),
        };
        let path = folder.join(name);
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => suffix += 1,
            Err(error) => return Err(error),
        }
    }
}
