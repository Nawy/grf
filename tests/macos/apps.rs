//! Finds apps and their files in fixtures, and moves them to a stand-in for the Trash.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use grf::{
    delete::Mode,
    macos::{
        apps::{self, AppState, Places},
        files::{find, Group, State, Subject},
        in_use::InUse,
        report,
        trash::{run, Outcome},
    },
};

use crate::common::{fake_trash, link, Fixture, Running};

fn nothing_in_use() -> InUse {
    InUse::from_paths(["/x".into()].into_iter())
}

fn leftovers(places: &Places) -> Vec<Group> {
    find(places, &Subject::Leftovers, &nothing_in_use())
}

fn of_app(places: &Places, app: &Path) -> Group {
    let subject = Subject::Apps(vec![app.to_owned()]);
    find(places, &subject, &nothing_in_use()).remove(0)
}

/// Paths of a group without the root of the fixture, those that stay with a `-`.
fn paths(fixture: &Fixture, group: &Group) -> Vec<String> {
    let items = group.items.iter().map(|item| {
        let path = item.path.strip_prefix(&fixture.root).unwrap().display();
        format!("{}{path}", if item.keep.is_some() { "-" } else { "" })
    });
    items.collect()
}

#[test]
fn broken_apps_come_first_and_those_of_apple_last() {
    let fixture = Fixture::new();
    let places = fixture.places();
    fixture.app("Fine", "com.vendor.fine");
    let nested = fixture.app("Nested", "com.vendor.nested");
    fs::create_dir(fixture.root.join("Apps/Vendor Folder")).unwrap();
    fs::rename(nested, fixture.root.join("Apps/Vendor Folder/Nested.app")).unwrap();
    fixture.app("Mover", "com.apple.mover");
    let broken = fixture.app("Broken", "com.vendor.broken");
    fs::remove_file(broken.join("Contents/MacOS/Broken")).unwrap();
    let empty = fixture.app("Empty", "com.vendor.empty");
    fs::remove_file(empty.join("Contents/Info.plist")).unwrap();
    link(&fixture.root.join("Apps/Link.app"), &empty);

    let apps = apps::find(&places);
    let found: Vec<_> = apps.iter().map(|app| (app.name.as_str(), app.state)).collect();
    assert_eq!(
        found,
        [
            ("Broken", AppState::Broken),
            ("Empty", AppState::Broken),
            ("Fine", AppState::Used),
            ("Nested", AppState::Used),
            ("Mover", AppState::OfApple),
        ]
    );
    assert!(apps[2].size.bytes > 0);
    let mut out = Vec::new();
    report::apps(&apps, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Broken apps (2)") && text.contains("its program Broken is missing"));
}

#[test]
fn an_app_is_shown_with_its_files() {
    let fixture = Fixture::new();
    let places = fixture.places();
    let app = fixture.app("My App", "com.vendor.MyApp");
    fixture.app("Beta", "com.vendor.myapp.beta");
    for path in [
        "Application Support/My App/data",
        "Application Support/Vendor/MyApp2025.1/data",
        "Application Support/Vendor/Other/data",
        "Caches/com.vendor.MyApp.ShipIt/a",
        "Containers/com.vendor.myapp.helper/Data/a",
        "Group Containers/AB12CD34EF.com.vendor.MyApp/a",
        "Logs/My App/a.log",
        "Preferences/com.vendor.myapp.plist",
        "Preferences/com.vendor.myapp.beta.plist",
        "Preferences/com.vendor.myapp2.plist",
    ] {
        fixture.file(&format!("me/Lib/{path}"), 10, 1);
    }
    let group = of_app(&places, &app);
    assert_eq!((group.name.as_str(), group.state), ("My App", State::Installed));
    assert_eq!(
        paths(&fixture, &group),
        [
            "Apps/My App.app",
            "me/Lib/Application Support/My App",
            "me/Lib/Application Support/Vendor/MyApp2025.1",
            "me/Lib/Containers/com.vendor.myapp.helper",
            "-me/Lib/Group Containers/AB12CD34EF.com.vendor.MyApp",
            "me/Lib/Preferences/com.vendor.myapp.plist",
            "me/Lib/Caches/com.vendor.MyApp.ShipIt",
            "me/Lib/Logs/My App",
        ]
    );
}

#[test]
fn leftovers_are_grouped_and_need_proof() {
    let fixture = Fixture::new();
    let places = fixture.places();
    fixture.app("Fine", "com.vendor.fine");
    // The folder is named after the last part of the identifier.
    fixture.app("Chat", "com.maker.codex");
    fixture.file("bin/some-tool", 1, 90);
    fixture.file("Agents/com.agent.job.plist", 1, 90);
    for path in [
        // Gone.
        "Application Support/Gone/data",
        "Caches/com.gone-vendor.gone/a",
        "Preferences/com.gone-vendor.gone.plist",
        "Preferences/com.gone-vendor.gone.helper.plist",
        // Without proof.
        "Application Support/Mystery/Local Storage/a",
        "Application Support/Plain Folder/a",
        // Needed by something, or by macOS.
        "Application Support/Codex/Local Storage/a",
        "Preferences/com.vendor.other.plist",
        "Preferences/group.com.vendor.shared.plist",
        "Preferences/org.someone.some-tool.plist",
        "Preferences/com.agent.settings.plist",
        "Preferences/com.apple.dock.plist",
        "Group Containers/group.com.apple.notes/a",
        "Caches/main.kts.compiled.cache/a",
    ] {
        fixture.file(&format!("me/Lib/{path}"), 10, 90);
    }
    // Used lately, so its app must be somewhere.
    fixture.file("me/Lib/Preferences/com.alive.app.plist", 10, 90);
    fixture.file("me/Lib/Caches/com.alive.app/a", 10, 3);

    let groups = leftovers(&places);
    let found: Vec<_> =
        groups.iter().map(|g| (g.name.as_str(), g.state, paths(&fixture, g))).collect();
    let gone = [
        "me/Lib/Application Support/Gone",
        "me/Lib/Preferences/com.gone-vendor.gone.helper.plist",
        "me/Lib/Preferences/com.gone-vendor.gone.plist",
        "me/Lib/Caches/com.gone-vendor.gone",
    ];
    let mystery = ["me/Lib/Application Support/Mystery"];
    assert_eq!(
        found,
        [
            ("com.gone-vendor.gone", State::Gone, gone.map(String::from).to_vec()),
            ("Mystery", State::Unknown, mystery.map(String::from).to_vec()),
        ]
    );
}

fn move_all(fixture: &Fixture, places: &Places, subject: &Subject, mode: Mode) -> Outcome {
    let groups = find(places, subject, &nothing_in_use());
    let items = groups.into_iter().flat_map(|group| group.items).collect();
    run(places, subject, items, mode, &fixture.root.join("logs"), fake_trash).unwrap()
}

#[test]
fn an_app_goes_to_the_trash_with_its_files() {
    let fixture = Fixture::new();
    let places = fixture.places();
    let app = fixture.app("Mine", "com.vendor.mine");
    let data = fixture.file("me/Lib/Application Support/Mine/data", 10, 1);
    let subject = Subject::Apps(vec![app.clone()]);

    let outcome = move_all(&fixture, &places, &subject, Mode::DryRun);
    assert_eq!(outcome.moved, 2, "{:?}", outcome.kept);
    assert!(app.exists() && data.exists());

    let running = Running::start(&app.join("Contents/MacOS/Mine"));
    let outcome = move_all(&fixture, &places, &subject, Mode::Delete);
    assert_eq!((outcome.moved, outcome.kept.values().sum::<usize>()), (0, 2));
    drop(running);

    let outcome = move_all(&fixture, &places, &subject, Mode::Delete);
    assert_eq!(outcome.moved, 2, "{:?}", outcome.kept);
    assert!(!app.exists() && !data.exists());
    let text = report::trash_lines(&outcome).join("\n");
    assert!(text.contains("Moved 2 files and folders to the Trash"), "{text}");
    assert!(fs::read_to_string(&outcome.log).unwrap().contains("moved to the Trash"));
}

#[test]
fn what_changed_since_the_search_stays() {
    let fixture = Fixture::new();
    let places = fixture.places();
    for name in ["back", "swapped", "linked"] {
        fixture.file(&format!("me/Lib/Caches/com.{name}-vendor.app/a"), 10, 90);
    }
    let groups = leftovers(&places);
    assert_eq!(groups.len(), 3);
    let items = groups.into_iter().flat_map(|group| group.items).collect();

    let folder = |name: &str| -> PathBuf {
        fixture.root.join(format!("me/Lib/Caches/com.{name}-vendor.app"))
    };
    fixture.app("Back", "com.back-vendor.app");
    fs::remove_dir_all(folder("swapped")).unwrap();
    fixture.file("me/Lib/Caches/com.swapped-vendor.app/new", 10, 90);
    let precious = fixture.file("precious/a", 10, 90);
    fs::remove_dir_all(folder("linked")).unwrap();
    link(&folder("linked"), precious.parent().unwrap());

    let logs = fixture.root.join("logs");
    let never = |_: &Path| -> io::Result<()> { panic!("nothing may be moved") };
    let outcome = run(&places, &Subject::Leftovers, items, Mode::Delete, &logs, never).unwrap();
    assert_eq!((outcome.moved, outcome.kept["changed since the search"]), (0, 3));
    assert!(precious.exists());
}
