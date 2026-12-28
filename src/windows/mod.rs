//! Everything about Windows, including the registry.

use std::{env, path::PathBuf};

pub mod api;
pub mod apps;
pub mod cli;
pub mod delete;
pub mod disk;
pub mod files;
pub mod gate;
pub mod in_use;
pub mod leftovers;
pub mod program;
pub mod records;
pub mod registry;
pub mod remove;
pub mod report;
pub mod rules;
pub mod text;
pub mod trash;
pub mod tui;

pub const LINE_END: &str = "\r\n";

/// A folder that exists, and the one for logs below it.
pub fn log_folder() -> Option<(PathBuf, &'static str)> {
    Some((env::var_os("LOCALAPPDATA")?.into(), r"grf\logs"))
}
