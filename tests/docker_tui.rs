//! Drives the screens for Docker with key presses, against a stand-in for Docker.
mod common;
#[path = "../crates/docker/tests/server/mod.rs"]
mod server;

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use common::Fixture;
use grf::{
    delete::Mode,
    docker::Error,
    tui::{draw, App, Choice, DockerScreen, Screen, Search},
};
use ratatui::{
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    Terminal,
};
use server::Server;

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
        thread::sleep(Duration::from_millis(1));
    }
}

/// The app with the list open.
fn open(server: Server, fixture: &Fixture, mode: Mode) -> (Arc<Server>, App) {
    let server = Arc::new(server);
    let shared = server.clone();
    let mut app = App::new(mode, Search::rules);
    app.log_folder = Ok(fixture.root.join("logs"));
    app.docker = Arc::new(move || shared.connect());
    app.choice = Choice::Docker;
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, &["Asking Docker"]);
    wait_for_list(&mut app);
    (server, app)
}

fn wait_for_list(app: &mut App) {
    wait(app, |app| matches!(app.screen, Screen::Docker(DockerScreen::List(_))));
}

fn wait_for_result(app: &mut App) {
    wait(app, |app| matches!(app.screen, Screen::Docker(DockerScreen::Removed(_))));
}

#[test]
fn safe_items_are_selected_and_removed_after_a_question() {
    let fixture = Fixture::new();
    let (server, mut app) = open(Server::start(), &fixture, Mode::Delete);
    assert_shows(
        &mut app,
        &[
            "Docker 28.4.0  5.16 KB that nothing uses",
            "▾ [x] Untagged images (1)",
            "[x] aaaaaaaaaaaa",
            "[ ] Build cache",
            "[ ] node:20",
            "also node:lts",
            "Selected 300 B in 1 item",
        ],
    );
    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Char('y'));
    assert!(server.changes().is_empty(), "not before the question was visible");
    screen_at(&mut app, 110, 8);
    press(&mut app, KeyCode::Char('y'));
    assert_shows(&mut app, &["Remove 300 B from Docker?", "1  Untagged images", "for good"]);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('d'));
    screen_at(&mut app, 110, 30);
    press(&mut app, KeyCode::Char('y'));
    wait_for_result(&mut app);
    assert_shows(&mut app, &["Removed 1 item, about 300 B", "Docker Desktop", "Log: "]);
    assert_eq!(server.changes().len(), 1);
    press(&mut app, KeyCode::Enter);
    wait_for_list(&mut app);
    assert!(!screen_at(&mut app, 110, 30).contains("Untagged"));
}

#[test]
fn containers_and_volumes_need_the_word() {
    let fixture = Fixture::new();
    let (server, mut app) = open(Server::start(), &fixture, Mode::Delete);
    press(&mut app, KeyCode::Char('a'));
    assert_shows(&mut app, &["Selected 5.16 KB in 6 items", "[x] shop_data"]);
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&mut app, &["only copy", "Type CONFIRM"]);
    for code in [KeyCode::Char('y'), KeyCode::Enter, KeyCode::Backspace, KeyCode::Enter] {
        press(&mut app, code);
        let is_asking = matches!(app.screen, Screen::Docker(DockerScreen::Question(_)));
        assert!(is_asking, "{code:?} is not an answer");
    }
    assert!(server.changes().is_empty());
    "CONFIRM".chars().for_each(|char| press(&mut app, KeyCode::Char(char)));
    press(&mut app, KeyCode::Enter);
    wait_for_result(&mut app);
    assert_shows(&mut app, &["Removed 6 items"]);
    press(&mut app, KeyCode::Enter);
    wait_for_list(&mut app);
    assert_shows(&mut app, &["Docker keeps nothing without need", "Selected 0 B"]);
}

#[test]
fn leaving_while_something_is_removed_only_stops_the_run() {
    let fixture = Fixture::new();
    for (code, modifiers) in [
        (KeyCode::Char('q'), KeyModifiers::NONE),
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        let (_server, mut app) = open(Server::start(), &fixture, Mode::Delete);
        press(&mut app, KeyCode::Char('d'));
        screen_at(&mut app, 110, 30);
        press(&mut app, KeyCode::Char('y'));
        app.key(KeyEvent::new(code, modifiers));
        assert!(!app.quit);
        assert_shows(&mut app, &["Stopping after the current item", "do not wait"]);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.quit);
        app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.quit, "Docker may hang");
        wait_for_result(&mut app);
    }
}

#[test]
fn a_dry_run_keeps_everything() {
    let fixture = Fixture::new();
    let (server, mut app) = open(Server::start(), &fixture, Mode::DryRun);
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&mut app, &["Dry run: every item"]);
    press(&mut app, KeyCode::Char('y'));
    wait_for_result(&mut app);
    assert_shows(&mut app, &["Dry run: would remove 1 item"]);
    assert!(server.changes().is_empty());
}

#[test]
fn without_docker_the_start_screen_says_so_and_enter_tries_again() {
    let mut app = App::new(Mode::Delete, Search::rules);
    app.docker = Arc::new(|| Err(Error::NotRunning));
    app.find_in_docker();
    wait(&mut app, |app| matches!(app.screen, Screen::Start(_)));
    assert_shows(&mut app, &["▸ Docker", "Docker is not running on this computer"]);

    // Too long for one line.
    app.docker = Arc::new(|| Err(Error::NotLocal("tcp://build-server.example.com:2376".into())));
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Start(_)));
    let screen = screen_at(&mut app, 80, 24);
    assert!(screen.contains("tcp://build-server") && screen.contains("DOCKER_HOST"), "{screen}");

    let server = Server::start();
    app.docker = Arc::new(move || server.connect());
    press(&mut app, KeyCode::Enter);
    wait_for_list(&mut app);
}

#[test]
fn tiny_windows_are_fine() {
    let fixture = Fixture::new();
    let (_server, mut app) = open(Server::start(), &fixture, Mode::Delete);
    for (width, height) in [(1, 1), (5, 3), (20, 5), (300, 80)] {
        screen_at(&mut app, width, height);
        press(&mut app, KeyCode::Char('d'));
        screen_at(&mut app, width, height);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Down);
    }
}
