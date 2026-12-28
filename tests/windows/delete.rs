use std::{
    fs::{self, File},
    path::Path,
};

use crate::common::{junction, Fixture, Running};
use grf::{
    delete::{self, Mode, Refusal},
    scan::Stamp,
};

fn stamp(path: &Path) -> Stamp {
    Stamp::of(&fs::metadata(path).unwrap())
}

/// Deletes `path` as it is right now. Returns how many links it had.
fn delete_as_is(path: &Path, mode: Mode) -> Result<u32, Refusal> {
    delete::file(path, stamp(path), mode).map(|links| links.count)
}

#[test]
fn deletes_an_unchanged_file() {
    let fixture = Fixture::new();
    let path = fixture.file("a.tmp", 100, 5);
    assert_eq!(delete_as_is(&path, Mode::Delete).unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn dry_run_keeps_the_file() {
    let fixture = Fixture::new();
    let path = fixture.file("a.tmp", 100, 5);
    assert_eq!(delete_as_is(&path, Mode::DryRun).unwrap(), 1);
    assert!(path.exists());
}

#[test]
fn keeps_a_file_that_changed_since_the_scan() {
    let fixture = Fixture::new();
    let path = fixture.file("a.tmp", 100, 5);
    let scanned = stamp(&path);
    for changed in [
        Stamp { size: 99, ..scanned },
        Stamp { created: scanned.created + 1, ..scanned },
        Stamp { modified: scanned.modified + 1, ..scanned },
    ] {
        let result = delete::file(&path, changed, Mode::Delete);
        assert!(matches!(result, Err(Refusal::Changed)), "{changed:?}");
    }
    assert!(path.exists());
}

#[test]
fn does_not_follow_a_folder_swapped_for_a_junction() {
    let (fixture, outside) = (Fixture::new(), Fixture::new());
    let scanned = fixture.file(r"cache\a.tmp", 100, 5);
    let precious = outside.file("a.tmp", 100, 5);
    let stamp = stamp(&precious);
    fs::remove_dir_all(scanned.parent().unwrap()).unwrap();
    junction(scanned.parent().unwrap(), &outside.root);

    let result = delete::file(&scanned, stamp, Mode::Delete);
    assert!(matches!(result, Err(Refusal::Redirected)), "{result:?}");
    assert!(precious.exists());

    // Neither is the link itself mistaken for a folder.
    let result = delete::empty_folder(scanned.parent().unwrap());
    assert!(matches!(result, Err(Refusal::Redirected)), "{result:?}");
}

#[test]
fn reports_why_a_file_was_kept() {
    let fixture = Fixture::new();
    let path = fixture.file("a.tmp", 100, 5);

    // `File::open` shares everything, so a plain delete would have succeeded.
    let open = File::open(&path).unwrap();
    assert!(matches!(delete_as_is(&path, Mode::Delete), Err(Refusal::InUse)));
    drop(open);

    let missing = fixture.root.join("missing");
    assert!(matches!(delete::file(&missing, stamp(&path), Mode::Delete), Err(Refusal::Missing)));

    let system = Path::new(r"\\?\C:\Windows\explorer.exe");
    assert!(matches!(delete_as_is(system, Mode::DryRun), Err(Refusal::Protected)));
    assert!(path.exists());
}

#[test]
fn deletes_read_only_and_very_long_paths() {
    let fixture = Fixture::new();
    let folder = vec!["long".repeat(20); 5].join("\\");
    let path = fixture.file(&format!(r"{folder}\a.tmp"), 100, 5);
    assert!(path.as_os_str().len() > 400);
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();

    assert_eq!(delete_as_is(&path, Mode::Delete).unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn reports_how_many_links_a_file_had() {
    let fixture = Fixture::new();
    let path = fixture.file("a.tmp", 100, 5);
    let other = fixture.root.join("b.tmp");
    fs::hard_link(&path, &other).unwrap();
    assert_eq!(delete_as_is(&path, Mode::Delete).unwrap(), 2);
    assert_eq!(delete_as_is(&other, Mode::Delete).unwrap(), 1);
}

#[test]
fn removes_only_empty_folders() {
    let fixture = Fixture::new();
    let path = fixture.file(r"folder\a.tmp", 100, 5);
    let folder = path.parent().unwrap();
    assert!(matches!(delete::empty_folder(folder), Err(Refusal::NotEmpty)));
    delete_as_is(&path, Mode::Delete).unwrap();
    delete::empty_folder(folder).unwrap();
    assert!(!folder.exists());
}

#[test]
fn each_kind_of_item_is_only_deleted_as_such() {
    let fixture = Fixture::new();
    let file = fixture.file("file", 0, 5);
    let folder = fixture.root.join("folder");
    fs::create_dir(&folder).unwrap();
    assert!(matches!(delete::link(&file), Err(Refusal::Changed)));
    assert!(matches!(delete::link(&folder), Err(Refusal::Changed)));
    assert!(matches!(delete::empty_folder(&file), Err(Refusal::Changed)));
    assert!(matches!(delete_as_is(&folder, Mode::Delete), Err(Refusal::Changed)));
    assert!(file.exists() && folder.exists());
}

#[test]
fn a_running_program_is_in_use() {
    let fixture = Fixture::new();
    let program = fixture.program("app.exe");
    assert_eq!(grf::windows::delete::is_in_use(&program), Some(false));
    let running = Running::start(&program);
    assert_eq!(grf::windows::delete::is_in_use(&program), Some(true));
    assert!(matches!(delete_as_is(&program, Mode::Delete), Err(Refusal::InUse)));
    drop(running);
    assert!(program.exists());
}
