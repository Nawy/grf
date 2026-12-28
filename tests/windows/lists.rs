//! Drives the lists of apps and registry entries with key presses.

use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::common::{fake_recycle, key, Fixture};
use grf::windows::{
    records::Tool,
    tui::{AppScreen, AppTool},
};
use grf::{
    delete::Mode,
    tui::{draw, App, Choice, Screen, Search},
};
use ratatui::{
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    Terminal,
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

fn screen_at(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(frame, app)).unwrap();
    terminal.backend().to_string()
}

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[track_caller]
fn assert_shows(app: &mut App, parts: &[&str]) {
    let screen = screen_at(app, 110, 30);
    for part in parts {
        assert!(screen.contains(part), "{part:?} is not on screen:\n{screen}");
    }
}

#[track_caller]
fn wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The app list with one app for all users that is gone, one for this user, and one
/// that works.
fn app_list(fixture: &Fixture) -> App {
    fixture.file(r"fine\app.exe", 1, 0);
    let registry = fixture.registry();
    let roots = [("ghost", &registry.machine), ("mine", &registry.user), ("fine", &registry.user)];
    for (name, root) in roots {
        let values = [("DisplayName", name), ("InstallLocation", &fixture.text(name))];
        key(root, &format!(r"{UNINSTALL}\{name}"), &values);
    }
    let mut app = App::new(Mode::Delete, Search::rules);
    app.elevated = false;
    app.system.registry = Arc::new(registry);
    app.system.places = Arc::new(fixture.places());
    app.system.recycle = fake_recycle;
    app.system.start = |_, _| panic!("no program may be started");
    app.log_folder = Ok(fixture.root.join("logs"));
    app.choice = Choice::Apps(AppTool::Records(Tool::Apps));
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, &["Reading the registry"]);
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::List(_))));
    app
}

#[test]
fn all_tools_can_be_chosen() {
    let mut app = App::new(Mode::Delete, Search::rules);
    for name in [
        "Garbage files",
        "Old files",
        "Installed apps",
        "File leftovers",
        "Registry",
        "Docker",
        "Docker",
    ] {
        assert_shows(&mut app, &[&format!("▸ {name}")]);
        press(&mut app, KeyCode::Down);
    }
    for _ in 0..6 {
        press(&mut app, KeyCode::Up);
    }
    assert_eq!(app.choice, Choice::Files(Search::Garbage));
}

#[test]
fn apps_are_marked_and_working_ones_cannot_be_selected() {
    let fixture = Fixture::new();
    let mut app = app_list(&fixture);
    assert_shows(
        &mut app,
        &["2 broken of 3", "[ ] ✗ ghost", "[ ] ✗ mine", "    ✓ fine", "Selected 0", " admin "],
    );
    press(&mut app, KeyCode::Char('d'));
    assert!(matches!(app.screen, Screen::Apps(AppScreen::List(_))), "nothing is selected");
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Char(' '));
    assert_shows(&mut app, &["Selected 0"]);
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["[x] ✗ ghost", "[x] ✗ mine", "    ✓ fine", "Selected 2", "1 need"]);
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["Selected 0"]);

    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char(' '));
    assert_shows(&mut app, &["[-] Broken", "[x] ✗ ghost", r"HKEY_LOCAL_MACHINE\SOFTWARE"]);
    press(&mut app, KeyCode::Left); // to the title
    press(&mut app, KeyCode::Left); // fold
    assert!(!screen_at(&mut app, 110, 30).contains("ghost"));
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, &["[x] ✗ ghost"]);
}

fn open_page(app: &mut App, code: KeyCode) {
    press(app, code);
    wait(app, |app| matches!(app.screen, Screen::Apps(AppScreen::Files(_))));
}

fn remove_and_wait(app: &mut App) {
    press(app, KeyCode::Char('d'));
    screen_at(app, 110, 30);
    press(app, KeyCode::Char('y'));
    wait(app, |app| matches!(app.screen, Screen::Apps(AppScreen::Trashed { .. })));
}

#[test]
fn removing_apps_shows_their_files_and_asks_first() {
    let fixture = Fixture::new();
    fixture.file(r"mine\readme", 1, 0);
    fixture.file(r"me\Roaming\mine\settings", 1, 0);
    let mut app = app_list(&fixture);
    // Its files are there, but its uninstaller is not.
    let uninstall = [("UninstallString", &*fixture.text(r"mine\un.exe"))];
    key(&app.system.registry.user, &format!(r"{UNINSTALL}\mine"), &uninstall);
    app.open(AppTool::Records(Tool::Apps));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::List(_))));
    press(&mut app, KeyCode::Char('a'));
    open_page(&mut app, KeyCode::Char('d'));
    let shown =
        ["2 apps", "[x] ✗ ghost", "[-] ✗ mine", "[x]  App folder", "[ ]  Settings", "Selected 3"];
    assert_shows(&mut app, &shown);

    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Char('y'));
    assert!(matches!(app.screen, Screen::Apps(AppScreen::Files(_))), "not before it was visible");
    screen_at(&mut app, 110, 9);
    press(&mut app, KeyCode::Char('y'));
    assert!(matches!(app.screen, Screen::Apps(AppScreen::Files(_))), "nor while it is cut off");
    let question =
        ["Remove these?", "1  app folders", "Recycle Bin", "2  entries", "1 of them will"];
    assert_shows(&mut app, &question);
    press(&mut app, KeyCode::Esc);
    assert_shows(&mut app, &["Selected 3"]);

    remove_and_wait(&mut app);
    assert_shows(
        &mut app,
        &["Moved 1 file or folder", "Removed 2 entries", "To bring them back, open", ".reg"],
    );
    assert!(!fixture.root.join("mine").exists());
    assert!(fixture.root.join(r"me\Roaming\mine\settings").exists(), "it was not selected");
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::List(_))));
    assert_shows(&mut app, &["0 broken of 1", "✓ fine"]);
}

#[test]
fn a_failed_backup_is_reported() {
    let fixture = Fixture::new();
    let mut app = app_list(&fixture);
    fixture.file("backups", 1, 0);
    press(&mut app, KeyCode::Char('a'));
    open_page(&mut app, KeyCode::Char('d'));
    remove_and_wait(&mut app);
    assert_shows(&mut app, &["Nothing was removed", "cannot write a backup"]);
}

#[test]
fn an_app_can_be_uninstalled_from_its_page() {
    let fixture = Fixture::new();
    fixture.file(r"fine\un.exe", 1, 0);
    fixture.file(r"me\Roaming\fine\settings", 1, 0);
    let mut app = app_list(&fixture);
    let place = format!(r"{UNINSTALL}\fine");
    let command = format!("\"{}\" /S", fixture.text(r"fine\un.exe"));
    key(&app.system.registry.user, &place, &[("UninstallString", &command)]);
    app.open(AppTool::Records(Tool::Apps));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::List(_))));
    press(&mut app, KeyCode::End);
    open_page(&mut app, KeyCode::Char('i'));
    assert_shows(&mut app, &["✓ fine", "Settings and data", "Press u", "Selected 0"]);
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&mut app, &["Selected 0"]);

    press(&mut app, KeyCode::Char('u'));
    press(&mut app, KeyCode::Char('y'));
    assert_shows(&mut app, &["Uninstall fine?", r"fine\un.exe /S"]);
    app.system.start = |_, _| Err(io::Error::other("declined"));
    press(&mut app, KeyCode::Char('y'));
    assert_shows(&mut app, &["cannot start the uninstaller: declined"]);

    app.elevated = true;
    press(&mut app, KeyCode::Char('u'));
    screen_at(&mut app, 110, 30);
    app.system.start = |_, _| panic!("anybody could have written that command");
    press(&mut app, KeyCode::Char('y'));
    assert_shows(&mut app, &["Start grf without administrator rights"]);
    app.elevated = false;

    app.system.start = |program, arguments| {
        assert!(program.ends_with(r"fine\un.exe") && arguments == "/S");
        Ok(())
    };
    press(&mut app, KeyCode::Char('u'));
    screen_at(&mut app, 110, 30);
    press(&mut app, KeyCode::Char('y'));
    assert_shows(&mut app, &["Press Enter when it is done"]);
    std::fs::remove_dir_all(fixture.root.join("fine")).unwrap();
    let access = grf::windows::registry::Access::Delete;
    app.system.registry.user.open_itself(&place, access).unwrap().delete().unwrap();
    open_page(&mut app, KeyCode::Enter);
    assert_shows(&mut app, &["✗ fine", "Not installed any more", "[ ]  Settings and data"]);
    press(&mut app, KeyCode::Char('u'));
    assert_shows(&mut app, &["fine is not installed"]);
    press(&mut app, KeyCode::Char('a'));
    remove_and_wait(&mut app);
    assert!(!fixture.root.join(r"me\Roaming\fine").exists());
}

#[test]
fn leftovers_are_grouped_and_unclear_ones_folded() {
    let fixture = Fixture::new();
    fixture.file(r"me\Roaming\ghost\a", 1, 90);
    fixture.file(r"me\Local\ghost\a", 1, 90);
    fixture.file(r"me\Documents\ghost\save", 1, 90);
    fixture.file(r"me\Local\unheard\a", 1, 90);
    let mut app = app_list(&fixture);
    app.open(AppTool::Leftovers);
    assert_shows(&mut app, &["Looking for files"]);
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Files(_))));
    assert_shows(&mut app, &["1 app is gone", "✗ ghost", "▸ [ ] No app found", "Selected 0"]);
    assert!(!screen_at(&mut app, 110, 30).contains("unheard"));
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["[ ]  Your files", "Selected 2"]);
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Char(' '));
    assert_shows(&mut app, &["▾ [ ] No app found", "? unheard", "Selected 2"]);
    press(&mut app, KeyCode::Char(' '));
    assert_shows(&mut app, &["▾ [x] No app found", "Selected 3"]);
    app.system.restart = |arguments| {
        assert_eq!(arguments, "leftovers");
        Ok(())
    };
    press(&mut app, KeyCode::Char('r'));
    assert!(app.quit);
    for (width, height) in [(1, 1), (5, 3), (20, 5), (300, 80)] {
        screen_at(&mut app, width, height);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Left);
    }
}

#[test]
fn restarting_as_administrator_leaves_only_if_it_worked() {
    let fixture = Fixture::new();
    let mut app = app_list(&fixture);
    app.mode = Mode::DryRun;
    app.system.restart = |_| Err(io::Error::other("declined"));
    press(&mut app, KeyCode::Char('r'));
    assert_shows(&mut app, &["cannot restart as administrator: declined"]);
    assert!(!app.quit);
    app.system.restart = |arguments| {
        assert_eq!(arguments, "apps --dry-run");
        Ok(())
    };
    press(&mut app, KeyCode::Char('r'));
    assert!(app.quit);

    let mut app = app_list(&Fixture::new());
    app.elevated = true;
    app.system.restart = |_| panic!("already an administrator");
    press(&mut app, KeyCode::Char('r'));
    press(&mut app, KeyCode::Char('a'));
    let screen = screen_at(&mut app, 110, 30);
    assert!(!screen.contains(" admin ") && !screen.contains("need admin"), "{screen}");
}

#[test]
fn folded_sections_are_not_selected_unseen() {
    let fixture = Fixture::new();
    let mut app = app_list(&fixture);
    let gone = fixture.text("gone.exe");
    let flags = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\AppCompatFlags";
    let user = &app.system.registry.user;
    key(user, &format!(r"{flags}\Layers"), &[(&gone, "x")]);
    key(user, &format!(r"{flags}\Compatibility Assistant\Store"), &[(&gone, "x")]);
    app.open(AppTool::Records(Tool::Registry));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::List(_))));
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["▸ [ ] Program history (1)", "Selected 1"]);
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["▾ [x] Program history (1)", "Selected 2"]);
}

#[test]
fn an_empty_registry_and_tiny_windows_are_fine() {
    let fixture = Fixture::new();
    let mut app = app_list(&fixture);
    let sizes = [(1, 1), (5, 3), (20, 5), (300, 80)];
    for (width, height) in sizes {
        screen_at(&mut app, width, height);
        press(&mut app, KeyCode::Down);
    }
    app.open(AppTool::Records(Tool::Registry));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::List(_))));
    assert_shows(&mut app, &["Nothing broken here"]);
    for code in [KeyCode::Left, KeyCode::Right, KeyCode::Enter, KeyCode::Char(' '), KeyCode::End] {
        press(&mut app, code);
    }
    for (width, height) in sizes {
        screen_at(&mut app, width, height);
    }
}
