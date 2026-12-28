use std::{
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
    sync::atomic::Ordering::Relaxed,
};

use crate::common::{age, junction, Fixture, Running};
use grf::{
    clean::{run, run_with, Log, Progress, Summary},
    delete::{Mode, Refusal},
    headless,
    rules::Category,
    tree::{Tally, Tree},
};

const TEMP: &str = r"Users\Dev\AppData\Local\Temp";

struct Setup {
    disk: Fixture,
    logs: Fixture,
    kept: PathBuf,
    tree: Tree,
}

/// Two old files in `Temp\old`, one of which can be locked, and one fresh file.
fn setup() -> Setup {
    let disk = Fixture::new();
    disk.file(&format!(r"{TEMP}\old\deep\a.tmp"), 100, 5);
    let kept = disk.file(&format!(r"{TEMP}\old\b.tmp"), 50, 5);
    disk.file(&format!(r"{TEMP}\fresh.tmp"), 10, 0);
    Setup::all_of(disk, kept)
}

impl Setup {
    /// Scans `disk` and selects everything found.
    fn all_of(disk: Fixture, kept: PathBuf) -> Setup {
        let mut tree = headless::scan(disk.root.clone(), disk.rules()).unwrap().tree;
        tree.select_categories(|_| true);
        Setup { disk, logs: Fixture::new(), kept, tree }
    }

    fn run(&mut self, mode: Mode) -> Summary {
        self.run_with(mode, &Progress::default())
    }

    /// Runs and checks before the fixture is gone.
    fn run_and(mut self, check: impl FnOnce()) {
        self.run(Mode::Delete);
        check();
    }

    fn run_with(&mut self, mode: Mode, progress: &Progress) -> Summary {
        let log = Log::create_in(&self.logs.root, &self.disk.root, mode).unwrap();
        let tree = std::mem::replace(&mut self.tree, Tree::new(PathBuf::new()));
        run(tree, mode, log, progress)
    }
}

#[test]
fn removes_selection_and_emptied_folders() {
    let mut setup = setup();
    let summary = setup.run(Mode::Delete);
    assert_eq!(summary.removed, Tally { files: 2, bytes: 150 });
    assert!(summary.kept.is_empty() && summary.stopped.is_none());
    let temp = setup.disk.root.join(TEMP);
    assert!(!temp.join("old").exists());
    assert!(temp.join("fresh.tmp").exists());

    let log = fs::read_to_string(summary.log).unwrap();
    for part in ["a.tmp", "b.tmp", "(deleted folder)", "Total: 2 files, 150 bytes freed"] {
        assert!(log.contains(part), "{part} missing in {log}");
    }
}

#[test]
fn dry_run_changes_nothing_and_reports_the_same() {
    let mut setup = setup();
    let summary = setup.run(Mode::DryRun);
    assert_eq!(summary.removed, Tally { files: 2, bytes: 150 });
    assert!(setup.kept.exists());
    let log = fs::read_to_string(summary.log).unwrap();
    assert!(log.contains("dry run") && log.contains("would delete"));
    assert!(!log.contains("  deleted"));
}

#[test]
fn a_locked_file_is_kept_and_the_rest_continues() {
    let disk = Fixture::new();
    disk.file(r"app\package-lock.json", 1, 90);
    let locked = disk.file(r"app\node_modules\a\1.js", 50, 90);
    let other = disk.file(r"app\node_modules\b\2.js", 100, 90);
    let mut setup = Setup::all_of(disk, locked);

    let lock = File::open(&setup.kept).unwrap();
    let summary = setup.run(Mode::Delete);
    drop(lock);
    assert_eq!(summary.removed, Tally { files: 1, bytes: 100 });
    assert_eq!(summary.kept["in use"], 1);
    assert!(setup.kept.exists() && !other.parent().unwrap().exists());
    assert!(fs::read_to_string(summary.log).unwrap().contains("KEPT  1.js: in use"));
}

#[test]
fn a_program_running_from_temp_is_left_whole() {
    for temp in [TEMP, r"Windows\Temp"] {
        let disk = Fixture::new();
        let program = disk.program(&format!(r"{temp}\app\bin\app.exe"));
        let data = disk.file(&format!(r"{temp}\app\data\b.txt"), 50, 5);
        let other = disk.file(&format!(r"{temp}\other\c.tmp"), 7, 5);
        let mut setup = Setup::all_of(disk, program);

        let running = Running::start(&setup.kept);
        let summary = setup.run(Mode::Delete);
        drop(running);
        assert_eq!(summary.kept["used by a running program"], 2);
        assert_eq!(summary.removed, Tally { files: 1, bytes: 7 });
        assert!(data.exists() && !other.exists());
    }
}

#[test]
fn a_running_read_only_program_is_left_whole() {
    let disk = Fixture::new();
    let program = disk.program(&format!(r"{TEMP}\app\app.exe"));
    let data = disk.file(&format!(r"{TEMP}\app\data\b.txt"), 50, 5);
    let idle = disk.file(&format!(r"{TEMP}\idle\c.txt"), 7, 5);
    for file in [&program, &idle] {
        let mut permissions = fs::metadata(file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(file, permissions).unwrap();
    }
    let mut setup = Setup::all_of(disk, program);
    let running = Running::start(&setup.kept);
    let summary = setup.run(Mode::Delete);
    drop(running);
    assert_eq!(summary.kept["used by a running program"], 2);
    assert!(data.exists() && !idle.exists());
}

#[test]
fn empty_folders_of_a_running_program_stay() {
    let disk = Fixture::new();
    let log = disk.file(&format!(r"{TEMP}\app\logs\today.log"), 1, 0);
    let other = disk.file(&format!(r"{TEMP}\other\c.tmp"), 7, 5);
    let work = disk.root.join(TEMP).join(r"app\work");
    fs::create_dir(&work).unwrap();
    age(&work, 5);
    let mut setup = Setup::all_of(disk, other.clone());
    let _open = File::open(log).unwrap();
    let summary = setup.run(Mode::Delete);
    assert!(work.exists() && !other.exists());
    assert!(summary.kept.is_empty(), "no file was held back");
}

#[test]
fn an_open_file_that_was_not_offered_also_protects_its_program() {
    let disk = Fixture::new();
    let log = disk.file(&format!(r"{TEMP}\app\logs\today.log"), 1, 0);
    let data = disk.file(&format!(r"{TEMP}\app\data\b.txt"), 50, 5);
    let _open = File::open(log).unwrap();

    // Also when only a part of the program's folder was scanned.
    for target in ["", r"\app", r"\app\data"] {
        let root = disk.root.join(format!("{TEMP}{target}"));
        let mut tree = headless::scan(root.clone(), disk.rules()).unwrap().tree;
        tree.select_categories(|_| true);
        let logs = Fixture::new();
        let log = Log::create_in(&logs.root, &root, Mode::Delete).unwrap();
        let summary = run(tree, Mode::Delete, log, &Progress::default());
        assert_eq!(summary.kept["used by a running program"], 1, "{target}");
        assert!(data.exists());
    }
}

#[test]
fn update_downloads_stay_when_the_service_started() {
    for (running, expected) in [(true, 0), (false, 1)] {
        let disk = Fixture::new();
        disk.file(r"Windows\SoftwareDistribution\Download\a.cab", 10, 5);
        let setup = Setup::all_of(disk, PathBuf::new());
        let log = Log::create_in(&setup.logs.root, &setup.disk.root, Mode::Delete).unwrap();
        let check: fn(Category) -> Option<Refusal> = if running {
            |category| (category == Category::UpdateDownloads).then_some(Refusal::Busy("updating"))
        } else {
            |_| None
        };
        let summary = run_with(setup.tree, Mode::Delete, log, &Progress::default(), check);
        assert_eq!(summary.removed.files, expected);
    }
}

#[test]
fn hard_links_count_once_in_real_and_dry_runs() {
    for mode in [Mode::DryRun, Mode::Delete] {
        let disk = Fixture::new();
        disk.file(r"app\Cargo.lock", 1, 90);
        let first = disk.file(r"app\target\debug\deps\a.exe", 500, 90);
        fs::hard_link(&first, disk.root.join(r"app\target\debug\a.exe")).unwrap();
        for folder in [r"app\target\debug", r"app\target"] {
            age(&disk.root.join(folder), 90);
        }
        let summary = Setup::all_of(disk, first).run(mode);
        assert_eq!(summary.removed, Tally { files: 2, bytes: 500 }, "{mode:?}");
    }
}

/// Accepts a limited number of lines, like a disk that fills up.
struct FullDisk(usize);

impl Write for FullDisk {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_sub(1).ok_or(io::ErrorKind::StorageFull)?;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_full_log_disk_stops_the_run() {
    let mut setup = setup();
    let tree = std::mem::replace(&mut setup.tree, Tree::new(PathBuf::new()));
    // Room for the title, one folder name and one file.
    let log = Log::start(Box::new(FullDisk(3)), PathBuf::new(), Mode::Delete, "title").unwrap();
    let summary = run(tree, Mode::Delete, log, &Progress::default());
    assert!(summary.stopped.unwrap().contains("the log cannot be written"));
    assert!(summary.removed.files < 3 && summary.removed.files > 0);
    let left = fs::read_dir(setup.disk.root.join(TEMP).join("old")).unwrap().count();
    assert!(left > 0, "at least one item was not reached");
}

#[test]
fn a_linked_log_folder_is_refused() {
    let (fixture, elsewhere) = (Fixture::new(), Fixture::new());
    let logs = fixture.root.join("logs");
    junction(&logs, &elsewhere.root);
    assert!(Log::create_in(&logs, &fixture.root, Mode::Delete).is_err());
    assert_eq!(fs::read_dir(&elsewhere.root).unwrap().count(), 0);
}

#[test]
fn links_go_with_their_folder_but_targets_stay() {
    let (disk, outside) = (Fixture::new(), Fixture::new());
    let precious = outside.file("precious.js", 1, 90);
    disk.file(r"app\pnpm-lock.yaml", 1, 90);
    disk.file(r"app\node_modules\.pnpm\a.js", 10, 90);
    let modules = disk.root.join(r"app\node_modules");
    junction(&modules.join("dep"), &outside.root);
    fs::create_dir(modules.join("empty")).unwrap();
    age(&modules, 90);
    let mut setup = Setup::all_of(disk, precious.clone());
    setup.run(Mode::DryRun);
    assert!(modules.join("dep").exists() && modules.join("empty").exists());

    setup.tree = headless::scan(setup.disk.root.clone(), setup.disk.rules()).unwrap().tree;
    setup.tree.select_categories(|_| true);
    let summary = setup.run(Mode::Delete);
    assert_eq!(summary.removed.files, 1);
    assert!(!modules.exists());
    assert!(precious.exists());
}

#[test]
fn files_created_after_the_scan_survive() {
    let mut setup = setup();
    let new = setup.kept.with_file_name("new.txt");
    fs::write(&new, "important").unwrap();
    let summary = setup.run(Mode::Delete);
    assert_eq!(summary.removed.files, 2);
    assert!(new.exists());
}

#[test]
fn cancelling_stops_before_the_next_file() {
    let mut setup = setup();
    let progress = Progress::default();
    progress.cancel.store(true, Relaxed);
    let summary = setup.run_with(Mode::Delete, &progress);
    assert_eq!(summary.removed.files, 0);
    assert!(summary.stopped.is_some() && setup.kept.exists());
}

#[test]
fn every_run_gets_its_own_log() {
    let mut setup = setup();
    assert_ne!(setup.run(Mode::DryRun).log, setup.run(Mode::DryRun).log);
    let blocked = setup.logs.file("not-a-folder", 1, 0);
    assert!(Log::create_in(&blocked, &setup.disk.root, Mode::Delete).is_err());
}

#[test]
fn links_in_temp_stay() {
    let (disk, outside) = (Fixture::new(), Fixture::new());
    let file = disk.file(&format!(r"{TEMP}\old\a.tmp"), 10, 5);
    let link = file.with_file_name("link");
    junction(&link, &outside.root);
    Setup::all_of(disk, file.clone()).run_and(|| assert!(link.exists() && !file.exists()));
}
