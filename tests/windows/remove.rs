//! Removing entries. Everything happens in a private registry, except for one test that
//! imports a backup into a key of its own.

use std::{fs, process::Command};

use crate::common::{key, Fixture};
use grf::delete::Mode;
use grf::windows::{
    records::{Contents, Place, Record, Registry, Root, Section, Tool},
    registry::{Access, Key, Value},
    remove::{self, Outcome, NO_PERMISSION},
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";

/// A registry with two apps that are gone, one of them with keys below.
fn two_apps(fixture: &Fixture) -> Registry {
    let registry = fixture.registry();
    for name in ["one", "two"] {
        let values = [("DisplayName", name), ("InstallLocation", &fixture.text(name))];
        key(&registry.machine, &format!(r"{UNINSTALL}\{name}"), &values);
    }
    key(&registry.machine, &format!(r"{UNINSTALL}\one\deep\deeper"), &[("a", "b")]);
    registry
}

fn exists(registry: &Registry, app: &str) -> bool {
    registry.machine.open(&format!(r"{UNINSTALL}\{app}")).is_ok()
}

fn run(fixture: &Fixture, registry: &Registry, records: Vec<Record>, mode: Mode) -> Outcome {
    remove::run(registry, Tool::Apps, records, mode, &fixture.root.join("logs")).unwrap()
}

fn text_of(backup: &[u8]) -> String {
    let units = backup.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair));
    String::from_utf16(&units.collect::<Vec<_>>()).unwrap()
}

#[test]
fn only_selected_apps_go_and_the_backup_has_them() {
    let fixture = Fixture::new();
    let registry = two_apps(&fixture);
    let mut apps = Tool::Apps.find(&registry).unwrap();
    assert_eq!(apps.len(), 2);
    apps.truncate(1);
    let outcome = run(&fixture, &registry, apps, Mode::Delete);
    assert_eq!((outcome.removed, outcome.kept.len()), (1, 0));
    assert!(!exists(&registry, "one") && exists(&registry, "two"));
    let backup = text_of(&fs::read(outcome.backup.unwrap()).unwrap());
    assert!(backup.contains(&format!(r"[HKEY_LOCAL_MACHINE\{UNINSTALL}\one\deep\deeper]")));
    assert!(backup.contains("\"DisplayName\"=\"one\"") && !backup.contains("two"));
    let log = fs::read_to_string(outcome.log).unwrap();
    assert!(log.contains(r"removed  HKEY_LOCAL_MACHINE\") && log.contains("Backup: "), "{log}");
}

#[test]
fn single_values_go_without_their_neighbours() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    let gone = fixture.text("gone.exe");
    let run = key(&registry.user, RUN, &[("dead", &gone), ("alive", "rundll32 x")]);
    let found = Tool::Registry.find(&registry).unwrap();
    let logs = fixture.root.join("logs");
    let outcome = remove::run(&registry, Tool::Registry, found, Mode::Delete, &logs).unwrap();
    assert_eq!(outcome.removed, 1);
    let names: Vec<_> = run.values().unwrap().into_iter().map(|value| value.name).collect();
    assert_eq!(names, ["alive"]);
}

#[test]
fn a_dry_run_changes_nothing() {
    let fixture = Fixture::new();
    let registry = two_apps(&fixture);
    let apps = Tool::Apps.find(&registry).unwrap();
    let outcome = run(&fixture, &registry, apps, Mode::DryRun);
    assert_eq!((outcome.removed, outcome.backup), (2, None));
    assert!(exists(&registry, "one") && exists(&registry, "two"));
    assert!(!fixture.root.join("backups").exists());
}

#[test]
fn what_changed_since_the_search_stays() {
    let fixture = Fixture::new();
    let registry = two_apps(&fixture);
    let apps = Tool::Apps.find(&registry).unwrap();
    fixture.file(r"one\app.exe", 1, 0); // installed again
    key(&registry.machine, &format!(r"{UNINSTALL}\two\new"), &[]);
    let outcome = run(&fixture, &registry, apps, Mode::Delete);
    assert_eq!((outcome.removed, outcome.backup), (0, None));
    assert_eq!(outcome.kept.values().sum::<usize>(), 2);
    assert!(exists(&registry, "one") && exists(&registry, "two"));

    // Working apps are never removed, even if asked to.
    let working = Tool::Apps.find(&registry).unwrap();
    let working: Vec<_> = working.into_iter().filter(|app| app.name == "one").collect();
    assert_eq!(working[0].section, Section::AppWorks);
    assert_eq!(run(&fixture, &registry, working, Mode::Delete).removed, 0);
}

#[test]
fn nothing_goes_without_a_backup_or_log() {
    let fixture = Fixture::new();
    let registry = two_apps(&fixture);
    let find = || Tool::Apps.find(&registry).unwrap();
    let file = fixture.file("file", 1, 0);
    assert!(remove::run(&registry, Tool::Apps, find(), Mode::Delete, &file).is_err());
    fixture.file("backups", 1, 0);
    let error =
        remove::run(&registry, Tool::Apps, find(), Mode::Delete, &fixture.root.join("logs"));
    assert!(format!("{:#}", error.unwrap_err()).contains("nothing was removed"));
    assert!(exists(&registry, "one") && exists(&registry, "two"));
}

#[test]
fn names_that_a_backup_cannot_hold_stay() {
    let fixture = Fixture::new();
    let registry = two_apps(&fixture);
    key(&registry.machine, &format!(r"{UNINSTALL}\one"), &[("line\r\nbreak", "x")]);
    let apps = Tool::Apps.find(&registry).unwrap();
    let outcome = run(&fixture, &registry, apps, Mode::Delete);
    assert_eq!(outcome.removed, 1);
    assert!(exists(&registry, "one") && !exists(&registry, "two"));
}

#[test]
fn missing_rights_leave_a_key_whole() {
    // Everybody may read this one and only administrators may change it. The tests do
    // not run as such, and a dry run would not change it either.
    if grf::windows::api::is_elevated() {
        return;
    }
    let real = Registry::of_this_pc();
    let error = real.machine.open_itself(UNINSTALL, Access::Delete).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{NO_PERMISSION}");
}

/// Removes the key of the import test, whatever happens.
struct Cleanup(String);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = Command::new("reg").args(["delete", &format!(r"HKCU\{}", self.0), "/f"]).output();
    }
}

#[test]
fn importing_a_backup_restores_everything() {
    let fixture = Fixture::new();
    let user = Key::current_user();
    let path = format!(r"Software\grf-test-{}", std::process::id());
    let cleanup = Cleanup(path.clone());
    let odd = "quote \" slash \\ bracket ] equals = ünï™";
    let top = key(&user, &path, &[("", "default"), (odd, odd), ("lines", "a\r\nb"), ("empty", "")]);
    let value = |name: &str, kind, data: Vec<u8>| Value { name: name.into(), kind, data };
    for value in [
        value("number", 4, vec![1, 2, 3, 0xff]),
        value("short number", 4, vec![1]),
        value("large", 11, vec![9; 8]),
        value("binary", 3, (0..5000).map(|byte| byte as u8).collect()),
        value("no data", 3, vec![]),
        value("list", 7, "a\0b\0\0".encode_utf16().flat_map(u16::to_le_bytes).collect()),
        value("expand", 2, "%TEMP%\0".encode_utf16().flat_map(u16::to_le_bytes).collect()),
        value("no end", 1, vec![b'a', 0]),
        value("odd length", 1, vec![b'a', 0, 7]),
    ] {
        top.set(&value).unwrap();
    }
    key(&user, &format!(r"{path}\in]ner [x]\empty"), &[]);
    let contents = Contents::read(&user, &path).unwrap();
    let record = Record {
        section: Section::Startup,
        name: String::new(),
        reason: String::new(),
        place: Place { root: Root::User, key: path.clone(), value: None },
        contents,
    };
    let file = fixture.root.join("backup.reg");
    fs::write(&file, remove::backup([&record].into_iter())).unwrap();
    drop(cleanup);
    assert!(user.open(&path).is_err());

    let _cleanup = Cleanup(path.clone());
    let output = Command::new("reg").args(["import", &fixture.text("backup.reg")]).output();
    assert!(output.unwrap().status.success());
    let mut restored = Contents::read(&user, &path).unwrap();
    let mut before = record.contents;
    for contents in [&mut restored, &mut before] {
        contents.values.sort_by(|a, b| a.name.cmp(&b.name));
        // Windows adds the end that these lack, so only their text is the same.
        for value in &mut contents.values {
            if ["no end", "odd length"].contains(&value.name.as_str()) {
                assert_eq!(value.as_text().as_deref(), Some("a"));
                value.data.clear();
            }
        }
    }
    for (restored, before) in restored.values.iter().zip(&before.values) {
        assert!(restored == before, "{} is not the same", before.name);
    }
    assert!(restored == before, "keys differ");
}
