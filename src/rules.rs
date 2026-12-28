//! What a file is and how risky removing it is. The system says where to look; see the
//! `rules` of each.
//!
//! Most rules name a *zone*: a folder whose whole contents belong to one
//! category. Zones are matched once per folder, so files inside cost nothing
//! extra. Files outside any zone go through a few cheap checks.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use globset::{Glob, GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};

use crate::{
    format,
    platform::rules::{
        is_closed_to_old_files, Special, COLLECTIONS, INSTALLED_APPS, NOT_PERSONAL, TRIFLES,
        WHOLE_FOLDERS, WHOLE_MARKERS,
    },
};

pub use crate::platform::rules::{Category, CATEGORIES};

/// One day in file time units (100 ns).
pub const DAY: u64 = 24 * 60 * 60 * 10_000_000;

const PROJECT_MIN_AGE: u64 = 30 * DAY;
const LARGE_FILE: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RiskLevel {
    /// Rebuilt automatically, nobody will notice.
    Safe,
    /// Can be recreated, at the cost of a download or a slower next start.
    Caution,
    /// May be the only copy, or needed to go back to an older system.
    Review,
}

impl RiskLevel {
    pub const ALL: [RiskLevel; 3] = [RiskLevel::Safe, RiskLevel::Caution, RiskLevel::Review];

    pub fn name(self) -> &'static str {
        match self {
            RiskLevel::Safe => "Safe",
            RiskLevel::Caution => "Caution",
            RiskLevel::Review => "Review",
        }
    }

    pub fn number(self) -> usize {
        self as usize + 1
    }
}

pub struct CategoryInfo {
    pub category: Category,
    pub title: &'static str,
    /// What happens when it is removed, in one short sentence.
    pub hint: &'static str,
    pub level: RiskLevel,
    /// Folder globs relative to the drive root.
    pub(crate) zones: &'static [&'static str],
}

/// The history of the files next to it.
const REPOSITORIES: &[&str] = &[".git", ".svn", ".hg"];

impl Category {
    pub fn info(self) -> &'static CategoryInfo {
        &CATEGORIES[self as usize]
    }

    pub fn level(self) -> RiskLevel {
        self.info().level
    }
}

/// A directory entry reduced to what the rules need. Times are in units of 100 ns, and
/// 0 if unknown.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: OsString,
    pub size: u64,
    pub created: u64,
    pub modified: u64,
}

impl Entry {
    /// Copying keeps the old modified time, so the later of the two counts.
    fn last_touched(&self) -> u64 {
        self.created.max(self.modified)
    }
}

/// How the scanner should treat a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// Everything below belongs to this category.
    Zone(Category),
    /// No rule matches; keep looking inside.
    Plain,
    /// Do not enter.
    Skip,
}

pub struct RuleSet {
    zones: GlobSet,
    /// Category of each glob in `zones`.
    zone_categories: Vec<Category>,
    downloads: GlobMatcher,
    special: Special,
    now: u64,
    /// Not to be touched at the moment.
    busy: Option<Category>,
    old_files: Option<OldFiles>,
}

/// Rules for a search for old files.
pub struct OldFiles {
    /// Files touched at or after this file time are fine.
    since: u64,
    /// The folder that stands for a drive root.
    root: GlobMatcher,
    not_personal: GlobSet,
    collections: GlobSet,
    whole_folders: GlobSet,
    markers: GlobSet,
    trifles: GlobSet,
}

impl RuleSet {
    /// `root` is a glob for the folder that stands for a drive root.
    pub fn new(root: &str, now: u64, busy: Option<Category>) -> RuleSet {
        let glob = |pattern: &str| glob(&format!("{root}/{pattern}"));
        let mut zones = GlobSetBuilder::new();
        let mut zone_categories = Vec::new();
        for info in CATEGORIES {
            for pattern in info.zones {
                zones.add(glob(pattern));
                zone_categories.push(info.category);
            }
        }
        RuleSet {
            zones: zones.build().expect("built-in patterns are valid"),
            zone_categories,
            downloads: glob("Users/*/Downloads").compile_matcher(),
            special: Special::new(glob),
            now,
            busy,
            old_files: None,
        }
    }

    /// Rules to look for files that nobody touched since a file time, and nothing else.
    /// `root` is the same as in [`RuleSet::new`].
    pub fn old_files(root: &str, since: u64) -> RuleSet {
        let set = |patterns: &[&str], prefix: &str| {
            let mut set = GlobSetBuilder::new();
            for pattern in patterns {
                set.add(glob(&format!("{prefix}{pattern}")));
            }
            set.build().expect("built-in patterns are valid")
        };
        let below_root = format!("{root}/");
        let old_files = OldFiles {
            since,
            root: glob(root).compile_matcher(),
            not_personal: set(NOT_PERSONAL, &below_root),
            collections: set(COLLECTIONS, &below_root),
            whole_folders: set(WHOLE_FOLDERS, ""),
            markers: set(WHOLE_MARKERS, ""),
            trifles: set(TRIFLES, ""),
        };
        RuleSet { old_files: Some(old_files), ..RuleSet::new(root, since, None) }
    }

    pub fn as_old_files(&self) -> Option<&OldFiles> {
        self.old_files.as_ref()
    }

    /// Classifies a folder by its path alone. Where zones overlap, the later one counts.
    pub fn folder(&self, path: &Path) -> Folder {
        let path = format::path(path);
        if let Some(folder) = self.special.folder(&path) {
            return folder;
        }
        match self.zones.matches(&*path).last() {
            None => Folder::Plain,
            Some(&index) => match self.zone_categories[index] {
                category if self.busy == Some(category) => Folder::Skip,
                category => Folder::Zone(category),
            },
        }
    }

    /// Classifies the folder a scan starts from, which may lie inside a zone.
    pub fn scan_root(&self, path: &Path) -> Folder {
        path.ancestors()
            .map(|ancestor| self.folder(ancestor))
            .filter(|folder| *folder != Folder::Plain)
            .last()
            .unwrap_or(Folder::Plain)
    }

    /// The folder of the program that a folder inside a zone belongs to, if there is one.
    pub fn program_folder(&self, path: &Path) -> Option<PathBuf> {
        let is_zone = |folder: &Path, kind: fn(Category) -> bool| matches!(self.folder(folder), Folder::Zone(category) if kind(category));
        let top = path.ancestors().find(|folder| {
            is_zone(folder, Category::is_of_one_program)
                || folder
                    .parent()
                    .is_some_and(|parent| is_zone(parent, Category::has_program_folders))
        })?;
        Some(top.to_owned())
    }

    /// Recognizes the rebuildable folder of a project from the files next to it.
    /// The caller still has to make sure that nobody works on the project.
    pub fn project_folder(
        &self,
        project: &Path,
        files: &[Entry],
        folder: &Entry,
    ) -> Option<Category> {
        let (category, lockfiles): (_, &[&str]) = if folder.name == "node_modules" {
            (
                Category::NodeModules,
                &["package-lock.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"],
            )
        } else if folder.name == "target" {
            (Category::RustTarget, &["Cargo.lock"])
        } else {
            return None;
        };
        let restorable = files.iter().any(|file| lockfiles.iter().any(|lock| file.name == *lock));
        (restorable && !belongs_to_installed_app(project)).then_some(category)
    }

    /// Whether an item inside a project shows that someone still works on it.
    pub fn is_project_activity(&self, entry: &Entry) -> bool {
        !self.is_older(entry.last_touched(), PROJECT_MIN_AGE)
    }

    /// Whether an item inside a zone is old enough to be offered.
    pub fn is_ripe(&self, zone: Category, entry: &Entry) -> bool {
        zone.takes(&entry.name)
            && (zone.min_age() == 0 || self.is_older(entry.last_touched(), zone.min_age()))
    }

    pub fn is_downloads(&self, folder: &Path) -> bool {
        self.downloads.is_match(&*format::path(folder))
    }

    /// Classifies a file that is not inside any zone.
    pub fn loose_file(&self, folder: &Path, in_downloads: bool, file: &Entry) -> Option<Category> {
        let is_older = |age| self.is_older(file.last_touched(), age);
        let is_large = || (file.size > LARGE_FILE).then_some(Category::LargeFiles);
        self.special.file(folder, in_downloads, file, is_older).or_else(is_large)
    }

    /// Items from the future (clock changes) never count as old.
    fn is_older(&self, time: u64, age: u64) -> bool {
        self.now.checked_sub(time).is_some_and(|elapsed| elapsed > age)
    }
}

impl OldFiles {
    pub fn since(&self) -> u64 {
        self.since
    }

    /// Whether nobody changed the item or put it here since the date. Items without any
    /// time never count as old.
    pub fn is_old(&self, entry: &Entry) -> bool {
        (1..self.since).contains(&entry.last_touched())
    }

    /// Whether the search has to stay away from a folder or file.
    pub fn is_off_limits(&self, path: &Path) -> bool {
        is_closed_to_old_files(path) || self.not_personal.is_match(&*format::path(path))
    }

    /// Whether an old file is only worth listing as part of an old folder.
    pub fn is_trifle(&self, name: &OsStr) -> bool {
        self.trifles.is_match(name)
    }

    pub fn is_drive_root(&self, folder: &Path) -> bool {
        self.root.is_match(format::path(folder).trim_end_matches(['\\', '/']))
    }

    /// Whether a folder is a project, a repository or a program, given what is in it.
    /// Its old files are needed as long as anyone uses the rest.
    pub fn is_whole<'a>(&self, folder: &Path, mut items: impl Iterator<Item = &'a Entry>) -> bool {
        let is_collection =
            || self.is_drive_root(folder) || self.collections.is_match(&*format::path(folder));
        let is_whole_name = |name| self.whole_folders.is_match(name) || is_repository(name);
        folder.file_name().is_some_and(is_whole_name)
            || (items.any(|item| self.markers.is_match(&item.name)) && !is_collection())
    }
}

/// Whether a folder holds the history of the files next to it. On its own it must never
/// be offered, whatever its age.
pub fn is_repository(name: &OsStr) -> bool {
    REPOSITORIES.iter().any(|repository| name == *repository)
}

fn glob(pattern: &str) -> Glob {
    GlobBuilder::new(pattern)
        .case_insensitive(true)
        .literal_separator(true)
        // For a root such as `{,/Volumes/*}`.
        .empty_alternates(true)
        .build()
        .expect("built-in patterns are valid")
}

/// Whether a folder is part of an app rather than a project of the user.
/// A package inside `node_modules` is part of the project around it.
fn belongs_to_installed_app(project: &Path) -> bool {
    project.iter().any(|part| {
        INSTALLED_APPS.iter().chain(&["node_modules"]).any(|name| part.eq_ignore_ascii_case(name))
            || part.as_encoded_bytes().starts_with(b".")
    })
}
