//! Drives the interface with key presses and looks at the rendered text.

use std::{
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

use crate::common::Fixture;
use grf::windows::api;
use grf::{
    delete::Mode,
    rules::{RuleSet, DAY},
    tui::{draw, App, Choice, Screen, Search},
};
use ratatui::{
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    style::Color,
    Terminal,
};

fn app(mode: Mode) -> App {
    App::new(mode, Search::rules)
}

fn screen_at(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(frame, app)).unwrap();
    terminal.backend().to_string()
}

fn screen(app: &mut App) -> String {
    screen_at(app, 100, 30)
}

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[track_caller]
fn assert_shows(screen: &str, parts: &[&str]) {
    for part in parts {
        assert!(screen.contains(part), "{part:?} is not on screen:\n{screen}");
    }
}

/// Ticks until `done`, like the event loop does.
fn wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn start_offers_garbage_and_old_files_with_a_year() {
    let mut app = app(Mode::Delete);
    let year = api::current_year();
    assert_shows(&screen(&mut app), &["▸ Garbage files", "Old files", "Safe items"]);
    press(&mut app, KeyCode::Left);
    assert_eq!(app.year, year, "the year only matters for old files");
    press(&mut app, KeyCode::Down);
    let text = format!("‹ January {year} ›");
    assert_shows(&screen(&mut app), &["▸ Old files", &text, &format!("Files from {year} on")]);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.year, year, "not beyond this year");
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Left);
    assert_eq!(app.year, year - 2);

    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen, Screen::Pick(_)));
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Start(_)));
    assert_eq!(
        (app.choice, app.year),
        (Choice::Files(Search::OldFiles), year - 2),
        "the choice is kept"
    );
}

#[test]
fn a_target_skips_the_drive_list_and_the_year_filters() {
    // Fixtures lie inside this project, so the real rules would refuse them.
    fn rules(_: Search, year: u16) -> RuleSet {
        RuleSet::old_files("?:/**/fixture-*", api::year_start(year))
    }
    let fixture = Fixture::new();
    fixture.file("ancient.txt", 10, 2000);
    fixture.file("older.txt", 10, 400);
    fixture.file("new.txt", 10, 0);
    let mut app = App::new(Mode::Delete, rules);
    app.target = Some(fixture.root.clone());
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));
    assert_shows(&screen(&mut app), &["ancient.txt", "older.txt", "2 files"]);

    app.screen = Screen::Start(Default::default());
    for _ in 0..3 {
        press(&mut app, KeyCode::Left);
    }
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));
    let text = screen(&mut app);
    assert!(text.contains("ancient.txt") && !text.contains("older.txt"), "{text}");

    app.screen = Screen::Start(Default::default());
    for _ in 0..100 {
        press(&mut app, KeyCode::Left);
    }
    assert_eq!(app.year, 1990);
    app.target = Some(r"\\?\C:\Windows".into());
    press(&mut app, KeyCode::Enter);
    assert_shows(&screen(&mut app), &["What should grf look for?", "is protected"]);
}

#[test]
fn picker_lists_drives_and_keeps_the_cursor_inside() {
    let mut app = app(Mode::DryRun);
    press(&mut app, KeyCode::Enter);
    let system = std::env::var("SystemDrive").unwrap();
    assert_shows(&screen(&mut app), &["Which drive", &format!("▸ {system}"), "free", "DRY RUN"]);
    for code in [KeyCode::Up, KeyCode::Down] {
        for _ in 0..30 {
            press(&mut app, code);
        }
        assert_shows(&screen(&mut app), &["▸"]);
    }
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}

#[test]
fn scanning_shows_live_figures_and_ends_in_the_review() {
    let fixture = Fixture::new();
    fixture.file(r"Users\Dev\AppData\Local\Temp\a.tmp", 2048, 5);
    let mut app = app(Mode::Delete);
    app.scan_with(fixture.root.clone(), fixture.rules()).unwrap();
    assert_shows(
        &screen(&mut app),
        &[
            "Scanning",
            "Level 1 · Safe",
            "Level 2 · Caution",
            "Level 3 · Review",
            "Files/s",
            "Elapsed",
            "Skipped",
        ],
    );
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));
}

/// A review of two temp files, an idle project and a disk image.
fn review() -> (Fixture, App) {
    let fixture = Fixture::new();
    fixture.file(r"Users\Dev\AppData\Local\Temp\big.tmp", 3072, 5);
    fixture.file(r"Users\Dev\AppData\Local\Temp\small.tmp", 1024, 5);
    fixture.file(r"code\app\yarn.lock", 1, 90);
    fixture.file(r"code\app\node_modules\dep\index.js", 2048, 90);
    fixture.file(r"Users\Dev\Downloads\linux.iso", 5120, 5);
    let mut app = app(Mode::Delete);
    app.scan_with(fixture.root.clone(), fixture.rules()).unwrap();
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));
    (fixture, app)
}

#[test]
fn review_starts_with_safe_items_selected() {
    let (_fixture, mut app) = review();
    assert_shows(
        &screen(&mut app),
        &[
            "▸ [x] Temporary files",
            "▸ [ ] Unused node_modules",
            "▸ [ ] Installers in Downloads",
            "All 11.00 KB",
            "L1 Safe 4.00 KB",
            "Selected 4.00 KB in 2 files",
        ],
    );
}

#[test]
fn folding_and_partial_selection() {
    let (_fixture, mut app) = review();
    press(&mut app, KeyCode::Right); // unfold the category
    press(&mut app, KeyCode::Right); // go to its folder
    press(&mut app, KeyCode::Enter); // unfold that
    assert_shows(&screen(&mut app), &[r"AppData\Local\Temp", "[x] big.tmp", "[x] small.tmp"]);

    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char(' '));
    let text = screen(&mut app);
    assert_shows(
        &text,
        &["[ ] big.tmp", "[x] small.tmp", "▾ [-] Temporary files", "Selected 1.00 KB"],
    );

    press(&mut app, KeyCode::Left); // to the folder
    press(&mut app, KeyCode::Char(' ')); // partial becomes full
    assert_shows(&screen(&mut app), &["[x] big.tmp", "Selected 4.00 KB"]);
    press(&mut app, KeyCode::Left); // fold it
    assert!(!screen(&mut app).contains("big.tmp"));
}

#[test]
fn tabs_filter_by_level() {
    let (_fixture, mut app) = review();
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    let text = screen(&mut app);
    assert_shows(&text, &["Unused node_modules"]);
    assert!(!text.contains("Temporary files"));

    press(&mut app, KeyCode::Char('a'));
    assert_shows(&screen(&mut app), &["[x] Unused node_modules", "Selected 6.00 KB in 3 files"]);
    press(&mut app, KeyCode::BackTab);
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::BackTab);
    assert_shows(&screen(&mut app), &["[ ] Temporary files", "Selected 2.00 KB in 1 file"]);
}

#[test]
fn the_cursor_stays_visible_when_scrolling() {
    let fixture = Fixture::new();
    for index in 0..60 {
        fixture.file(&format!(r"Users\Dev\Downloads\{index:02}.iso"), 100 - index, 5);
    }
    let mut app = app(Mode::Delete);
    app.scan_with(fixture.root.clone(), fixture.rules()).unwrap();
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));
    for code in [KeyCode::Right, KeyCode::Right, KeyCode::Right, KeyCode::End] {
        press(&mut app, code);
    }
    let text = screen(&mut app);
    assert!(text.contains("59.iso") && !text.contains("00.iso"));
    press(&mut app, KeyCode::PageUp);
    press(&mut app, KeyCode::PageUp);
    press(&mut app, KeyCode::PageUp);
    assert_shows(&screen(&mut app), &["Installers in Downloads"]);
}

#[test]
fn escape_leaves_the_scan() {
    let fixture = Fixture::new();
    let mut app = app(Mode::Delete);
    app.scan_with(fixture.root.clone(), fixture.rules()).unwrap();
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Start(_)));
}

#[test]
fn tiny_windows_do_not_panic() {
    let fixture = Fixture::new();
    let mut app = app(Mode::Delete);
    let sizes = [(1, 1), (5, 3), (20, 5), (300, 80)];
    for (width, height) in sizes {
        screen_at(&mut app, width, height);
    }
    app.scan_with(fixture.root.clone(), fixture.rules()).unwrap();
    for (width, height) in sizes {
        screen_at(&mut app, width, height);
    }
    let (_fixture, mut app) = review();
    for (width, height) in sizes {
        screen_at(&mut app, width, height);
        press(&mut app, KeyCode::Right);
    }
}

fn type_word(app: &mut App, word: &str) {
    for char in word.chars() {
        press(app, KeyCode::Char(char));
    }
}

/// Keeps logs of a test inside its fixture.
fn with_log_folder(fixture: &Fixture, app: &mut App) {
    app.log_folder = Ok(fixture.root.join("logs"));
}

#[test]
fn cleaning_safe_items_takes_one_confirmation() {
    let (fixture, mut app) = review();
    with_log_folder(&fixture, &mut app);
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&screen(&mut app), &["Remove 4.00 KB?", "2 files", "permanently"]);

    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Review(_)));
    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Char('y'));
    assert!(matches!(app.screen, Screen::Confirm(_)), "not before it was visible");
    screen_at(&mut app, 80, 9);
    press(&mut app, KeyCode::Char('y'));
    assert!(matches!(app.screen, Screen::Confirm(_)), "nor while it is cut off");
    screen_at(&mut app, 80, 24);
    app.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen, Screen::Confirm(_)), "only y confirms");
    press(&mut app, KeyCode::Char('y'));
    wait(&mut app, |app| matches!(app.screen, Screen::Done(_)));

    assert_shows(&screen(&mut app), &["Freed 4.00 KB by removing 2 files", "Log: "]);
    assert!(!fixture.root.join(r"Users\Dev\AppData\Local\Temp\big.tmp").exists());
    assert!(fixture.root.join(r"Users\Dev\Downloads\linux.iso").exists());
    assert!(fixture.root.join(r"code\app\node_modules").exists());
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen, Screen::Start(_)));
}

#[test]
fn review_items_need_the_typed_word() {
    let (fixture, mut app) = review();
    with_log_folder(&fixture, &mut app);
    press(&mut app, KeyCode::BackTab);
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&screen(&mut app), &["Type CONFIRM to continue"]);
    for attempt in ["y", "confirm"] {
        type_word(&mut app, attempt);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen, Screen::Confirm(_)), "{attempt}");
        for _ in attempt.chars() {
            press(&mut app, KeyCode::Backspace);
        }
    }
    type_word(&mut app, "CONFIRM");
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Done(_)));
    assert!(!fixture.root.join(r"Users\Dev\Downloads\linux.iso").exists());
}

#[test]
fn dry_run_goes_through_all_screens_but_keeps_files() {
    let (fixture, mut app) = review();
    with_log_folder(&fixture, &mut app);
    app.mode = Mode::DryRun;
    press(&mut app, KeyCode::Char('d'));
    screen(&mut app);
    press(&mut app, KeyCode::Char('y'));
    wait(&mut app, |app| matches!(app.screen, Screen::Done(_)));
    assert_shows(&screen(&mut app), &["would free 4.00 KB"]);
    assert!(fixture.root.join(r"Users\Dev\AppData\Local\Temp\big.tmp").exists());
}

#[test]
fn nothing_is_removed_without_a_log() {
    let (fixture, mut app) = review();
    app.log_folder = Ok(fixture.file("not-a-folder", 1, 0));
    press(&mut app, KeyCode::Char('d'));
    screen(&mut app);
    press(&mut app, KeyCode::Char('y'));
    assert_shows(&screen(&mut app), &["cannot create a log"]);
    assert!(fixture.root.join(r"Users\Dev\AppData\Local\Temp\big.tmp").exists());
}

#[test]
fn an_empty_selection_cannot_be_cleaned() {
    let (_fixture, mut app) = review();
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Char('d'));
    assert!(matches!(app.screen, Screen::Review(_)));
}

#[test]
fn stopping_a_cleanup_keeps_the_interface_open() {
    for key in [
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        let (fixture, mut app) = review();
        with_log_folder(&fixture, &mut app);
        press(&mut app, KeyCode::Char('d'));
        screen(&mut app);
        press(&mut app, KeyCode::Char('y'));
        app.key(key);
        assert!(!app.quit);
        let Screen::Cleaning(cleaning) = &app.screen else { panic!("not cleaning") };
        assert!(cleaning.progress.cancel.load(Relaxed));
        assert_shows(&screen(&mut app), &["Stopping"]);
        wait(&mut app, |app| matches!(app.screen, Screen::Done(_)));
    }
}

#[test]
fn missing_administrator_rights_are_announced() {
    let fixture = Fixture::new();
    fixture.file(r"Windows\Temp\a.tmp", 1024, 5);
    let mut app = app(Mode::Delete);
    app.scan_with(fixture.root.clone(), fixture.rules()).unwrap();
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));
    press(&mut app, KeyCode::Char('d'));
    app.elevated = false;
    assert_shows(&screen(&mut app), &["1 file (1.00 KB) may be kept", "administrator rights"]);
    app.elevated = true;
    assert!(!screen(&mut app).contains("administrator rights"));
}

#[test]
fn old_files_are_listed_oldest_first_and_fade_from_red_to_gray() {
    let fixture = Fixture::new();
    fixture.file("ancient.txt", 1024, 2000);
    fixture.file("middle.txt", 1024, 1000);
    fixture.file("recent.txt", 1024, 101);
    fixture.file("new.txt", 1024, 1);
    fixture.file(r"live\Cargo.toml", 10, 500);
    fixture.file(r"live\main.rs", 10, 1);
    let mut app = app(Mode::Delete);
    with_log_folder(&fixture, &mut app);
    app.scan_with(fixture.root.clone(), fixture.old_file_rules(100)).unwrap();
    assert_shows(&screen(&mut app), &["Scanning", "Not touched since"]);
    wait(&mut app, |app| matches!(app.screen, Screen::Review(_)));

    let mut terminal = Terminal::new(TestBackend::new(140, 30)).unwrap();
    terminal.draw(|frame| draw(frame, &mut app)).unwrap();
    let buffer = terminal.backend().buffer();
    let line = |y: u16| (0..140).map(|x| buffer[(x, y)].symbol()).collect::<String>();
    let find = |name: &str| (0..30).find(|&y| line(y).contains(name));
    let rows = ["ancient.txt", "middle.txt", "recent.txt"].map(|name| find(name).unwrap());
    assert!(rows.is_sorted());
    assert_eq!(find("new.txt"), None);
    // The last column of the date.
    let red = |y: u16| match buffer[(137, y)].fg {
        Color::Rgb(red, green, _) => i32::from(red) - i32::from(green),
        other => panic!("{other:?}"),
    };
    let [ancient, middle, recent] = rows.map(red);
    assert_eq!(ancient, 180);
    assert!(ancient > middle && middle > recent && (0..5).contains(&recent));

    let date = api::date(api::now() - 2000 * DAY);
    assert_shows(&line(rows[0]), &["[ ]", &date, "1.00 KB"]);
    assert_shows(&screen(&mut app), &["1 file in active projects", "Selected 0 B"]);

    press(&mut app, KeyCode::Tab); // no levels here
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Char('d'));
    assert_shows(&screen(&mut app), &["Remove 1.00 KB?", "Type CONFIRM"]);
    type_word(&mut app, "CONFIRM");
    press(&mut app, KeyCode::Enter);
    wait(&mut app, |app| matches!(app.screen, Screen::Done(_)));
    assert!(!fixture.root.join("ancient.txt").exists());
    assert!(fixture.root.join("middle.txt").exists());
}
