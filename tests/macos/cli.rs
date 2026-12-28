//! Runs the program itself.
use std::process::{Command, Output, Stdio};

use crate::common::Fixture;

fn grf(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_grf")).args(args).stdin(Stdio::null()).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn nothing_mentions_windows_or_a_registry() {
    for args in [
        &["--help"][..],
        &["scan", "--help"],
        &["clean", "--help"],
        &["apps", "--help"],
        &["leftovers", "--help"],
        &["docker", "--help"],
        &["apps"],
    ] {
        let output = grf(args);
        let shown = text(&output.stdout) + &text(&output.stderr);
        assert!(!shown.is_empty());
        for word in ["windows", "registry", "recycle", "administrator", "c:"] {
            assert!(!shown.to_lowercase().contains(word), "{word} in {args:?}:\n{shown}");
        }
    }
    assert!(!grf(&["registry"]).status.success(), "no such command, nor folder");
}

#[test]
fn a_scan_reports_as_text_and_json() {
    let fixture = Fixture::new();
    fixture.file("app/Cargo.lock", 1, 90);
    fixture.file("app/target/debug/app", 5000, 90);
    let root = fixture.root.to_str().unwrap();
    let output = grf(&["scan", root]);
    assert!(output.status.success());
    assert!(text(&output.stdout).contains("Unused Rust build output"));

    let json: serde_json::Value =
        serde_json::from_slice(&grf(&["scan", root, "--json"]).stdout).unwrap();
    assert_eq!(json["root"], root);
    assert_eq!((&json["caution"]["files"], &json["caution"]["bytes"]), (&1.into(), &8192.into()));
}

#[test]
fn a_cleanup_needs_an_answer_and_can_be_tried() {
    let fixture = Fixture::new();
    fixture.file("app/Cargo.lock", 1, 90);
    let file = fixture.file("app/target/debug/app", 5000, 90);
    let root = fixture.root.to_str().unwrap();
    let args = ["clean", root, "--level", "caution"];
    let output = grf(&args);
    assert!(!output.status.success() && text(&output.stderr).contains("--yes"));

    let home = Fixture::new();
    std::fs::create_dir_all(home.root.join("Library")).unwrap();
    let run = |extra| {
        let output = Command::new(env!("CARGO_BIN_EXE_grf"))
            .args(args)
            .arg(extra)
            .env("HOME", &home.root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    assert!(run("--dry-run").contains("Dry run: would free 8.00 KB"));
    assert!(file.exists());
    assert!(run("--yes").contains("Freed 8.00 KB"));
    assert!(!file.exists());
    assert_eq!(std::fs::read_dir(home.root.join("Library/Logs/grf")).unwrap().count(), 2);
}

#[test]
fn the_startup_disk_is_listed() {
    assert!(text(&grf(&["drives"]).stdout).starts_with("/  "));
}
