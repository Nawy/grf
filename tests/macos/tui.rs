//! Drives the interface with key presses and looks at the rendered text.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use grf::{
    delete::Mode,
    macos::tui::{AppScreen, AppTool},
    tui::{draw, App, Choice, Screen, Search},
};
use ratatui::{
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    Terminal,
};

use crate::common::{fake_trash, Fixture};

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
    let screen = screen_at(app, 120, 30);
    for part in parts {
        assert!(screen.contains(part), "{part:?} is not on screen:\n{screen}");
    }
}

/// Ticks until `done`, like the event loop does.
fn wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        assert!(start.elapsed() < Duration::from_secs(30), "timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn app(fixture: &Fixture, mode: Mode) -> App {
    let mut app = App::new(mode, Search::rules);
    app.system.places = Arc::new(fixture.places());
    app.system.trash = fake_trash;
    app.log_folder = Ok(fixture.root.join("logs"));
    app
}

#[test]
fn the_start_screen_has_what_macos_has() {
    let mut app = App::new(Mode::Delete, Search::rules);
    assert_shows(&mut app, &["Garbage files", "Installed apps", "File leftovers", "Docker"]);
    for _ in 0..5 {
        let screen = screen_at(&mut app, 120, 30).to_lowercase();
        for word in ["windows", "registry", "recycle", "administrator", "standard user"] {
            assert!(!screen.contains(word), "{word} in\n{screen}");
        }
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(app.choice, Choice::Docker);

    app.choice = Choice::Files(Search::Garbage);
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, &["▸ /", "free"]);
}

#[test]
fn an_app_is_removed_after_a_question() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, Mode::Delete);
    let path = fixture.app("Mine", "com.vendor.mine");
    let data = fixture.file("me/Lib/Application Support/Mine/data", 10, 1);
    app.open(AppTool::Apps);
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Apps(_))));
    assert_shows(&mut app, &["0 broken", "Other apps", "[ ] Mine", "last use unknown"]);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('i'));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Files(_))));
    assert_shows(&mut app, &["[x] The app itself", "[ ] Data", "Application Support/Mine"]);

    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Char('y'));
    assert!(
        matches!(app.screen, Screen::Apps(AppScreen::Question { .. })),
        "not before it was visible"
    );
    screen_at(&mut app, 80, 9);
    press(&mut app, KeyCode::Char('y'));
    assert!(path.exists(), "nor while it is cut off");
    assert_shows(&mut app, &["Move these to the Trash?", "until you empty the Trash"]);
    press(&mut app, KeyCode::Char('y'));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Trashed { .. })));
    assert_shows(&mut app, &["Moved 2 files and folders to the Trash", "Log: "]);
    assert!(!path.exists() && !data.exists());
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Apps(_))));
    assert_shows(&mut app, &["No apps found"]);
}

#[test]
fn leftovers_without_proof_are_not_selected_unseen() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, Mode::DryRun);
    fixture.file("me/Lib/Caches/com.gone-vendor.app/a", 10, 90);
    fixture.file("me/Lib/Application Support/Mystery/Local Storage/a", 10, 90);
    app.open(AppTool::Leftovers);
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Files(_))));
    assert_shows(&mut app, &["com.gone-vendor.app", "▸ [ ] ? Mystery", "Selected 0"]);
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["Selected 1"]);
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Char(' '));
    assert_shows(&mut app, &["Selected 1", "[ ] Data"]);
    press(&mut app, KeyCode::Char(' '));
    assert_shows(&mut app, &["Selected 2"]);
    for (width, height) in [(1, 1), (20, 5), (300, 80)] {
        screen_at(&mut app, width, height);
    }
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&mut app, &["Dry run"]);
    press(&mut app, KeyCode::Char('y'));
    wait(&mut app, |app| matches!(app.screen, Screen::Apps(AppScreen::Trashed { .. })));
    assert_shows(&mut app, &["Dry run: would move 2 files and folders"]);
}
