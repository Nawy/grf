//! Deletes real files, one at a time.
use std::{fs, os::unix::net::UnixListener, path::Path};

use grf::{
    delete::{self, Mode, Refusal},
    scan::Stamp,
};

use crate::common::{link, Fixture};

fn stamp(path: &Path) -> Stamp {
    Stamp::of(&fs::symlink_metadata(path).unwrap())
}

#[test]
fn a_file_goes_only_if_it_is_the_one_from_the_scan() {
    let fixture = Fixture::new();
    let file = fixture.file("a.txt", 10, 5);
    let old = stamp(&file);
    assert_eq!(delete::file(&file, old, Mode::DryRun).unwrap().count, 1);
    assert!(file.exists());

    fs::write(&file, "new").unwrap();
    assert!(matches!(delete::file(&file, old, Mode::Delete), Err(Refusal::Changed)));
    assert!(file.exists());
    delete::file(&file, stamp(&file), Mode::Delete).unwrap();
    assert!(!file.exists());
    assert!(matches!(delete::file(&file, old, Mode::Delete), Err(Refusal::Missing)));
}

#[test]
fn a_folder_swapped_for_a_link_does_not_redirect() {
    let fixture = Fixture::new();
    let victim = fixture.file("precious/a.txt", 10, 5);
    let file = fixture.file("cache/deep/a.txt", 10, 5);
    let scanned = stamp(&file);
    fs::remove_dir_all(fixture.root.join("cache/deep")).unwrap();
    link(&fixture.root.join("cache/deep"), &fixture.root.join("precious"));

    for stamp in [scanned, stamp(&victim)] {
        assert!(matches!(delete::file(&file, stamp, Mode::Delete), Err(Refusal::Redirected)));
    }
    assert!(matches!(delete::empty_folder(&file), Err(Refusal::Redirected)));
    assert!(matches!(delete::link(&file), Err(Refusal::Redirected)));
    assert!(victim.exists());
}

#[test]
fn links_go_without_their_target() {
    let fixture = Fixture::new();
    let target = fixture.file("target.txt", 10, 5);
    let path = fixture.root.join("link");
    link(&path, &target);
    let refused = delete::file(&path, stamp(&path), Mode::Delete);
    assert!(matches!(refused, Err(Refusal::Redirected)));
    assert!(matches!(delete::link(&target), Err(Refusal::Changed)));
    delete::link(&path).unwrap();
    assert!(target.exists() && fs::symlink_metadata(&path).is_err());
}

#[test]
fn only_empty_folders_go() {
    let fixture = Fixture::new();
    let file = fixture.file("folder/a.txt", 1, 5);
    let folder = file.parent().unwrap();
    assert!(matches!(delete::empty_folder(folder), Err(Refusal::NotEmpty)));
    fs::remove_file(&file).unwrap();
    delete::empty_folder(folder).unwrap();
    assert!(!folder.exists());
}

#[test]
fn protected_paths_and_sockets_are_refused() {
    let protected = Path::new("/System/Library/CoreServices/SystemVersion.plist");
    let refused = delete::file(protected, stamp(protected), Mode::Delete);
    assert!(matches!(refused, Err(Refusal::Protected)));

    // Names of sockets cannot be long, so this one is not in a fixture.
    let dir = tempfile::Builder::new().prefix("grf-").tempdir_in("/private/tmp").unwrap();
    let socket = dir.path().join("s");
    let _listener = UnixListener::bind(&socket).unwrap();
    let refused = delete::file(&socket, stamp(&socket), Mode::Delete);
    assert!(matches!(refused, Err(Refusal::Changed)));
}
