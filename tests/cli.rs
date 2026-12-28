mod common;

use std::{
    path::Path,
    process::{Command, Output, Stdio},
};

use common::Fixture;

fn grf(args: &[&str]) -> Output {
    // Logs of the binary under test stay inside the target folder too.
    let app_data = Path::new(env!("CARGO_TARGET_TMPDIR")).join("local-app-data");
    std::fs::create_dir_all(&app_data).unwrap();
    Command::new(env!("CARGO_BIN_EXE_grf"))
        .args(args)
        .env("LOCALAPPDATA", app_data)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout).unwrap()
}

/// A project idle for 90 days with 300 bytes in `node_modules`.
fn idle_project() -> Fixture {
    let fixture = Fixture::new();
    fixture.file(r"app\package-lock.json", 10, 90);
    fixture.file(r"app\node_modules\a\index.js", 100, 90);
    fixture.file(r"app\node_modules\b\index.js", 200, 90);
    fixture
}

#[test]
fn scan_reports_levels_and_categories() {
    let fixture = idle_project();
    let output = grf(&["scan", fixture.root.to_str().unwrap()]);
    assert!(output.status.success());
    let text = stdout(&output);
    let line = |start: &str| text.lines().find(|line| line.trim().starts_with(start)).unwrap();
    assert!(line("Caution").contains("300 B"), "{text}");
    assert!(line("Unused node_modules").contains("2 files"), "{text}");
    assert!(line("Safe").contains("0 B"), "{text}");
    assert!(!text.contains('\x1b'), "no colors when piped");
    assert!(output.stderr.is_empty(), "no progress when piped");
}

#[test]
fn scan_json_is_one_document() {
    let fixture = idle_project();
    let output = grf(&["scan", "--json", fixture.root.to_str().unwrap()]);
    let document: serde_json::Value = serde_json::from_str(stdout(&output)).unwrap();
    assert_eq!(document["caution"]["bytes"], 300);
    assert_eq!(document["files_scanned"], 3);
}

#[test]
fn missing_target_is_a_clear_error() {
    let output = grf(&["scan", r"C:\no\such\folder"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(r"cannot open C:\no\such\folder"), "{error}");
}

#[test]
fn clean_removes_only_up_to_the_chosen_level() {
    let fixture = idle_project();
    let root = fixture.root.to_str().unwrap();
    let modules = fixture.root.join(r"app\node_modules");

    let output = grf(&["clean", root, "--yes"]);
    assert!(stdout(&output).contains("Nothing to clean"));
    assert!(modules.exists(), "caution items need --level caution");

    let output = grf(&["clean", root, "--level", "caution", "--dry-run"]);
    assert!(stdout(&output).contains("would free 300 B by removing 2 files"));
    assert!(modules.exists());

    let output = grf(&["clean", root, "--level", "caution", "--yes"]);
    assert!(output.status.success());
    assert!(stdout(&output).contains("Freed 300 B by removing 2 files"));
    assert!(stdout(&output).contains("Log: "));
    assert!(!modules.exists());
    assert!(fixture.root.join(r"app\package-lock.json").exists());
}

#[test]
fn clean_refuses_when_it_cannot_ask() {
    let fixture = idle_project();
    let output = grf(&["clean", fixture.root.to_str().unwrap(), "--level", "caution"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("--yes"));
    assert!(fixture.root.join(r"app\node_modules").exists());
}

#[test]
fn clean_does_not_offer_the_review_level() {
    let output = grf(&["clean", "--level", "review", "--yes", r"C:\no\such\folder"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn interactive_mode_explains_itself_without_a_terminal() {
    let output = grf(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("grf scan"));
}

#[test]
fn lists_can_be_printed_without_a_terminal() {
    // Read-only, so the real registry will do. Every PC has at least one app.
    let output = grf(&["apps", "--list"]);
    assert!(output.status.success());
    assert!(stdout(&output).contains("Working ("), "{}", stdout(&output));
    assert!(grf(&["registry", "--list"]).status.success());
    let output = grf(&["apps"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("--list"));
}
