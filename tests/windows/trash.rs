//! Moving files of apps away. The Recycle Bin is a stand-in.

use std::{fs, io, path::Path};

use crate::common::{fake_recycle, junction, key, Fixture, Running};
use grf::delete::Mode;
use grf::windows::{
    apps,
    files::{find, Group, Item, Places, Subject},
    records::Registry,
    trash::{move_away, run, Outcome, Selection},
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

struct Case {
    fixture: Fixture,
    registry: Registry,
    places: Places,
    subject: Subject,
}

impl Case {
    /// A broken app with two folders.
    fn new() -> Case {
        let fixture = Fixture::new();
        fixture.file(r"me\Roaming\Ghost\a", 5, 0);
        fixture.file(r"me\Local\Ghost\b", 7, 0);
        let registry = fixture.registry();
        let values = [("DisplayName", "Ghost"), ("InstallLocation", &fixture.text("gone"))];
        key(&registry.user, &format!(r"{UNINSTALL}\Ghost"), &values);
        let subject = Subject::Apps(apps::find(&registry).unwrap());
        Case { places: fixture.places(), fixture, registry, subject }
    }

    fn find(&self) -> Group {
        find(&self.registry, &self.places, &self.subject).unwrap().remove(0)
    }

    /// Selects everything.
    fn select(&self) -> Selection {
        let group = self.find();
        Selection { items: group.items, records: group.record.into_iter().collect() }
    }

    fn run(&self, selection: Selection, mode: Mode) -> Outcome {
        let logs = self.fixture.root.join("logs");
        let Case { registry, places, subject, .. } = self;
        run(registry, places, subject, selection, mode, &logs, fake_recycle).unwrap()
    }

    fn exists(&self, path: &str) -> bool {
        self.fixture.root.join(path).symlink_metadata().is_ok()
    }
}

#[test]
fn files_and_record_go_together() {
    let case = Case::new();
    let outcome = case.run(case.select(), Mode::DryRun);
    assert_eq!((outcome.moved, outcome.bytes), (2, 12));
    assert_eq!(outcome.records.unwrap().removed, 1);
    assert_eq!(case.find().items.len(), 2, "a dry run changes nothing");
    assert!(case.find().record.is_some());

    let outcome = case.run(case.select(), Mode::Delete);
    assert_eq!((outcome.moved, outcome.bytes, outcome.kept.len()), (2, 12, 0));
    assert_eq!(outcome.records.unwrap().removed, 1);
    assert!(!case.exists(r"me\Roaming\Ghost") && !case.exists(r"me\Local\Ghost"));
    assert!(case.exists(r"me\Roaming"));
    assert!(case.find().record.is_none());
    let log = fs::read_to_string(outcome.log).unwrap();
    assert_eq!(log.matches("moved to the Recycle Bin").count(), 2, "{log}");
}

#[test]
fn what_changed_since_the_search_stays() {
    let case = Case::new();
    let selection = case.select();
    let folder = case.fixture.root.join(r"me\Roaming\Ghost");
    fs::rename(&folder, case.fixture.root.join("before")).unwrap();
    fs::rename(case.fixture.root.join(r"me\Local\Ghost"), case.fixture.root.join("b")).unwrap();
    let new = case.fixture.file(r"me\Roaming\Ghost\new", 1, 3);
    junction(&case.fixture.root.join(r"me\Local\Ghost"), &case.fixture.root.join("b"));
    let outcome = case.run(selection, Mode::Delete);
    assert_eq!(outcome.moved, 0);
    assert_eq!(outcome.kept["changed since the search"], 2);
    assert!(new.exists() && case.exists(r"b\b"));
}

#[test]
fn an_app_that_was_installed_again_stays() {
    let case = Case::new();
    let selection = case.select();
    case.fixture.file(r"Programs\Ghost\ghost.exe", 1, 0);
    let values = [("InstallLocation", &*case.fixture.text(r"Programs\Ghost"))];
    key(&case.registry.user, &format!(r"{UNINSTALL}\Ghost"), &values);
    let outcome = case.run(selection, Mode::Delete);
    assert_eq!((outcome.moved, outcome.records.unwrap().removed), (0, 0));
    assert!(case.exists(r"me\Roaming\Ghost\a"));
}

#[test]
fn running_programs_stay_as_a_whole() {
    let case = Case::new();
    let program = case.fixture.program(r"me\Local\Ghost\deep\ghost.exe");
    let selection = case.select();
    let running = Running::start(&program);
    let outcome = case.run(selection, Mode::Delete);
    drop(running);
    assert_eq!(outcome.kept["used by a running program"], 1);
    assert_eq!(outcome.moved, 1);
    assert!(program.exists() && case.exists(r"me\Local\Ghost\b"));
}

#[test]
fn parent_folders_cannot_be_swapped_while_moving() {
    let case = Case::new();
    fn try_to_swap(path: &Path) -> io::Result<()> {
        let parent = path.parent().unwrap();
        let swapped = fs::rename(parent, parent.with_file_name("swapped"));
        assert!(swapped.is_err(), "the parent is held open");
        Err(io::Error::other("tried"))
    }
    let logs = case.fixture.root.join("logs");
    let mut selection = case.select();
    selection.records.clear();
    let Case { registry, places, subject, .. } = &case;
    let outcome =
        run(registry, places, subject, selection, Mode::Delete, &logs, try_to_swap).unwrap();
    assert_eq!(outcome.kept["error, see the log"], 2);
    assert!(fs::read_to_string(outcome.log).unwrap().contains("KEPT"));
}

/// These checks are the last ones, for what happens after the search was repeated.
#[test]
fn the_last_checks_work_on_their_own() {
    let case = Case::new();
    let refused = |item: &Item| {
        move_away(item, Mode::Delete, |path| panic!("{path:?} would go")).unwrap_err().reason
    };
    let item = case.find().items.remove(0);
    let other_time = Item { created: item.created + 1, ..item.clone() };
    assert_eq!(refused(&other_time), "changed since the search");
    let protected = Item { path: std::env::var("SystemRoot").unwrap().into(), ..item.clone() };
    assert_eq!(refused(&protected), "protected");

    let root = &case.fixture.root;
    let text = |path: &str| case.fixture.text(path).into();
    fs::create_dir_all(root.join(r"real\Ghost")).unwrap();
    junction(&root.join("link"), &root.join("real"));
    assert_eq!(refused(&Item { path: text("link"), ..item.clone() }), "behind a link");
    assert_eq!(refused(&Item { path: text(r"link\Ghost"), ..item.clone() }), "behind a link");
    move_away(&item, Mode::Delete, fake_recycle).unwrap();
    assert!(!item.path.exists() && root.join(r"real\Ghost").exists());
}

#[test]
fn the_record_stays_with_an_app_folder_that_cannot_go() {
    let mut case = Case::new();
    let program = case.fixture.program(r"Programs\Ghost\ghost.exe");
    let (folder, gone) = (case.fixture.text(r"Programs\Ghost"), case.fixture.text(r"gone\un.exe"));
    let values = [("InstallLocation", &*folder), ("UninstallString", &*gone)];
    key(&case.registry.user, &format!(r"{UNINSTALL}\Ghost"), &values);
    case.subject = Subject::Apps(apps::find(&case.registry).unwrap());
    let selection = case.select();
    assert_eq!(selection.items.len(), 3);
    let running = Running::start(&program);
    let outcome = case.run(selection, Mode::Delete);
    drop(running);
    assert_eq!((outcome.moved, outcome.records_kept), (2, 1));
    assert!(outcome.records.is_none());
    assert!(case.find().record.is_some() && program.exists());

    let outcome = case.run(case.select(), Mode::Delete);
    assert_eq!((outcome.moved, outcome.records.unwrap().removed), (1, 1));
}

#[test]
fn a_move_that_fails_late_is_reported_with_the_way_back() {
    let mut case = Case::new();
    case.fixture.file(r"Programs\Ghost\readme", 1, 0);
    let (folder, gone) = (case.fixture.text(r"Programs\Ghost"), case.fixture.text(r"gone\un.exe"));
    let values = [("InstallLocation", &*folder), ("UninstallString", &*gone)];
    key(&case.registry.user, &format!(r"{UNINSTALL}\Ghost"), &values);
    case.subject = Subject::Apps(apps::find(&case.registry).unwrap());
    let (selection, logs) = (case.select(), case.fixture.root.join("logs"));
    let Case { registry, places, subject, .. } = &case;
    let declined = |_: &Path| Err(io::Error::other("declined"));
    let outcome = run(registry, places, subject, selection, Mode::Delete, &logs, declined).unwrap();
    assert_eq!((outcome.moved, outcome.without_record), (0, 1));
    let text = grf::windows::report::trash_lines(&outcome, false).join("\n");
    assert!(text.contains("brings the entry back") && text.contains(".reg"), "{text}");
}
