//! Connecting files to apps, with folders and a registry that only exist for the test.

use crate::common::{junction, key, Fixture};
use grf::windows::{
    apps,
    files::{find, Group, State, Subject, What},
    records::{Record, Registry},
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const HISTORY: &str = r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";

fn app(fixture: &Fixture, registry: &Registry, name: &str, folder: &str) {
    let values = [("DisplayName", name), ("InstallLocation", &fixture.text(folder))];
    key(&registry.user, &format!(r"{UNINSTALL}\{name}"), &values);
}

/// Windows remembers a program that is not there any more.
fn remembered(fixture: &Fixture, registry: &Registry, program: &str, name: &str) {
    let value = format!("{}.FriendlyAppName", fixture.text(program));
    key(&registry.user, HISTORY, &[(&value, name)]);
}

fn record(registry: &Registry, name: &str) -> Record {
    apps::find(registry).unwrap().into_iter().find(|record| record.name == name).unwrap()
}

fn page(fixture: &Fixture, registry: &Registry, name: &str) -> Group {
    let subject = Subject::Apps(vec![record(registry, name)]);
    find(registry, &fixture.places(), &subject).unwrap().remove(0)
}

fn leftovers(fixture: &Fixture, registry: &Registry) -> Vec<Group> {
    find(registry, &fixture.places(), &Subject::Leftovers).unwrap()
}

/// Paths below the fixture, with a mark for those that stay.
fn paths(fixture: &Fixture, group: &Group) -> Vec<String> {
    let root = fixture.text("");
    let short = |path: &str| path.strip_prefix(&root).unwrap().to_owned();
    let items = group.items.iter();
    items
        .map(|item| {
            let mark = if item.keep.is_some() { " stays" } else { "" };
            short(item.path.to_str().unwrap()) + mark
        })
        .collect()
}

fn names(groups: &[Group], state: State) -> Vec<&str> {
    let groups = groups.iter().filter(|group| group.state == state);
    groups.map(|group| group.name.as_str()).collect()
}

#[test]
fn everything_of_an_app_is_found() {
    let fixture = Fixture::new();
    for file in [
        r"Programs\Ghost\readme.txt",
        r"me\Roaming\Ghost\settings.json",
        r"me\Roaming\Ghost\logs\a.txt",
        r"me\Roaming\Ghost\Code Cache\js\b",
        r"me\Local\ghost-updater\c",
        r"AllUsers\Maker\Ghost\d",
        r"AllUsers\Maker\Other\e",
        r"me\.ghost\f",
        r"me\Documents\Ghost\save.dat",
        r"me\Local\CrashDumps\ghost.exe.12.dmp",
        r"me\Local\CrashDumps\ghostly.exe.12.dmp",
        r"Menu\Ghost.lnk",
        r"me\Roaming\Ghostly\g",
    ] {
        fixture.file(file, 10, 5);
    }
    let registry = fixture.registry();
    app(&fixture, &registry, "Ghost 1.2.3 (x64)", r"Programs\Ghost");
    let entry = registry.user.create(&format!(r"{UNINSTALL}\Ghost 1.2.3 (x64)")).unwrap();
    let gone = [fixture.text(r"Programs\Ghost\ghost.exe"), fixture.text(r"Programs\Ghost\un.exe")];
    entry.set(&grf::windows::registry::Value::text("DisplayIcon", &gone[0])).unwrap();
    entry.set(&grf::windows::registry::Value::text("UninstallString", &gone[1])).unwrap();

    let group = page(&fixture, &registry, "Ghost 1.2.3 (x64)");
    assert_eq!(group.state, State::Gone);
    assert!(group.record.is_some());
    assert_eq!(
        paths(&fixture, &group),
        [
            r"Programs\Ghost",
            r"AllUsers\Maker\Ghost",
            r"me\.ghost",
            r"me\Local\ghost-updater",
            r"me\Roaming\Ghost",
            r"Menu\Ghost.lnk",
            r"me\Local\CrashDumps\ghost.exe.12.dmp",
            r"me\Documents\Ghost",
        ]
    );
    assert_eq!(group.items[4].content(), "Settings and data, logs 10 B, cache 10 B");
    assert_eq!(group.items[7].what, What::Work);
    let restricted = group.items.iter().filter(|item| item.restricted).count();
    assert_eq!(restricted, 3, "app folder, data for all users and the shortcut");
}

#[test]
fn an_installed_app_only_shows_its_files() {
    let fixture = Fixture::new();
    fixture.file(r"Programs\Fine\fine.exe", 1, 0);
    fixture.file(r"me\Roaming\Fine\a", 1, 0);
    let registry = fixture.registry();
    app(&fixture, &registry, "Fine", r"Programs\Fine");
    let record = record(&registry, "Fine");
    let group = page(&fixture, &registry, "Fine");
    assert_eq!(group.state, State::Installed);
    assert_eq!(paths(&fixture, &group), [r"Programs\Fine stays", r"me\Roaming\Fine stays"]);

    // After its uninstaller ran, the same page offers the rest.
    std::fs::remove_dir_all(fixture.root.join(r"Programs\Fine")).unwrap();
    registry
        .user
        .open_itself(&record.place.key, grf::windows::registry::Access::Delete)
        .unwrap()
        .delete()
        .unwrap();
    let subject = Subject::Apps(vec![record]);
    let group = find(&registry, &fixture.places(), &subject).unwrap().remove(0);
    assert_eq!(group.state, State::Gone);
    assert!(group.record.is_none());
    assert_eq!(paths(&fixture, &group), [r"me\Roaming\Fine"]);
}

#[test]
fn files_that_another_app_may_use_stay() {
    let fixture = Fixture::new();
    fixture.file(r"me\Roaming\Ghost\a", 1, 0);
    fixture.file(r"Programs\Ghost Pro\ghostpro.exe", 1, 0);
    let registry = fixture.registry();
    app(&fixture, &registry, "Ghost", "gone");
    app(&fixture, &registry, "Ghost Pro", r"Programs\Ghost Pro");
    let group = page(&fixture, &registry, "Ghost");
    assert_eq!(paths(&fixture, &group), [r"me\Roaming\Ghost stays"]);
    assert_eq!(group.items[0].keep.as_deref(), Some("may be used by Ghost Pro"));
    assert!(leftovers(&fixture, &registry).is_empty());
}

#[test]
fn odd_app_folders_stay() {
    let fixture = Fixture::new();
    fixture.file(r"Games\Quest\quest.exe", 1, 0);
    fixture.file(r"Games\Other\other.exe", 1, 0);
    fixture.file(r"me\Roaming\x\a", 1, 0);
    let registry = fixture.registry();
    app(&fixture, &registry, "Other", r"Games\Other");
    let cases = [
        ("Quest", r"Games\Quest", None),
        ("Games", "Games", Some("also contains Other")),
        ("Programs", "Programs", Some("not a folder of its own")),
        ("me", "me", Some("not a folder of its own")),
        ("Strange", r"me\Roaming\x", Some("its name does not match the app")),
    ];
    for (name, folder, keep) in cases {
        fixture.file(r"Programs\filler", 1, 0);
        app(&fixture, &registry, name, folder);
        // Without an uninstaller that works it is broken, although its files are there.
        let entry = registry.user.create(&format!(r"{UNINSTALL}\{name}")).unwrap();
        let gone = fixture.text(r"gone\un.exe");
        entry.set(&grf::windows::registry::Value::text("UninstallString", &gone)).unwrap();
        let group = page(&fixture, &registry, name);
        assert_eq!(group.items[0].what, What::Program, "{name}");
        assert_eq!(group.items[0].keep.as_deref(), keep, "{name}");
        registry
            .user
            .open_itself(&format!(r"{UNINSTALL}\{name}"), grf::windows::registry::Access::Delete)
            .unwrap()
            .delete()
            .unwrap();
    }
}

#[test]
fn leftovers_need_proof_that_the_app_is_gone() {
    let fixture = Fixture::new();
    for name in ["Ghost", "Old", "Fine", "tool", "Unclear", "Busy", "Microsoft", "Built", "Active"]
    {
        let age = if ["Busy", "Active"].contains(&name) { 1 } else { 90 };
        fixture.file(&format!(r"me\Roaming\{name}\a"), 1, age);
    }
    fixture.file(r"Programs\Fine\fine.exe", 1, 0);
    fixture.file(r"Tools\tool.exe", 1, 0);
    fixture.file(r"me\Local\Publisher\Ghost\b", 1, 90);
    fixture.file(r"me\Local\Publisher\Else\b", 1, 90);
    let registry = fixture.registry();
    app(&fixture, &registry, "Ghost", "gone");
    app(&fixture, &registry, "Fine", r"Programs\Fine");
    remembered(&fixture, &registry, r"Programs\Old\old.exe", "Old");
    remembered(&fixture, &registry, r"Programs\Fine\1.0\fine.exe", "Fine");
    remembered(&fixture, &registry, r"Programs\Active\active.exe", "Active");
    remembered(&fixture, &registry, r"Projects\Built\built.exe", "Built");

    let groups = leftovers(&fixture, &registry);
    assert_eq!(names(&groups, State::Gone), ["Ghost", "Old"]);
    // Built by the user, never seen, and used only yesterday.
    assert_eq!(names(&groups, State::Unknown), ["Active", "Built", "Unclear"]);
    assert_eq!(paths(&fixture, &groups[0]), [r"me\Local\Publisher\Ghost", r"me\Roaming\Ghost"]);
}

#[test]
fn programs_in_the_start_menu_keep_their_folder() {
    let fixture = Fixture::new();
    for name in ["Ghost", "Unheard", "Инструмент"] {
        let program = format!(r"me\Local\{name}\tool\t.exe");
        fixture.file(&program, 1, 90);
        let wide: Vec<u8> =
            fixture.text(&program).encode_utf16().flat_map(u16::to_le_bytes).collect();
        let link = fixture.file(&format!(r"Menu\Tools\{name} tool.lnk"), 1, 90);
        std::fs::write(link, [b"L\0\x01", wide.as_slice(), b"\0\0"].concat()).unwrap();
    }
    let registry = fixture.registry();
    app(&fixture, &registry, "Ghost", "gone");
    assert!(leftovers(&fixture, &registry).is_empty());
    std::fs::remove_file(fixture.root.join(r"me\Local\Ghost\tool\t.exe")).unwrap();
    assert_eq!(names(&leftovers(&fixture, &registry), State::Gone), ["Ghost"], "a dead shortcut");
}

#[test]
fn links_are_not_followed_or_offered() {
    let fixture = Fixture::new();
    fixture.file(r"elsewhere\precious", 1000, 90);
    fixture.file(r"me\Local\Ghost\a", 1, 90);
    let registry = fixture.registry();
    app(&fixture, &registry, "Ghost", "gone");
    fixture.places();
    junction(&fixture.root.join(r"me\Roaming\Ghost"), &fixture.root.join("elsewhere"));
    junction(&fixture.root.join(r"me\Local\Ghost\link"), &fixture.root.join("elsewhere"));
    let group = page(&fixture, &registry, "Ghost");
    assert_eq!(paths(&fixture, &group), [r"me\Local\Ghost"]);
    assert_eq!(group.items[0].size.bytes, 1);
}

/// Adds an entry with any values.
fn entry(registry: &Registry, name: &str, values: &[(&str, &str)]) {
    key(&registry.user, &format!(r"{UNINSTALL}\{name}"), &[("DisplayName", name)]);
    key(&registry.user, &format!(r"{UNINSTALL}\{name}"), values);
}

fn keep(group: &Group, item: usize) -> Option<&str> {
    group.items[item].keep.as_deref()
}

#[test]
fn an_old_record_does_not_take_the_folder_of_the_new_version() {
    let fixture = Fixture::new();
    fixture.file(r"Programs\nodejs\node.exe", 1, 0);
    let (folder, gone) = (fixture.text(r"Programs\nodejs"), fixture.text(r"gone\un.exe"));
    let works = fixture.file(r"fine\un.exe", 1, 0);
    let registry = fixture.registry();
    entry(&registry, "Node.js 18", &[("InstallLocation", &folder), ("UninstallString", &gone)]);
    assert_eq!(keep(&page(&fixture, &registry, "Node.js 18"), 0), None);
    let works = works.to_str().unwrap().trim_start_matches(r"\\?\");
    entry(&registry, "Node.js", &[("UninstallString", works)]);
    assert_eq!(keep(&page(&fixture, &registry, "Node.js 18"), 0), Some("may be used by Node.js"));
}

#[test]
fn a_publisher_folder_stays_for_its_other_apps() {
    let fixture = Fixture::new();
    fixture.file(r"Programs\Maker\Paint\paint.exe", 1, 90);
    fixture.file(r"me\Roaming\Maker\Paint\s", 1, 90);
    fixture.file(r"fine\un.exe", 1, 0);
    let (folder, gone) = (fixture.text(r"Programs\Maker"), fixture.text(r"gone\un.exe"));
    let registry = fixture.registry();
    let values =
        [("InstallLocation", &*folder), ("UninstallString", &*gone), ("Publisher", "Maker Inc.")];
    entry(&registry, "Maker Ghost", &values);
    let group = page(&fixture, &registry, "Maker Ghost");
    assert_eq!(keep(&group, 0), Some("also contains Paint"), "known by its publisher alone");
    entry(&registry, "Paint", &[("UninstallString", &fixture.text(r"fine\un.exe"))]);
    let group = page(&fixture, &registry, "Maker Ghost");
    assert_eq!((group.items.len(), keep(&group, 0)), (1, Some("also contains Paint")));
}

#[test]
fn a_folder_named_after_the_publisher_says_nothing_about_the_app() {
    let fixture = Fixture::new();
    fixture.file(r"me\Roaming\Maker\s", 1, 90);
    let registry = fixture.registry();
    let gone = fixture.text(r"gone\Maker");
    entry(&registry, "Quest", &[("InstallLocation", &gone)]);
    entry(&registry, "Maker Quest", &[("InstallLocation", &gone), ("Publisher", "Maker, Inc.")]);
    fixture.places();
    let groups = leftovers(&fixture, &registry);
    assert_eq!((names(&groups, State::Unknown), groups.len()), (vec!["Maker"], 1));
}

#[test]
fn a_publisher_folder_stays_whatever_the_names_are() {
    for (broken, installed) in [("", ""), ("Maker Software", ""), ("", "Maker Inc.")] {
        let fixture = Fixture::new();
        let program = if installed.is_empty() { r"Paint\paint.exe" } else { "readme" };
        fixture.file(&format!(r"Programs\Maker\{program}"), 1, 0);
        fixture.file(r"fine\un.exe", 1, 0);
        let registry = fixture.registry();
        let [folder, gone, works] =
            [r"Programs\Maker", r"gone\un.exe", r"fine\un.exe"].map(|path| fixture.text(path));
        let values =
            [("InstallLocation", &*folder), ("UninstallString", &*gone), ("Publisher", broken)];
        entry(&registry, "Maker Ghost", &values);
        entry(&registry, "Studio", &[("UninstallString", &*works), ("Publisher", installed)]);
        let group = page(&fixture, &registry, "Maker Ghost");
        assert!(keep(&group, 0).is_some(), "{broken:?} {installed:?}");
    }
}

#[test]
fn even_an_exact_name_does_not_hide_other_programs() {
    // Publisher of the installed app, what is in the folder, whether it stays.
    let cases = [
        ("Maker Software GmbH", "readme", true),
        ("", r"Paint\paint.exe", true),
        ("", r"Paint\paint.dll", true),
        ("", r"plugins\a.dll", false),
        ("", r"bin\maker.exe", false),
    ];
    for (publisher, file, stays) in cases {
        let fixture = Fixture::new();
        fixture.file(&format!(r"Programs\Maker\{file}"), 1, 0);
        fixture.file(r"fine\un.exe", 1, 0);
        let registry = fixture.registry();
        let [folder, gone, works] =
            [r"Programs\Maker", r"gone\un.exe", r"fine\un.exe"].map(|path| fixture.text(path));
        entry(&registry, "Maker", &[("InstallLocation", &folder), ("UninstallString", &gone)]);
        entry(&registry, "Studio", &[("UninstallString", &works), ("Publisher", publisher)]);
        let group = page(&fixture, &registry, "Maker");
        assert_eq!(keep(&group, 0).is_some(), stays, "{publisher:?} {file}: {group:?}");
    }
}

#[test]
fn a_link_as_app_folder_is_not_followed() {
    let fixture = Fixture::new();
    fixture.file(r"me\Documents\Ghost Project\work", 1, 0);
    fixture.places();
    junction(
        &fixture.root.join(r"AllUsers\Ghost"),
        &fixture.root.join(r"me\Documents\Ghost Project"),
    );
    let registry = fixture.registry();
    let (folder, gone) = (fixture.text(r"AllUsers\Ghost"), fixture.text(r"gone\un.exe"));
    entry(&registry, "Ghost", &[("InstallLocation", &folder), ("UninstallString", &gone)]);
    let group = page(&fixture, &registry, "Ghost");
    assert_eq!((group.items.len(), keep(&group, 0)), (1, Some("behind a link")));
}

#[test]
fn odd_spellings_of_the_app_folder_change_nothing() {
    let fixture = Fixture::new();
    fixture.file(r"Games\Second\other.exe", 1, 0);
    fixture.file(r"Games\q.exe", 1, 0);
    let registry = fixture.registry();
    app(&fixture, &registry, "Other", r"Games\Second");
    let [gone, icon, plain] =
        [r"gone\un.exe", r"Games\q.exe", "Games"].map(|path| fixture.text(path));
    let detour = format!(r"{plain}\Second\..\");
    for folder in [format!(r"\\?\{plain}"), detour, plain.to_uppercase()] {
        let values =
            [("InstallLocation", &*folder), ("UninstallString", &*gone), ("DisplayIcon", &*icon)];
        entry(&registry, "Games", &values);
        let group = page(&fixture, &registry, "Games");
        assert_eq!(keep(&group, 0), Some("also contains Other"), "{folder}");
    }
}

#[test]
fn a_too_broad_app_folder_does_not_lift_the_protection() {
    let fixture = Fixture::new();
    fixture.file(r"Programs\Foobar\foobar.exe", 1, 0);
    fixture.file(r"me\Roaming\Foobar\s", 1, 0);
    let registry = fixture.registry();
    let (folder, gone) = (fixture.text("Programs"), fixture.text(r"gone\un.exe"));
    entry(&registry, "Foobar", &[("InstallLocation", &folder), ("UninstallString", &gone)]);
    let group = page(&fixture, &registry, "Foobar");
    assert_eq!(group.items.len(), 2);
    assert!(group.items.iter().all(|item| item.keep.is_some()), "{group:?}");
}

#[test]
fn installed_programs_keep_the_folders_around_them() {
    let fixture = Fixture::new();
    fixture.file(r"me\Local\Zed Group\apps\Painter\painter.exe", 1, 90);
    fixture.file(r"me\Local\Tooling\bin\xyz.exe", 1, 90);
    fixture.file(r"AllUsers\Sketcher\s", 1, 90);
    fixture.file(r"Sketches\p.exe", 1, 0);
    let registry = fixture.registry();
    let mut places = fixture.places();
    let find = |places: &_| find(&registry, places, &Subject::Leftovers).unwrap();
    assert_eq!(names(&find(&places), State::Unknown), ["Sketcher", "Tooling", "Zed Group"]);
    places.search_path.push(fixture.text(r"me\Local\Tooling\bin").into());
    app(&fixture, &registry, "Painter", r"me\Local\Zed Group\apps\Painter");
    // Windows does not list this one.
    app(&fixture, &registry, "Sketcher", "Sketches");
    entry(&registry, "Sketcher", &[("ParentKeyName", "Suite")]);
    assert!(find(&places).is_empty());
}

#[test]
fn a_part_may_be_called_like_another_app() {
    let fixture = Fixture::new();
    fixture.file(r"me\Roaming\Ghost\Painter\s", 1, 90);
    fixture.file(r"Painter\painter.exe", 1, 0);
    let registry = fixture.registry();
    app(&fixture, &registry, "Ghost", "gone");
    app(&fixture, &registry, "Painter", "Painter");
    fixture.places();
    let groups = leftovers(&fixture, &registry);
    assert_eq!((names(&groups, State::Unknown), groups.len()), (vec!["Ghost"], 1));
    assert_eq!(groups[0].reason, "Still contains a folder that is named like Painter");
    app(&fixture, &registry, "Painter", r"me\Roaming\Ghost\Painter");
    fixture.file(r"me\Roaming\Ghost\Painter\painter.exe", 1, 90);
    assert!(leftovers(&fixture, &registry).is_empty(), "now it really is in there");
}

#[test]
fn an_updated_program_is_not_gone() {
    let fixture = Fixture::new();
    let program = fixture.file(r"me\Local\Foobar\app-2.0\foobar.exe", 1, 90);
    let registry = fixture.registry();
    remembered(&fixture, &registry, r"me\Local\Foobar\app-1.0\foobar.exe", "Foobar");
    fixture.places();
    let groups = leftovers(&fixture, &registry);
    assert_eq!((names(&groups, State::Unknown), groups.len()), (vec!["Foobar"], 1));
    std::fs::rename(&program, program.with_file_name("setup.exe")).unwrap();
    assert_eq!(names(&leftovers(&fixture, &registry), State::Gone), ["Foobar"]);
}
