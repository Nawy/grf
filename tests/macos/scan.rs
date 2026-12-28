//! Scans fixtures that stand for a whole disk.
use std::{fs::File, path::Path};

use grf::{headless, rules::Category, scan::resolve, tree::Tree};

use crate::common::{age, link, Disk, Fixture};

fn scan(fixture: &Fixture) -> Tree {
    headless::scan(fixture.root.clone(), fixture.rules()).unwrap().tree
}

fn files(tree: &Tree, category: Category) -> Vec<String> {
    let mut paths: Vec<_> = tree
        .largest_files(category, 100)
        .into_iter()
        .map(|(path, _)| path.strip_prefix(tree.root()).unwrap().display().to_string())
        .collect();
    paths.sort();
    paths
}

#[test]
fn garbage_is_found_in_its_places() {
    let fixture = Fixture::new();
    let library = "Users/me/Library";
    for path in [
        "Caches/com.app/a",
        "Caches/Google/Chrome/Default/b",
        "Caches/Google/AndroidStudio2025.1/LocalHistory/changes",
        "Caches/JetBrains/IntelliJIdea2025.2/caches/c",
        "Caches/JetBrains/IntelliJIdea2025.2/LocalHistory/changes",
        "Caches/pypoetry/virtualenvs/env/bin/python",
        "Caches/Homebrew/d",
        "Application Support/Slack/Cache/e",
        "Application Support/Slack/storage.db",
        "Logs/App/app.log",
        "Logs/App/settings.json",
        "Logs/loose.log",
        "Developer/Xcode/DerivedData/App-abc/f",
    ] {
        fixture.file(&format!("{library}/{path}"), 10, 40);
    }
    fixture.file(&format!("{library}/Logs/App/new.log"), 10, 2);
    fixture.file("private/tmp/old/g", 10, 5);
    fixture.file("private/tmp/new/h", 10, 1);
    fixture.file("Users/me/.npm/_cacache/i", 10, 0);
    fixture.file("Users/me/.npm/_npx/tool/j", 10, 0);
    fixture.file("Users/me/Downloads/app.dmg", 10, 0);
    let tree = scan(&fixture);

    let under = |paths: &[&str]| -> Vec<String> {
        paths.iter().map(|path| format!("{library}/{path}")).collect()
    };
    assert_eq!(
        files(&tree, Category::AppCache),
        under(&["Application Support/Slack/Cache/e", "Caches/com.app/a"])
    );
    assert_eq!(files(&tree, Category::BrowserCache), under(&["Caches/Google/Chrome/Default/b"]));
    assert_eq!(files(&tree, Category::Logs), under(&["Logs/App/app.log", "Logs/loose.log"]));
    assert_eq!(files(&tree, Category::Temp), ["private/tmp/old/g"]);
    assert_eq!(
        files(&tree, Category::PackageCache),
        ["Users/me/.npm/_cacache/i".to_owned(), format!("{library}/Caches/Homebrew/d")]
    );
    assert_eq!(
        files(&tree, Category::DeveloperCache),
        under(&[
            "Caches/JetBrains/IntelliJIdea2025.2/caches/c",
            "Developer/Xcode/DerivedData/App-abc/f"
        ])
    );
    assert_eq!(files(&tree, Category::OldInstallers), ["Users/me/Downloads/app.dmg"]);
}

#[test]
fn build_folders_of_idle_projects_are_found() {
    let fixture = Fixture::new();
    for (project, age_days) in [("idle", 60), ("busy", 60)] {
        fixture.file(&format!("code/{project}/package-lock.json"), 1, age_days);
        fixture.file(&format!("code/{project}/node_modules/dep/index.js"), 10, age_days);
        fixture.file(&format!("rust/{project}/Cargo.lock"), 1, age_days);
        fixture.file(&format!("rust/{project}/target/debug/app"), 10, age_days);
    }
    fixture.file("code/busy/src/index.js", 1, 3);
    fixture.file("rust/busy/src/main.rs", 1, 3);
    fixture.file("code/no-lockfile/node_modules/dep/index.js", 10, 60);
    fixture.file("Tool.app/Contents/Resources/package-lock.json", 1, 60);
    fixture.file("Tool.app/Contents/Resources/node_modules/dep/index.js", 10, 60);
    let tree = scan(&fixture);
    assert_eq!(files(&tree, Category::NodeModules), ["code/idle/node_modules/dep/index.js"]);
    assert_eq!(files(&tree, Category::RustTarget), ["rust/idle/target/debug/app"]);
}

#[test]
fn folders_in_temp_stay_until_all_of_them_is_old() {
    let fixture = Fixture::new();
    for path in ["old/a", "checkout/.git/objects/b", "checkout/c", "loose"] {
        fixture.file(&format!("private/tmp/{path}"), 10, 5);
    }
    fixture.file("private/tmp/checkout/edited", 10, 0);
    age(&fixture.root.join("private/tmp/checkout"), 5);
    let found = ["private/tmp/loose", "private/tmp/old/a"];
    assert_eq!(files(&scan(&fixture), Category::Temp), found);
    for folder in ["checkout", "checkout/.git"] {
        let start = fixture.root.join("private/tmp").join(folder);
        let tree = headless::scan(start, fixture.rules()).unwrap().tree;
        assert_eq!(files(&tree, Category::Temp), [""; 0], "{folder}");
    }
}

#[test]
fn packages_and_links_are_not_entered() {
    let fixture = Fixture::new();
    let outside = Fixture::new();
    let large = |path: &str| {
        let path = fixture.file(path, 0, 5);
        File::options().write(true).open(&path).unwrap().set_len(3 << 30).unwrap();
        path
    };
    large("Users/me/Pictures/Photos Library.photoslibrary/originals/film.mov");
    // A file with a hole: long, but it takes no space.
    large("Users/me/disk.img");
    outside.file("Caches/com.app/a", 10, 5);
    std::fs::create_dir_all(fixture.root.join("Users/me/Library")).unwrap();
    link(&fixture.root.join("Users/me/Library/Caches"), &outside.root.join("Caches"));
    let tree = scan(&fixture);
    assert_eq!(files(&tree, Category::LargeFiles), [""; 0]);
    assert_eq!(files(&tree, Category::AppCache), [""; 0]);
}

#[test]
fn old_files_leave_out_apps_libraries_and_projects() {
    let fixture = Fixture::new();
    for path in [
        "Users/me/Documents/letter.txt",
        "Users/me/Documents/project/Package.swift",
        "Users/me/Documents/project/main.swift",
        "Users/me/Downloads/Tool.app/Contents/MacOS/Tool",
        "Users/me/Library/Mail/a",
        "Users/me/Pictures/Photos Library.photoslibrary/a.jpg",
        "Users/me/.config/tool/settings",
    ] {
        fixture.file(path, 10, 900);
    }
    fixture.file("Users/me/Documents/project/new.swift", 10, 1);
    fixture.file("Users/me/Documents/new.txt", 10, 1);
    let tree = headless::scan(fixture.root.clone(), fixture.old_file_rules(365)).unwrap().tree;
    assert_eq!(files(&tree, Category::OldFiles), ["Users/me/Documents/letter.txt"]);
}

#[test]
fn a_scan_does_not_start_where_nothing_may_be_removed() {
    let start = |path: &str| {
        let result = headless::scan(path.into(), Fixture::new().rules());
        result.err().map(|error| error.to_string()).unwrap_or_default()
    };
    assert!(start("/System/Library").contains("is protected"));
    assert!(start("/Applications").contains("is protected"));
    assert_eq!(resolve("/tmp").unwrap(), Path::new("/private/tmp"));
    assert!(resolve("/bin/sh").is_err() && resolve("/nowhere").is_err());

    let fixture = Fixture::new();
    let file = fixture.file("Users/me/Films.fcpbundle/a", 1, 1);
    age(&file, 1);
    let error = headless::scan(file.parent().unwrap().into(), fixture.rules()).err().unwrap();
    assert!(error.to_string().contains("package"), "{error}");
}

#[test]
fn other_disks_are_not_entered_and_have_a_trash() {
    let fixture = Fixture::new();
    let disk = Disk::mount(&fixture, "Users/me/Library/Caches/disk");
    let file = fixture.root.join("Users/me/Library/Caches/disk/a");
    std::fs::write(&file, "x").unwrap();
    fixture.file("Users/me/Library/Caches/com.app/a", 1, 1);
    let tree = scan(&fixture);
    assert_eq!(files(&tree, Category::AppCache), ["Users/me/Library/Caches/com.app/a"]);

    // The real one, but that of the disk for this test.
    grf::macos::api::trash(&file).unwrap();
    assert!(!file.exists());
    assert!(grf::macos::api::trash(&file).is_err(), "it is gone");
    drop(disk);
}
