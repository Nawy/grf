//! Tests for macOS, against real files and programs.
#![cfg(target_os = "macos")]

#[path = "../common/mod.rs"]
mod common;

mod apps;
mod clean;
mod cli;
mod delete;
mod scan;
mod tui;

/// Not a test, but what [`common::Running`] starts.
#[test]
#[ignore = "only sleeps"]
fn keeps_running() {
    std::thread::sleep(std::time::Duration::from_secs(60));
}
