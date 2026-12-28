//! Finding dead entries, in a registry that only exists for the test.
mod common;

use common::{junction, key, Fixture};
use grf::{
    leftovers,
    records::{Registry, Section},
    win::registry::Value,
};

const CURRENT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
const CLASSES: &str = r"SOFTWARE\Classes";
const FLAGS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\AppCompatFlags";

fn found(registry: &Registry) -> Vec<(Section, String)> {
    let records = leftovers::find(registry).unwrap();
    records.into_iter().map(|record| (record.section, record.name)).collect()
}

#[test]
fn an_empty_registry_is_fine() {
    let fixture = Fixture::new();
    assert_eq!(found(&fixture.registry()), []);
}

#[test]
fn only_entries_of_missing_programs_are_found() {
    let fixture = Fixture::new();
    fixture.file("here.exe", 1, 0);
    let (here, gone) = (fixture.text("here.exe"), fixture.text(r"no\gone.exe"));
    let registry = fixture.registry();
    let (machine, user) = (&registry.machine, &registry.user);
    let start = format!("\"{gone}\" --hidden");
    let odd = [
        ("", gone.as_str()),
        ("alive", &here),
        ("dead", &start),
        ("tool", "rundll32 x"),
        ("windows", r"C:\Windows\none.exe"),
    ];
    key(user, &format!(r"{CURRENT}\Run"), &odd);
    key(
        machine,
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
        &[("dead32", &gone)],
    );
    key(machine, &format!(r"{CURRENT}\App Paths\dead.exe"), &[("", &gone)]);
    key(machine, &format!(r"{CURRENT}\App Paths\alive.exe"), &[("", &here)]);
    key(machine, &format!(r"{CURRENT}\App Paths\empty.exe"), &[("Path", &gone)]);
    let layers = [(gone.as_str(), "~ RUNASADMIN"), (&here, "~ RUNASADMIN")];
    key(user, &format!(r"{FLAGS}\Layers"), &layers);
    key(user, &format!(r"{FLAGS}\Compatibility Assistant\Store"), &layers);
    let mui = r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
    key(user, mui, &[(&format!("{gone}.FriendlyAppName"), "Gone"), ("LangID", ""), (&gone, "")]);

    let expected = [
        (Section::Startup, "dead"),
        (Section::Startup, "dead32"),
        (Section::AppPath, "dead.exe"),
        (Section::Compatibility, "gone.exe"),
        (Section::History, "gone.exe"),
        (Section::History, "gone.exe"),
    ];
    assert_eq!(found(&registry), expected.map(|(section, name)| (section, name.to_owned())));
}

#[test]
fn file_types_are_listed_only_if_nothing_opens_them() {
    let fixture = Fixture::new();
    fixture.file("here.exe", 1, 0);
    let here = format!("\"{}\" \"%1\"", fixture.text("here.exe"));
    let gone = format!("\"{}\" \"%1\"", fixture.text(r"no\gone.exe"));
    let registry = fixture.registry();
    let command = |class: &str, verb: &str, text: &str| {
        key(&registry.user, &format!(r"{CLASSES}\{class}\shell\{verb}\command"), &[("", text)])
    };
    command("Dead.File", "open", &gone);
    command("Dead.File", "print", &gone);
    command("Half.File", "open", &gone);
    command("Half.File", "print", &here);
    command("Delegated", "open", &gone).set(&Value::text("DelegateExecute", "{0}")).unwrap();
    command("Advertised", "open", &gone).set(&Value::text("command", "x")).unwrap();
    command(".ext", "open", &gone);
    command("Handler", "open", &gone);
    key(&registry.user, &format!(r"{CLASSES}\Handler\shellex"), &[]);
    command("Menu", "open", &gone);
    key(&registry.user, &format!(r"{CLASSES}\Menu\shell\more"), &[("SubCommands", "")]);
    key(&registry.user, &format!(r"{CLASSES}\No.Verbs\shell"), &[]);
    // Shared by all programs, and with a working part besides the dead one.
    command("Directory", "open", &gone);
    command("Extended", "open", &gone);
    command(r"Extended\Background", "open", &here);
    command("Target", "play", &gone);
    key(&registry.user, &format!(r"{CLASSES}\Target\shell\play\DropTarget"), &[]);
    command("Submenu", "menu", &gone);
    command(r"Submenu\shell\menu", "inner", &here);
    // One half in each of the two trees.
    command("Merged", "open", &here);
    key(&registry.machine, &format!(r"{CLASSES}\Merged\shell\open\command"), &[("", &gone)]);
    command(r"Applications\gone.exe", "open", &gone);
    command(r"Applications\here.exe", "open", &here);
    assert_eq!(
        found(&registry),
        [(Section::OpenWith, "gone.exe".to_owned()), (Section::FileType, "Dead.File".to_owned())]
    );
}

#[test]
fn control_characters_never_reach_the_terminal() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    key(&registry.user, &format!(r"{CURRENT}\Run"), &[("a\x1b[2J", &fixture.text("gone.exe"))]);
    let records = leftovers::find(&registry).unwrap();
    assert_eq!(records[0].name, "a [2J");
    assert!(!records[0].place.to_string().contains('\x1b'));
}

#[test]
fn a_moved_folder_on_an_unplugged_drive_is_not_missing() {
    let fixture = Fixture::new();
    let target = fixture.root.join("target");
    std::fs::create_dir(&target).unwrap();
    junction(&fixture.root.join("Games"), &target);
    let registry = fixture.registry();
    key(&registry.user, &format!(r"{CURRENT}\Run"), &[("game", &fixture.text(r"Games\g\g.exe"))]);
    assert_eq!(found(&registry).len(), 1, "the link works and nothing is there");
    std::fs::remove_dir(target).unwrap();
    assert_eq!(found(&registry), []);
}

#[test]
fn default_apps_need_their_description() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    key(&registry.machine, r"SOFTWARE\Here\Capabilities", &[]);
    key(&registry.machine, r"SOFTWARE\WOW6432Node\Here32\Capabilities", &[]);
    key(
        &registry.machine,
        r"SOFTWARE\RegisteredApplications",
        &[
            ("here", r"Software\Here\Capabilities"),
            ("here32", r"Software\Here32\Capabilities"),
            ("gone", r"Software\Gone\Capabilities"),
            ("Notepad", r"Software\Microsoft\Windows\Notepad\Capabilities"),
            ("AppX123", r"Software\Gone\Capabilities"),
            ("odd", "x"),
            ("wide", "Softwareé"),
        ],
    );
    assert_eq!(found(&registry), [(Section::DefaultApp, "gone".to_owned())]);
}
