//! Fixtures under `target/tmp`. Nothing outside of them is ever modified.
#![allow(dead_code)] // each test binary uses a different subset

use std::{
    fs,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use grf::{
    platform::api,
    rules::{RuleSet, DAY},
};
use tempfile::TempDir;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub use windows::*;

pub struct Fixture {
    dir: TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new() -> Fixture {
        // The default prefix starts with a dot, which the project rules treat specially.
        let dir = tempfile::Builder::new()
            .prefix("fixture-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        Fixture { dir, root }
    }

    /// Creates a file and its folders, all last touched `age_days` ago.
    pub fn file(&self, path: &str, size: usize, age_days: u64) -> PathBuf {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![b'x'; size]).unwrap();
        age(&path, age_days);
        for folder in path.ancestors().skip(1).take_while(|folder| *folder != self.root) {
            age(folder, age_days);
        }
        path
    }

    /// Rules that treat the fixture as a drive root.
    pub fn rules(&self) -> RuleSet {
        RuleSet::new(&self.root_glob(), api::now(), None)
    }

    /// The same for a search for files that nobody touched for `days`.
    pub fn old_file_rules(&self, days: u64) -> RuleSet {
        RuleSet::old_files(&self.root_glob(), api::now() - days * DAY)
    }

    pub fn root_glob(&self) -> String {
        let root = self.root.to_str().unwrap().trim_start_matches(r"\\?\").replace('\\', "/");
        globset::escape(&root)
    }
}

/// How long ago something was last touched, as a time.
fn time_before(days: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60 + 60)
}
