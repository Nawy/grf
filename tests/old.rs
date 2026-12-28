//! The search for old files, from the scan to the list of items.
mod common;

use std::{fs, path::Path};

use common::{age, junction, make_online_only, Fixture, Running};
use grf::{
    clean::{run, Log, Progress, Summary},
    delete::Mode,
    headless,
    rules::Category,
    scan::Scan,
    tree::{NodeId, Tally, Tree},
};

const OLD: NodeId = Category::OldFiles as NodeId;

/// Everything untouched for 100 days.
fn search(fixture: &Fixture) -> Tree {
    headless::scan(fixture.root.clone(), fixture.old_file_rules(100)).unwrap().tree
}

/// Items in display order, relative to the fixture.
fn items(fixture: &Fixture, tree: &mut Tree) -> Vec<String> {
    tree.set_expanded(OLD, true);
    let rows = tree.rows(None);
    let items = rows.iter().filter(|row| row.depth == 1);
    items
        .map(|row| {
            let path = tree.path(row.first);
            path.strip_prefix(&fixture.root).unwrap().to_str().unwrap().to_owned()
        })
        .collect()
}

fn found(fixture: &Fixture) -> Vec<String> {
    items(fixture, &mut search(fixture))
}

fn clean(fixture: &Fixture, tree: Tree) -> Summary {
    clean_with_log(fixture, tree).0
}

fn clean_with_log(fixture: &Fixture, tree: Tree) -> (Summary, String) {
    let logs = Fixture::new();
    let log = Log::create_in(&logs.root, &fixture.root, Mode::Delete).unwrap();
    let summary = run(tree, Mode::Delete, log, &Progress::default());
    let log = fs::read_to_string(&summary.log).unwrap();
    (summary, log)
}

#[test]
fn lists_old_folders_whole_and_other_old_files_alone_oldest_first() {
    let disk = Fixture::new();
    disk.file(r"photos\2010\a.jpg", 10, 900);
    disk.file(r"photos\2010\deep\b.jpg", 10, 700);
    disk.file(r"photos\new.jpg", 10, 5);
    disk.file(r"photos\single.jpg", 10, 800);
    disk.file(r"new\only.txt", 10, 5);
    disk.file(r"top.txt", 10, 200);
    let mut tree = search(&disk);
    // The folder counts from its newest file on.
    assert_eq!(items(&disk, &mut tree), [r"photos\single.jpg", r"photos\2010", "top.txt"]);
    assert_eq!(tree.category_total(Category::OldFiles), Tally { files: 4, bytes: 40 });
    assert_eq!(tree.selected(), Tally::default());
    assert_eq!(tree.left_out(), Tally::default());
}

#[test]
fn a_file_added_lately_is_not_old_whatever_its_modified_date() {
    let disk = Fixture::new();
    let copied = disk.file("copied.txt", 10, 5);
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(400 * 86_400);
    fs::File::options().write(true).open(copied).unwrap().set_modified(time).unwrap();
    assert!(found(&disk).is_empty());
}

#[test]
fn folders_of_windows_and_programs_are_not_entered() {
    let disk = Fixture::new();
    for folder in [
        "ProgramData",
        "Windows.old",
        r"Users\Dev\AppData\Local",
        r"Users\Dev\.ssh",
        "$AV_ASW",
        r"Users\Dev\go\pkg",
    ] {
        disk.file(&format!(r"{folder}\app\a.txt"), 10, 500);
    }
    disk.file(r"Users\Dev\Documents\letter.txt", 10, 500);
    disk.file(r"Users\Dev\Documents\NTUSER.DAT", 10, 500);
    disk.file(r"Users\Dev\.gitconfig", 10, 500);
    assert_eq!(found(&disk), [r"Users\Dev\Documents\letter.txt"]);

    let inside = disk.root.join(r"Users\Dev\AppData\Local\app");
    assert!(Scan::start(inside, disk.old_file_rules(100)).is_err());
    let windows = Path::new(r"\\?\C:\Windows\Temp").to_owned();
    assert!(Scan::start(windows, disk.old_file_rules(100)).is_err());
}

#[test]
fn projects_and_programs_are_all_or_nothing() {
    let disk = Fixture::new();
    disk.file(r"code\live\.git\objects\ab\c", 10, 500);
    disk.file(r"code\live\docs\old.md", 10, 500);
    disk.file(r"code\live\src\new.rs", 10, 5);
    disk.file(r"games\used\engine.dll", 10, 500);
    disk.file(r"games\used\save.dat", 10, 5);
    disk.file(r"code\dead\.git\HEAD", 10, 500);
    disk.file(r"code\dead\main.c", 10, 500);
    disk.file(r"data\db\PG_VERSION", 10, 500);
    disk.file(r"data\db\base\1\1259", 10, 500);
    disk.file(r"data\db\base\1\1260", 10, 1);
    // Stray files do not turn a collection into a project.
    disk.file(r"Users\Dev\Downloads\stray.dll", 10, 400);
    disk.file(r"Users\Dev\Downloads\new.zip", 10, 5);
    disk.file("package.json", 10, 300);
    let mut tree = search(&disk);
    assert_eq!(
        items(&disk, &mut tree),
        [r"code\dead", r"Users\Dev\Downloads\stray.dll", "package.json"]
    );
    assert_eq!(tree.left_out(), Tally { files: 5, bytes: 50 });
}

#[test]
fn shortcuts_are_only_listed_with_their_folder() {
    let disk = Fixture::new();
    disk.file("app.lnk", 10, 500);
    disk.file("desktop.ini", 10, 500);
    disk.file(r"old\app.lnk", 10, 500);
    disk.file(r"old\a.txt", 10, 500);
    let mut tree = search(&disk);
    assert_eq!(items(&disk, &mut tree), ["old"]);
    assert_eq!(tree.category_total(Category::OldFiles).files, 2);
}

#[test]
fn removes_an_old_folder_with_everything_that_was_in_it() {
    let disk = Fixture::new();
    disk.file(r"other\keep.txt", 10, 500);
    disk.file(r"old\deep\a.txt", 10, 500);
    fs::create_dir(disk.root.join(r"old\empty")).unwrap();
    junction(&disk.root.join(r"old\link"), &disk.root.join("other"));
    age(&disk.root.join(r"old\empty"), 500);
    age(&disk.root.join(r"old\link"), 500);
    let mut tree = search(&disk);
    let row = |tree: &Tree, name| {
        tree.rows(None).into_iter().find(|row| tree.path(row.first).ends_with(name)).unwrap().first
    };
    tree.set_expanded(OLD, true);
    let old = row(&tree, "old");
    tree.select(old, true);
    let summary = clean(&disk, tree);
    assert_eq!(summary.removed, Tally { files: 1, bytes: 10 });
    assert!(!disk.root.join("old").exists());
    assert!(disk.root.join(r"other\keep.txt").exists());
}

#[test]
fn new_or_unlisted_empty_folders_stay() {
    let disk = Fixture::new();
    disk.file(r"old\a.txt", 10, 500);
    fs::create_dir(disk.root.join(r"old\plans")).unwrap();
    // Old, but never shown.
    fs::create_dir(disk.root.join("unseen")).unwrap();
    age(&disk.root.join("unseen"), 500);
    let mut tree = search(&disk);
    tree.select(OLD, true);
    clean(&disk, tree);
    assert!(disk.root.join("unseen").exists());
    assert!(disk.root.join(r"old\plans").exists() && !disk.root.join(r"old\a.txt").exists());
}

#[test]
fn an_old_program_that_runs_is_left_whole() {
    let disk = Fixture::new();
    let program = disk.program(r"tools\app\bin\app.exe");
    age(&program, 500);
    let data = disk.file(r"tools\app\data\b.txt", 10, 500);
    let other = disk.file(r"other\c.txt", 10, 500);
    disk.file(r"tools\new.txt", 1, 1);
    let mut tree = search(&disk);
    tree.select(OLD, true);
    let running = Running::start(&program);
    let summary = clean(&disk, tree);
    drop(running);
    assert_eq!(summary.kept["used by a running program"], 2);
    assert!(data.exists() && program.exists() && !other.exists());
}

#[test]
fn a_program_with_new_files_is_left_out_even_without_libraries() {
    let disk = Fixture::new();
    disk.file(r"games\g\game.exe", 10, 500);
    disk.file(r"games\g\data\level.pak", 10, 500);
    disk.file(r"games\g\save.dat", 10, 1);
    let mut tree = search(&disk);
    assert!(items(&disk, &mut tree).is_empty());
    assert_eq!(tree.left_out().files, 2);
}

#[test]
fn online_only_files_count_as_new_and_still_mark_projects() {
    let disk = Fixture::new();
    disk.file(r"a\main.c", 10, 500);
    make_online_only(&disk.file(r"a\new.c", 10, 500));
    disk.file(r"b\old.js", 10, 500);
    disk.file(r"b\new.js", 10, 1);
    make_online_only(&disk.file(r"b\package.json", 10, 500));
    let mut tree = search(&disk);
    assert_eq!(items(&disk, &mut tree), [r"a\main.c"]);
    assert_eq!(tree.left_out().files, 1);
}

#[test]
fn starting_at_or_in_a_live_project_offers_nothing() {
    let disk = Fixture::new();
    disk.file(r"live\Cargo.toml", 10, 500);
    disk.file(r"live\src\old.rs", 10, 500);
    disk.file(r"live\new.rs", 10, 1);
    disk.file(r"dead\Cargo.toml", 10, 500);
    let at = |folder: &str| {
        headless::scan(disk.root.join(folder), disk.old_file_rules(100)).map(|result| result.tree)
    };
    let mut live = at("live").unwrap();
    assert!(items(&disk, &mut live).is_empty());
    assert_eq!(live.left_out().files, 2);
    let Err(error) = at(r"live\src") else { panic!("not refused") };
    assert!(error.to_string().contains("search that folder instead"));
    assert_eq!(items(&disk, &mut at("dead").unwrap()), [r"dead\Cargo.toml"]);
}

#[test]
fn a_repository_is_never_offered_without_its_files() {
    let disk = Fixture::new();
    disk.file(r"Users\Dev\Documents\.git\HEAD", 10, 500);
    disk.file(r"Users\Dev\Documents\new.txt", 10, 1);
    let mut tree = search(&disk);
    assert!(items(&disk, &mut tree).is_empty());
    assert_eq!(tree.left_out().files, 1);
}

#[test]
fn folders_with_something_hidden_from_the_list_are_not_old_as_a_whole() {
    let disk = Fixture::new();
    disk.file(r"linked\sub\a.txt", 10, 500);
    junction(&disk.root.join(r"linked\new-link"), &disk.root);
    disk.file(r"Users\Dev\notes\a.txt", 10, 500);
    disk.file(r"Users\Dev\AppData\b.txt", 10, 500);
    disk.file(r"locked\a.txt", 10, 500);
    disk.file(r"locked\secret\b.txt", 10, 500);
    fs::create_dir(disk.root.join("empty")).unwrap();
    age(&disk.root.join("empty"), 500);

    let secret = disk.root.join(r"locked\secret");
    let icacls = |args: &[&str]| {
        let path = secret.to_str().unwrap().trim_start_matches(r"\\?\");
        let output = std::process::Command::new("icacls").arg(path).args(args).output();
        assert!(output.unwrap().status.success());
    };
    icacls(&["/deny", "*S-1-1-0:(RD)"]);
    let mut items = found(&disk);
    icacls(&["/reset"]);
    items.sort();
    assert_eq!(items, [r"Users\Dev\notes", r"linked\sub", r"locked\a.txt"]);
}

#[test]
fn a_running_program_that_is_not_selected_is_not_mentioned() {
    let disk = Fixture::new();
    let program = disk.program(r"app\app.exe");
    age(&program, 500);
    disk.file("a.txt", 10, 400);
    let mut tree = search(&disk);
    tree.select(OLD, true);
    let app = tree.first_child(OLD).unwrap();
    tree.select(app, false);
    let _running = Running::start(&program);
    let (summary, log) = clean_with_log(&disk, tree);
    assert_eq!(summary.removed.files, 1);
    assert!(summary.kept.is_empty() && program.exists());
    assert!(!log.contains("KEPT"), "{log}");
}
