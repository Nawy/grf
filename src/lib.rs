//! `grf`: a fast, safety-first disk cleaner for Windows.

#[cfg(not(windows))]
compile_error!("grf only supports Windows");

pub mod apps;
pub mod clean;
pub mod cli;
pub mod delete;
pub mod docker;
pub mod files;
pub mod format;
pub mod gate;
pub mod headless;
pub mod leftovers;
pub mod program;
pub mod records;
pub mod remove;
pub mod report;
pub mod rules;
pub mod scan;
pub mod trash;
pub mod tree;
pub mod tui;
pub mod win;
