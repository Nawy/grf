mod common;

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

use common::{age, junction, Fixture};
use grf::{
    rules::Category,
    scan::{resolve, Batch, Scan},
};

const TEMP: &str = r"Users\Dev\AppData\Local\Temp";

fn scan(fixture: &Fixture) -> (Vec<Batch>, Scan) {
    let scan = Scan::start(fixture.root.clone(), fixture.rules()).unwrap();
    let batches = scan.batches.iter().collect();
    (batches, scan)
}

/// `category: path relative to the fixture`, sorted.
fn found(fixture: &Fixture) -> Vec<(Category, String)> {
    let (batches, _) = scan(fixture);
    let mut found: Vec<_> = batches
        .iter()
        .flat_map(|batch| batch.files.iter().map(move |file| (batch, file)))
        .map(|(batch, file)| {
            let path = batch.folder.join(&file.name);
            let relative = path.strip_prefix(&fixture.root).unwrap();
            (batch.category, relative.to_str().unwrap().to_owned())
        })
        .collect();
    found.sort();
    found
}

#[test]
fn finds_classified_files_only() {
    let fixture = Fixture::new();
    fixture.file(&format!(r"{TEMP}\old\a.tmp"), 10, 5);
    fixture.file(&format!(r"{TEMP}\fresh.tmp"), 10, 0);
    fixture.file(&format!(r"{TEMP}\NTUSER.DAT"), 10, 5);
    fixture.file(r"Users\Dev\Downloads\linux.iso", 10, 1);
    fixture.file(r"Users\Dev\Documents\letter.txt", 10, 400);
    fixture.file(r"code\app\package-lock.json", 10, 90);
    fixture.file(r"code\app\node_modules\dep\index.js", 10, 90);

    assert_eq!(
        found(&fixture),
        [
            (Category::UserTemp, format!(r"{TEMP}\old\a.tmp")),
            (Category::NodeModules, r"code\app\node_modules\dep\index.js".into()),
            (Category::OldInstallers, r"Users\Dev\Downloads\linux.iso".into()),
        ]
    );
}

#[test]
fn only_old_folders_inside_a_zone_are_removable() {
    let fixture = Fixture::new();
    fixture.file(&format!(r"{TEMP}\old\a.tmp"), 10, 5);
    fixture.file(&format!(r"{TEMP}\new\a.tmp"), 10, 0);
    let (batches, _) = scan(&fixture);
    let removable: Vec<_> = batches
        .iter()
        .filter(|batch| batch.removable)
        .map(|batch| batch.folder.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(removable, ["old"]);
}

#[test]
fn does_not_follow_junctions() {
    let (fixture, outside) = (Fixture::new(), Fixture::new());
    fixture.file(&format!(r"{TEMP}\a.tmp"), 10, 5);
    outside.file("precious.tmp", 10, 5);
    junction(&fixture.root.join(TEMP).join("link"), &outside.root);
    assert_eq!(found(&fixture), [(Category::UserTemp, format!(r"{TEMP}\a.tmp"))]);
}

#[test]
fn counts_denied_folders_and_continues() {
    let fixture = Fixture::new();
    fixture.file(&format!(r"{TEMP}\a.tmp"), 10, 5);
    fixture.file(&format!(r"{TEMP}\secret\b.tmp"), 10, 5);
    let secret = fixture.root.join(TEMP).join("secret");
    let secret = secret.to_str().unwrap().trim_start_matches(r"\\?\").to_owned();
    // S-1-1-0 is "Everyone" in every display language.
    let icacls = |args: &[&str]| {
        assert!(Command::new("icacls").arg(&secret).args(args).output().unwrap().status.success());
    };
    icacls(&["/deny", "*S-1-1-0:(RD)"]);
    let (batches, scan) = scan(&fixture);
    icacls(&["/remove:d", "*S-1-1-0"]);

    assert_eq!(scan.progress.denied.load(Relaxed), 1);
    assert_eq!(batches.iter().map(|batch| batch.files.len()).sum::<usize>(), 1);
}

#[test]
fn stops_when_dropped() {
    let fixture = Fixture::new();
    for index in 0..50 {
        fixture.file(&format!(r"{TEMP}\{index}\a.tmp"), 1, 5);
    }
    let scan = Scan::start(fixture.root.clone(), fixture.rules()).unwrap();
    let progress = scan.progress.clone();
    drop(scan);
    // The walker threads hold the only other references.
    let start = Instant::now();
    while std::sync::Arc::strong_count(&progress) > 1 {
        assert!(start.elapsed() < Duration::from_secs(5), "scan did not stop");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn refuses_protected_roots() {
    let fixture = Fixture::new();
    let root = Path::new(r"C:\Windows\System32").to_owned();
    assert!(Scan::start(root, fixture.rules()).is_err());
}

#[test]
fn resolves_drive_shorthands() {
    let system = std::env::var("SystemDrive").unwrap();
    let expected = PathBuf::from(format!(r"\\?\{system}\"));
    let letter = &system[..1];
    for input in [letter.to_lowercase(), system.clone(), format!(r"{system}\")] {
        assert_eq!(resolve(&input).unwrap(), expected, "{input}");
    }
    let error = resolve(r"C:\no\such\folder").unwrap_err();
    assert!(error.to_string().contains("no\\such"));
    assert!(resolve(env!("CARGO_MANIFEST_DIR").to_owned().as_str()).is_ok());
    assert!(resolve(concat!(env!("CARGO_MANIFEST_DIR"), r"\Cargo.toml")).is_err());
}

#[test]
fn skips_files_that_are_not_on_this_disk() {
    let fixture = Fixture::new();
    fixture.file(&format!(r"{TEMP}\local.tmp"), 10, 5);
    let cloud = fixture.file(&format!(r"{TEMP}\cloud.tmp"), 10, 5);
    let cloud = cloud.to_str().unwrap().trim_start_matches(r"\\?\");
    assert!(Command::new("attrib").args(["+O", cloud]).status().unwrap().success());
    assert_eq!(found(&fixture), [(Category::UserTemp, format!(r"{TEMP}\local.tmp"))]);
}

/// Whether the build folder of an idle project is offered after touching one item.
fn offered(lockfile: &str, build_file: &str, touched: &str) -> bool {
    let fixture = Fixture::new();
    for file in [lockfile, r"src\deep\main", r".git\index", build_file] {
        fixture.file(&format!(r"app\{file}"), 1, 90);
    }
    if !touched.is_empty() {
        age(&fixture.root.join("app").join(touched), 1);
    }
    !found(&fixture).is_empty()
}

#[test]
fn build_folders_are_offered_only_for_idle_projects() {
    let node = |touched| offered("package-lock.json", r"node_modules\dep\index.js", touched);
    assert!(node(""));
    assert!(node(r"node_modules\dep"));
    assert!(!node(r"src\deep\main"));
    assert!(!node(r".git\index"));

    let rust = |touched| offered("Cargo.lock", r"target\debug\deps\app.exe", touched);
    assert!(rust(""));
    assert!(!rust(r"src\deep\main"));
    assert!(!rust(r"target\debug"));
    assert!(!rust(r"target\debug\deps"));
}

#[test]
fn dependencies_of_an_active_project_are_not_separate_projects() {
    let fixture = Fixture::new();
    fixture.file(r"app\package-lock.json", 1, 1);
    fixture.file(r"app\node_modules\dep\yarn.lock", 1, 90);
    fixture.file(r"app\node_modules\dep\node_modules\x\index.js", 1, 90);
    assert_eq!(found(&fixture), []);
}
