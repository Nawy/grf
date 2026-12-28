//! Deletes exactly what was scanned, or nothing. How differs from system to system.

use std::io;

pub use crate::platform::delete::{empty_folder, file, link};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Delete,
    /// Runs every check, including access and locks, but leaves the item alone.
    DryRun,
}

/// Why an item was left alone.
#[derive(Debug)]
pub enum Refusal {
    Protected,
    InUse,
    AccessDenied,
    /// Already gone.
    Missing,
    /// A program is using other files in the same folder.
    ProgramRunning,
    /// Something that needs the whole category is running, as the text says.
    Busy(&'static str),
    /// Size, time or type differ from what the scan saw.
    Changed,
    /// The path now leads somewhere else.
    Redirected,
    NotEmpty,
    Other(io::Error),
}

impl Refusal {
    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::Protected => "protected",
            Refusal::InUse => "in use",
            Refusal::AccessDenied => "access denied",
            Refusal::Missing => "already gone",
            Refusal::ProgramRunning => "used by a running program",
            Refusal::Busy(why) => why,
            Refusal::Changed => "changed since the scan",
            Refusal::Redirected => "path leads elsewhere now",
            Refusal::NotEmpty => "not empty",
            Refusal::Other(_) => "other error",
        }
    }
}

/// The names (hard links) that share one file.
#[derive(Debug, Clone, Copy)]
pub struct Links {
    pub count: u32,
    /// The same for all links of a file, unique within a drive.
    pub file_id: u64,
}
