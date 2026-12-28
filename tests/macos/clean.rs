//! Runs whole cleanups against real files.
use std::{
    fs::{self, File},
    process::Command,
};

use grf::{
    clean::{run, Log, Progress, Summary},
    delete::Mode,
    headless,
    tree::{Tally, Tree},
};

use crate::common::{age, Fixture, Running};

fn tree(fixture: &Fixture) -> Tree {
    let mut tree = headless::scan(fixture.root.clone(), fixture.rules()).unwrap().tree;
    tree.select_categories(|_| true);
    tree
}

fn clean(tree: Tree, mode: Mode) -> (Summary, String) {
    let logs = Fixture::new();
    let log = Log::create_in(&logs.root, tree.root(), mode).unwrap();
    let summary = run(tree, mode, log, &Progress::default());
    let text = fs::read_to_string(&summary.log).unwrap();
    (summary, text)
}

#[test]
fn a_cleanup_removes_what_was_found_and_keeps_the_rest() {
    let fixture = Fixture::new();
    let cache = fixture.file("Users/me/Library/Caches/com.app/deep/a", 5000, 5);
    let module = fixture.file("code/node_modules/dep/index.js", 5000, 60);
    fixture.file("code/yarn.lock", 1, 60);
    let photo = fixture.file("Users/me/Pictures/a.jpg", 5000, 5);

    let (summary, _) = clean(tree(&fixture), Mode::DryRun);
    assert_eq!(summary.removed, Tally { files: 2, bytes: 16384 });
    assert!(cache.exists() && module.exists());

    let (summary, log) = clean(tree(&fixture), Mode::Delete);
    assert_eq!(summary.removed, Tally { files: 2, bytes: 16384 });
    assert!(!fixture.root.join("code/node_modules").exists());
    assert!(!cache.parent().unwrap().exists());
    assert!(fixture.root.join("Users/me/Library/Caches/com.app").exists(), "apps expect it");
    assert!(photo.exists() && fixture.root.join("code/yarn.lock").exists());
    assert!(log.contains("deleted") && !log.contains('\r'), "{log}");
}

#[test]
fn everything_of_a_program_that_uses_some_of_it_stays() {
    let fixture = Fixture::new();
    let open = fixture.file("Users/me/Library/Caches/com.app/db/open", 10, 5);
    let other = fixture.file("Users/me/Library/Caches/com.app/a", 10, 5);
    let idle = fixture.file("Users/me/Library/Caches/com.idle/a", 10, 5);
    let log = fixture.file("Users/me/Library/Logs/App/open.log", 10, 30);
    let old_log = fixture.file("Users/me/Library/Logs/App/old.log", 10, 30);
    let program = fixture.program("private/tmp/setup/program");
    let helper = fixture.file("private/tmp/setup/data", 10, 90);
    let _open = [File::open(&open).unwrap(), File::open(&log).unwrap()];
    let _running = Running::start(&program);

    let (summary, _) = clean(tree(&fixture), Mode::Delete);
    for path in [&open, &other, &log, &program, &helper] {
        assert!(path.exists(), "{path:?}");
    }
    assert!(!idle.exists() && !old_log.exists());
    assert_eq!(summary.removed.files, 2);
    assert_eq!(summary.kept.values().sum::<u64>(), 5, "{:?}", summary.kept);
}

#[test]
fn modules_stay_while_a_program_works_in_the_project() {
    let fixture = Fixture::new();
    let module = fixture.file("bot/node_modules/dep/index.js", 10, 60);
    fixture.file("bot/package-lock.json", 1, 60);
    let folder = fixture.root.join("bot");
    let mut bot = Command::new("/bin/sleep").arg("60").current_dir(&folder).spawn().unwrap();
    let (summary, _) = clean(tree(&fixture), Mode::Delete);
    bot.kill().unwrap();
    bot.wait().unwrap();
    assert!(module.exists());
    assert_eq!(summary.kept["used by a running program"], 1);
    clean(tree(&fixture), Mode::Delete);
    assert!(!module.exists());
}

#[test]
fn hard_links_free_their_space_once() {
    for mode in [Mode::DryRun, Mode::Delete] {
        let fixture = Fixture::new();
        fixture.file("app/Cargo.lock", 1, 90);
        let first = fixture.file("app/target/debug/deps/a", 5000, 90);
        fs::hard_link(&first, fixture.root.join("app/target/debug/a")).unwrap();
        for folder in ["app/target/debug", "app/target"] {
            age(&fixture.root.join(folder), 90);
        }
        let (summary, _) = clean(tree(&fixture), mode);
        assert_eq!(summary.removed, Tally { files: 2, bytes: 8192 }, "{mode:?}");
    }
}
