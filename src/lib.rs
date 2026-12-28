//! `grf`: a fast, safety-first disk cleaner for Windows and macOS.
//!
//! `platform` is the part for the system this is built for: where garbage is, what is off
//! limits, how files are deleted and how apps are managed. Everything else is shared.

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use macos as platform;
#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub use windows as platform;

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("grf only supports Windows and macOS");

pub mod clean;
pub mod cli;
pub mod delete;
pub mod docker;
pub mod drive;
pub mod format;
pub mod headless;
pub mod report;
pub mod rules;
pub mod scan;
pub mod tree;
pub mod tui;
