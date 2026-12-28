//! Parallel walk that reports classified files, one batch per folder.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread,
};

use anyhow::{bail, Result};

use crate::{
    format,
    platform::{
        disk,
        gate::{self, is_protected_name},
        rules::{has_program, SKIPPED},
    },
    rules::{Category, Entry, Folder, OldFiles, RuleSet},
};

const MAX_THREADS: usize = 16;
/// Folders found between two frames of the interface; a full channel stops the walk.
const CHANNEL_CAPACITY: usize = 32 * 1024;

/// A project with more items than this counts as active rather than being searched on.
const MAX_ACTIVITY_CHECKS: usize = 50_000;

/// Files of one category found directly in one folder.
#[derive(Debug)]
pub struct Batch {
    pub folder: PathBuf,
    pub category: Category,
    pub files: Vec<FoundFile>,
    /// Links to remove along with the folder. Their targets are never touched.
    pub links: Vec<OsString>,
    /// Whether the folder itself may go once it is empty.
    pub removable: bool,
    /// Set if this folder belongs to one program that may be running: the top folder of
    /// that program in Temp, or any folder with a program in a search for old files.
    /// Nothing here may go while the program runs.
    pub program: Option<PathBuf>,
    /// Search for old files: something in here is recent or must stay, so neither this
    /// folder nor those above it are old as a whole.
    pub recent: bool,
    /// Search for old files: a project or program, to be offered as a whole or not at all.
    pub whole: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    pub name: OsString,
    /// Search for old files: not worth listing unless its whole folder is.
    pub trifle: bool,
    pub stamp: Stamp,
}

/// What identifies the content of a file without reading it. Package managers write
/// fixed modified times, so the creation time is what gives a replaced file away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub created: u64,
    pub modified: u64,
}

impl Stamp {
    pub fn of(metadata: &fs::Metadata) -> Stamp {
        disk::stamp(metadata)
    }
}

/// Live counters, readable while the scan runs.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    /// Folders that could not be opened.
    pub denied: AtomicU64,
    /// Items refused by the security gate.
    pub gated: AtomicU64,
    current: Mutex<PathBuf>,
}

impl Progress {
    pub fn current_folder(&self) -> PathBuf {
        self.current.lock().map(|path| path.clone()).unwrap_or_default()
    }
}

/// A running scan. It is finished once `batches` disconnects; dropping it cancels.
pub struct Scan {
    pub batches: Receiver<Batch>,
    pub progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

impl Scan {
    /// Starts walking `root`, which must be a real path from [`resolve`].
    pub fn start(root: PathBuf, rules: RuleSet) -> Result<Scan> {
        let off_limits = match rules.as_old_files() {
            // The gate protects the root of a drive itself, but not what is in it.
            Some(old) => {
                root.parent().is_some()
                    && root
                        .ancestors()
                        .any(|folder| folder.parent().is_some() && old.is_off_limits(folder))
            }
            None => is_off_limits(&root),
        };
        if off_limits {
            bail!("{} is protected and will not be scanned", format::path(&root));
        }
        if let Some(old) = rules.as_old_files() {
            if let Some(project) = enclosing_project(old, &root) {
                bail!(
                    "{} is part of the project or program in {}; search that folder instead",
                    format::path(&root),
                    format::path(project)
                );
            }
            return Scan::walk(rules, Job::plain(root));
        }
        let is_zone_root = matches!(rules.folder(&root), Folder::Zone(_));
        let program = rules.program_folder(&root);
        let zone = match rules.scan_root(&root) {
            Folder::Zone(category) => Some(category),
            Folder::Plain => None,
            Folder::Skip => bail!("{SKIPPED}"),
        };
        Scan::walk(rules, Job { zone, is_zone_root, program, ..Job::plain(root) })
    }

    fn walk(rules: RuleSet, job: Job) -> Result<Scan> {
        let threads = thread::available_parallelism().map_or(4, usize::from).min(MAX_THREADS);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;

        let (sender, batches) = sync_channel(CHANNEL_CAPACITY);
        let progress = Arc::new(Progress::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let walker = Walker { rules, progress: progress.clone(), cancel: cancel.clone(), sender };
        thread::spawn(move || {
            if !walker.is_left_alone(&job) {
                pool.scope(|scope| walker.visit(scope, job));
            }
        });
        Ok(Scan { batches, progress, cancel })
    }
}

pub use disk::resolve;

/// Old files of a project are needed as long as anyone uses the rest, which a search
/// that starts inside of it would not see.
fn enclosing_project<'a>(old: &OldFiles, folder: &'a Path) -> Option<&'a Path> {
    folder
        .ancestors()
        .take_while(|folder| !old.is_drive_root(folder))
        .skip(1)
        .find(|folder| list(folder).is_ok_and(|listing| old.is_whole(folder, listing.all())))
}

fn is_off_limits(folder: &Path) -> bool {
    gate::is_protected(folder) && !gate::leads_to_exemption(folder)
}

struct Job {
    folder: PathBuf,
    zone: Option<Category>,
    removable: bool,
    is_zone_root: bool,
    program: Option<PathBuf>,
}

impl Job {
    /// A folder outside of any zone.
    fn plain(folder: PathBuf) -> Job {
        Job { folder, zone: None, removable: false, is_zone_root: false, program: None }
    }
}

struct Walker {
    rules: RuleSet,
    progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
    sender: SyncSender<Batch>,
}

impl Walker {
    fn visit<'scope>(&'scope self, scope: &rayon::Scope<'scope>, job: Job) {
        if self.cancel.load(Relaxed) {
            return;
        }
        if let Ok(mut current) = self.progress.current.try_lock() {
            current.clone_from(&job.folder);
        }
        let Ok(listing) = list(&job.folder) else {
            self.progress.denied.fetch_add(1, Relaxed);
            if self.rules.as_old_files().is_some() {
                self.send(Batch { recent: true, ..Batch::empty(job.folder, Category::OldFiles) });
            }
            return;
        };
        self.progress.files.fetch_add(listing.files.len() as u64, Relaxed);
        if let Some(old) = self.rules.as_old_files() {
            return self.visit_old(scope, old, job, listing);
        }
        let Listing { files, folders, links, .. } = listing;

        for folder in &folders {
            if let Some(job) = self.enter(&job, &files, folder) {
                scope.spawn(move |scope| self.visit(scope, job));
            }
        }
        match job.zone {
            Some(category) => self.report_zone_folder(job, category, files, links),
            None => self.report_loose_files(&job.folder, &files),
        }
    }

    /// Reports the old files of a folder and what the tree needs to know to tell whether
    /// the folder is old as a whole.
    fn visit_old<'scope>(
        &'scope self,
        scope: &rayon::Scope<'scope>,
        old: &OldFiles,
        job: Job,
        listing: Listing,
    ) {
        let whole = old.is_whole(&job.folder, listing.all());
        let Listing { files, folders, links, online } = listing;
        // An empty folder that someone made lately stays.
        let removable = job.removable || !files.is_empty() || !folders.is_empty();
        // What is only online stays, and it might be new. New links count like files.
        let mut recent = !online.is_empty() || links.iter().any(|link| !old.is_old(link));
        for folder in &folders {
            let path = job.folder.join(&folder.name);
            if old.is_off_limits(&path) {
                self.progress.gated.fetch_add(1, Relaxed);
                recent = true;
                continue;
            }
            let job = Job { removable: old.is_old(folder), ..Job::plain(path) };
            scope.spawn(move |scope| self.visit(scope, job));
        }
        let program = has_program(whole, &files).then(|| job.folder.clone());
        let count = files.len();
        let files: Vec<FoundFile> = files
            .into_iter()
            .filter(|file| old.is_old(file))
            .filter(|file| {
                let protected = old.is_off_limits(&job.folder.join(&file.name));
                self.progress.gated.fetch_add(protected.into(), Relaxed);
                !protected
            })
            .map(|file| FoundFile { trifle: old.is_trifle(&file.name), ..file.into() })
            .collect();
        recent |= files.len() < count;
        let links = links.into_iter().map(|link| link.name).collect();
        let batch = Batch::empty(job.folder, Category::OldFiles);
        self.send(Batch { files, links, removable, program, recent, whole, ..batch });
    }

    /// Decides whether and how to walk a subfolder.
    fn enter(&self, parent: &Job, siblings: &[Entry], folder: &Entry) -> Option<Job> {
        let path = parent.folder.join(&folder.name);
        if is_off_limits(&path) {
            self.progress.gated.fetch_add(1, Relaxed);
            return None;
        }
        if let Some(zone) = parent.zone {
            let removable = self.rules.is_ripe(zone, folder);
            let is_program = parent.is_zone_root && zone.has_program_folders();
            let program = is_program.then(|| path.clone());
            let job =
                Job { folder: path, zone: Some(zone), removable, is_zone_root: false, program };
            return (!is_program || !self.is_left_alone(&job)).then_some(job);
        }
        let zone = match self.rules.folder(&path) {
            Folder::Skip => return None,
            Folder::Zone(category) => Some(category),
            Folder::Plain => self
                .rules
                .project_folder(&parent.folder, siblings, folder)
                .filter(|&category| self.is_idle(&parent.folder, category)),
        };
        let removable = zone.is_some_and(Category::removes_zone_folder);
        // A program closes most of `node_modules` once it has read it, but it works in the
        // project.
        let program = zone
            .filter(|zone| zone.is_of_one_program())
            .map(|zone| if zone.removes_zone_folder() { &parent.folder } else { &path }.clone());
        Some(Job { folder: path, zone, removable, is_zone_root: true, program })
    }

    /// Whether something in the folder of a program is too new, if that keeps all of it.
    fn is_left_alone(&self, job: &Job) -> bool {
        let (Some(zone), Some(program)) = (job.zone, &job.program) else { return false };
        if !zone.is_old_as_a_whole() {
            return false;
        }
        let mut pending = vec![program.clone()];
        while let Some(folder) = pending.pop() {
            let Ok(listing) = list(&folder) else { return true };
            if self.cancel.load(Relaxed)
                || listing.all().any(|item| !self.rules.is_ripe(zone, item))
            {
                return true;
            }
            pending.extend(listing.folders.iter().map(|item| folder.join(&item.name)));
        }
        false
    }

    /// Whether nothing in a project changed lately. Editing a file does not touch the
    /// folders above it, so this has to look at the files, stopping at the first hit.
    fn is_idle(&self, project: &Path, category: Category) -> bool {
        // Folders to list, each with how many levels below it to enter; `None` is all.
        let mut pending = vec![(project.to_owned(), None)];
        let mut checked = 0;
        while let Some((folder, levels)) = pending.pop() {
            let Ok(Listing { files, folders, .. }) = list(&folder) else { return false };
            checked += files.len() + folders.len();
            let active =
                files.iter().chain(&folders).any(|item| self.rules.is_project_activity(item));
            if active || checked > MAX_ACTIVITY_CHECKS || self.cancel.load(Relaxed) {
                return false;
            }
            for subfolder in folders {
                let levels = match (levels, subfolder.name.to_str()) {
                    (Some(0), _) => continue,
                    (Some(levels), _) => Some(levels - 1),
                    (None, Some("node_modules")) => continue,
                    // Commits and checkouts show directly in `.git`.
                    (None, Some(".git")) => Some(0),
                    // Builds show in `target\debug` and the like.
                    (None, Some("target")) if category == Category::RustTarget => Some(1),
                    (None, _) => None,
                };
                pending.push((folder.join(subfolder.name), levels));
            }
        }
        true
    }

    fn report_zone_folder(
        &self,
        job: Job,
        category: Category,
        files: Vec<Entry>,
        links: Vec<Entry>,
    ) {
        let files = files
            .into_iter()
            .filter(|file| self.rules.is_ripe(category, file) && self.passes_gate(&file.name))
            .map(FoundFile::from)
            .collect();
        let batch = Batch::empty(job.folder, category);
        self.send(Batch {
            files,
            // Where the folder stays, so do its links: someone may have set them up.
            links: if category.removes_zone_folder() {
                links.into_iter().map(|link| link.name).collect()
            } else {
                Vec::new()
            },
            removable: job.removable,
            program: job.program,
            ..batch
        });
    }

    fn report_loose_files(&self, folder: &Path, files: &[Entry]) {
        let in_downloads = self.rules.is_downloads(folder);
        for file in files {
            let Some(category) = self.rules.loose_file(folder, in_downloads, file) else {
                continue;
            };
            if gate::is_protected(&folder.join(&file.name)) {
                self.progress.gated.fetch_add(1, Relaxed);
                continue;
            }
            let files = vec![file.clone().into()];
            self.send(Batch { files, ..Batch::empty(folder.to_owned(), category) });
        }
    }

    fn passes_gate(&self, name: &OsString) -> bool {
        let passes = !is_protected_name(&name.to_string_lossy());
        if !passes {
            self.progress.gated.fetch_add(1, Relaxed);
        }
        passes
    }

    fn send(&self, batch: Batch) {
        // The receiver is gone when the scan was cancelled.
        if self.sender.send(batch).is_err() {
            self.cancel.store(true, Relaxed);
        }
    }
}

impl Batch {
    pub fn empty(folder: PathBuf, category: Category) -> Batch {
        Batch {
            folder,
            category,
            files: Vec::new(),
            links: Vec::new(),
            removable: false,
            program: None,
            recent: false,
            whole: false,
        }
    }
}

impl From<Entry> for FoundFile {
    fn from(entry: Entry) -> Self {
        let Entry { name, size, created, modified } = entry;
        FoundFile { name, trifle: false, stamp: Stamp { size, created, modified } }
    }
}

#[derive(Default)]
pub(crate) struct Listing {
    pub files: Vec<Entry>,
    pub folders: Vec<Entry>,
    /// Symlinks and the like, which lead elsewhere.
    pub links: Vec<Entry>,
    /// Whatever has no content on this disk, such as files that are only in the cloud.
    /// It is never entered or removed.
    pub online: Vec<Entry>,
}

impl Listing {
    pub fn all(&self) -> impl Iterator<Item = &Entry> {
        [&self.files, &self.folders, &self.links, &self.online].into_iter().flatten()
    }
}

/// Lists a folder.
pub(crate) use disk::list;

#[cfg(test)]
mod tests {
    use super::*;

    /// Real system paths. `walked` leads to garbage and `closed` does not.
    struct Paths {
        root: &'static str,
        walked: &'static str,
        closed: [&'static str; 2],
        protected_files: [(&'static str, &'static str); 2],
        other_disk: &'static str,
    }

    const PATHS: Paths = if cfg!(windows) {
        Paths {
            root: r"C:\",
            walked: "Windows",
            closed: ["Program Files", "Boot"],
            protected_files: [(r"C:\", "pagefile.sys"), (r"C:\Users\Dev", "NTUSER.DAT")],
            other_disk: r"D:\",
        }
    } else {
        Paths {
            root: "/",
            walked: "private",
            closed: ["System", "Applications"],
            protected_files: [("/private/var/vm", "sleepimage"), ("/Users/me", "a.keychain")],
            other_disk: "/Volumes/Disk",
        }
    };

    /// These tests only call what never touches the disk.
    fn walker() -> (Walker, Receiver<Batch>) {
        let (sender, batches) = sync_channel(10);
        let rules = RuleSet::new("?:", 1000 * crate::rules::DAY, None);
        let walker = Walker { rules, progress: Arc::default(), cancel: Arc::default(), sender };
        (walker, batches)
    }

    fn entry(name: &str) -> Entry {
        Entry { name: name.into(), size: 2 << 30, created: 0, modified: 0 }
    }

    #[test]
    fn protected_folders_are_not_entered() {
        let (walker, _batches) = walker();
        let root = Job::plain(PATHS.root.into());
        let enters = |name: &str| walker.enter(&root, &[], &entry(name)).is_some();
        assert!(enters(PATHS.walked));
        assert_eq!(PATHS.closed.map(enters), [false; 2]);
        assert_eq!(walker.progress.gated.load(Relaxed), 2);
    }

    #[test]
    fn protected_loose_files_are_not_reported() {
        let (walker, batches) = walker();
        for (folder, name) in PATHS.protected_files {
            walker.report_loose_files(Path::new(folder), &[entry(name)]);
        }
        assert_eq!(walker.progress.gated.load(Relaxed), 2);
        walker.report_loose_files(Path::new(PATHS.other_disk), &[entry("video.mkv")]);
        assert_eq!(batches.recv().unwrap().category, Category::LargeFiles);
        assert!(batches.try_recv().is_err());
    }
}
