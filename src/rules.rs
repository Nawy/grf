//! What a file is and how risky removing it is.
//!
//! Most rules name a *zone*: a folder whose whole contents belong to one
//! category. Zones are matched once per folder, so files inside cost nothing
//! extra. Files outside any zone go through a few cheap checks.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use globset::{Glob, GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};

use crate::{format, gate, win};

/// One day in Windows file time units (100 ns).
pub const DAY: u64 = 24 * 60 * 60 * 10_000_000;

const TEMP_MIN_AGE: u64 = DAY;
const PROJECT_MIN_AGE: u64 = 30 * DAY;
const INSTALLER_MIN_AGE: u64 = 60 * DAY;
const LARGE_FILE: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RiskLevel {
    /// Rebuilt automatically, nobody will notice.
    Safe,
    /// Can be recreated, at the cost of a download or a slower next start.
    Caution,
    /// May be the only copy, or needed to roll back Windows.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    UserTemp,
    WindowsTemp,
    UpdateDownloads,
    BrowserCache,
    CrashDumps,
    PackageCache,
    NodeModules,
    RustTarget,
    ErrorReports,
    DeliveryOptimization,
    ShaderCache,
    PreviousWindows,
    PatchCache,
    OldInstallers,
    OtherDumps,
    LargeFiles,
    /// Only found by a search for old files, which finds nothing else.
    OldFiles,
}

pub struct CategoryInfo {
    pub category: Category,
    pub title: &'static str,
    /// What happens when it is removed, in one short sentence.
    pub hint: &'static str,
    pub level: RiskLevel,
    /// Folder globs relative to the drive root.
    zones: &'static [&'static str],
}

/// In [`Category`] order, which is also display order.
pub const CATEGORIES: &[CategoryInfo] = &[
    CategoryInfo {
        category: Category::UserTemp,
        title: "Temporary files",
        hint: "Left behind by programs; untouched for a day or more",
        level: RiskLevel::Safe,
        zones: &["Users/*/AppData/Local/Temp"],
    },
    CategoryInfo {
        category: Category::WindowsTemp,
        title: "Windows temporary files",
        hint: "Left behind by Windows and installers; untouched for a day or more",
        level: RiskLevel::Safe,
        zones: &["Windows/Temp"],
    },
    CategoryInfo {
        category: Category::UpdateDownloads,
        title: "Windows Update downloads",
        hint: "Already installed; Windows downloads again if needed",
        level: RiskLevel::Safe,
        zones: &["Windows/SoftwareDistribution/Download"],
    },
    CategoryInfo {
        category: Category::BrowserCache,
        title: "Browser caches",
        hint: "Pages load a little slower the first time",
        level: RiskLevel::Safe,
        zones: &[
            "Users/*/AppData/Local/{Google/Chrome,Microsoft/Edge,BraveSoftware/Brave-Browser,Vivaldi,Chromium}/User Data/*/{Cache/Cache_Data,Code Cache,GPUCache}",
            "Users/*/AppData/Local/Opera Software/*/Cache/Cache_Data",
            "Users/*/AppData/Local/Opera Software/*/*/Cache/Cache_Data",
            "Users/*/AppData/Local/Mozilla/Firefox/Profiles/*/cache2",
        ],
    },
    CategoryInfo {
        category: Category::CrashDumps,
        title: "Crash dumps",
        hint: "Only useful for debugging a crash",
        level: RiskLevel::Safe,
        zones: &[
            "Users/*/AppData/Local/CrashDumps",
            "Windows/Minidump",
            "Windows/LiveKernelReports",
        ],
    },
    CategoryInfo {
        category: Category::PackageCache,
        title: "Package manager caches",
        hint: "Packages are downloaded again on the next build",
        level: RiskLevel::Caution,
        zones: &[
            "Users/*/.cargo/registry/{cache,src}",
            "Users/*/AppData/Local/npm-cache",
            "Users/*/AppData/Local/Yarn/Cache",
            "Users/*/AppData/Local/pnpm/store",
            "Users/*/AppData/Local/pip/cache",
            "Users/*/AppData/Local/NuGet/v3-cache",
            "Users/*/AppData/Local/go-build",
            "Users/*/.gradle/caches",
        ],
    },
    CategoryInfo {
        category: Category::NodeModules,
        title: "Unused node_modules",
        hint: "Project idle for 30 days; restore with your package manager",
        level: RiskLevel::Caution,
        zones: &[],
    },
    CategoryInfo {
        category: Category::RustTarget,
        title: "Unused Rust build output",
        hint: "Project idle for 30 days; rebuilt by cargo",
        level: RiskLevel::Caution,
        zones: &[],
    },
    CategoryInfo {
        category: Category::ErrorReports,
        title: "Windows error reports",
        hint: "Removes the history of past crashes",
        level: RiskLevel::Caution,
        zones: &[
            "ProgramData/Microsoft/Windows/WER",
            "Users/*/AppData/Local/Microsoft/Windows/WER",
        ],
    },
    CategoryInfo {
        category: Category::DeliveryOptimization,
        title: "Delivery Optimization cache",
        hint: "Update files kept to share with other PCs",
        level: RiskLevel::Caution,
        zones: &[
            "Windows/SoftwareDistribution/DeliveryOptimization",
            "Windows/ServiceProfiles/NetworkService/AppData/Local/Microsoft/Windows/DeliveryOptimization/Cache",
        ],
    },
    CategoryInfo {
        category: Category::ShaderCache,
        title: "Graphics shader caches",
        hint: "Games and apps start slower once",
        level: RiskLevel::Caution,
        zones: &[
            "Users/*/AppData/Local/D3DSCache",
            "Users/*/AppData/Local/NVIDIA/{DXCache,GLCache}",
            "Users/*/AppData/Local/AMD/{DxCache,DxcCache,GLCache,VkCache}",
        ],
    },
    CategoryInfo {
        category: Category::PreviousWindows,
        title: "Previous Windows installation",
        hint: "You can no longer go back to the previous version",
        level: RiskLevel::Review,
        zones: &["Windows.old", "Windows.old.[0-9][0-9][0-9]"],
    },
    CategoryInfo {
        category: Category::PatchCache,
        title: "Installer patch cache",
        hint: "Uninstalling some updates may ask for the original installer",
        level: RiskLevel::Review,
        zones: &["Windows/Installer/$PatchCache$"],
    },
    CategoryInfo {
        category: Category::OldInstallers,
        title: "Installers in Downloads",
        hint: "Disk images, and programs older than 60 days",
        level: RiskLevel::Review,
        zones: &[],
    },
    CategoryInfo {
        category: Category::OtherDumps,
        title: "Other dump files",
        hint: "Crash dumps, but some databases export to .dmp too",
        level: RiskLevel::Review,
        zones: &[],
    },
    CategoryInfo {
        category: Category::LargeFiles,
        title: "Large files",
        hint: "Over 1 GB; may be videos, virtual machines or games you need",
        level: RiskLevel::Review,
        zones: &[],
    },
    CategoryInfo {
        category: Category::OldFiles,
        title: "Old files",
        hint: "Neither changed nor added since the date you chose",
        level: RiskLevel::Review,
        zones: &[],
    },
];

/// Folders and files that belong to Windows or hold the settings of programs, relative
/// to the drive root. They may be old and still needed.
const NOT_PERSONAL: &[&str] = &[
    // Antivirus vaults and Windows' own working folders.
    "$*",
    // Backups keep old versions on purpose.
    "FileHistory",
    "WindowsImageBackup",
    // Stores of tools that were moved out of the user folder.
    ".*",
    "go/pkg",
    "ProgramData",
    "Windows.old",
    "Windows.old.[0-9][0-9][0-9]",
    "PerfLogs",
    "MSOCache",
    "Users/{Default,Default User,All Users}",
    "Users/*/AppData",
    "Users/*/.*",
    // Installed packages of Go and Scoop.
    "Users/*/go/pkg",
    "Users/*/scoop",
];

/// Folders where unrelated things gather. A stray project file or library in here says
/// nothing about the rest.
const COLLECTIONS: &[&str] = &[
    "Users",
    "Users/*",
    "Users/*/{Desktop,Documents,Downloads,Music,Pictures,Videos}",
    "Users/*/OneDrive*",
    "Users/*/OneDrive*/{Desktop,Documents,Pictures}",
];

/// The history of the files next to it.
const REPOSITORIES: &[&str] = &[".git", ".svn", ".hg"];

/// Other folders that only make sense as a whole.
const WHOLE_FOLDERS: &[&str] = &[".venv", "node_modules"];

/// What the top folder of a project, a program, a database or a virtual machine contains.
const WHOLE_MARKERS: &[&str] = &[
    "*.{exe,dll,sln,csproj,vcxproj}",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "pyvenv.cfg",
    "go.mod",
    "pom.xml",
    "build.gradle*",
    "CMakeLists.txt",
    "composer.json",
    "Gemfile",
    "requirements.txt",
    "Makefile",
    "docker-compose.y*ml",
    ".{idea,vscode,metadata}",
    // Also a file in worktrees and submodules.
    ".git",
    // A bare repository.
    "HEAD",
    // PostgreSQL, MySQL and MongoDB. Most of their files never change.
    "PG_VERSION",
    "ibdata1",
    "WiredTiger",
    "*.{vbox,vmx,vmcx}",
];

/// Files that are not worth a look on their own. They go along with an old folder.
const TRIFLES: &[&str] = &["*.lnk", "desktop.ini", "Thumbs.db"];

impl Category {
    pub fn info(self) -> &'static CategoryInfo {
        &CATEGORIES[self as usize]
    }

    pub fn level(self) -> RiskLevel {
        self.info().level
    }

    /// Whether programs keep live state here, usually one folder each.
    pub fn is_temp(self) -> bool {
        matches!(self, Category::UserTemp | Category::WindowsTemp)
    }

    /// Whether only administrators can usually remove these files.
    pub fn needs_admin(self) -> bool {
        matches!(
            self,
            Category::WindowsTemp
                | Category::UpdateDownloads
                | Category::ErrorReports
                | Category::DeliveryOptimization
                | Category::PreviousWindows
                | Category::PatchCache
        )
    }

    /// Whether the zone folder itself goes away with its contents. System and
    /// application folders are only emptied, since their owners expect them.
    pub fn removes_zone_folder(self) -> bool {
        matches!(self, Category::NodeModules | Category::RustTarget | Category::PreviousWindows)
    }
}

/// A directory entry reduced to what the rules need. Times are Windows file times.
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
    memory_dump: GlobMatcher,
    now: u64,
    update_running: bool,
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
    markers: GlobSet,
    trifles: GlobSet,
}

impl RuleSet {
    /// Rules for real drives, as of now.
    pub fn for_this_pc() -> RuleSet {
        RuleSet::new("?:", win::now(), win::update_service_running())
    }

    /// `root` is a glob for the folder that stands for a drive root.
    pub fn new(root: &str, now: u64, update_running: bool) -> RuleSet {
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
            memory_dump: glob("Windows/MEMORY.DMP").compile_matcher(),
            now,
            update_running,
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
            markers: set(WHOLE_MARKERS, ""),
            trifles: set(TRIFLES, ""),
        };
        RuleSet { old_files: Some(old_files), ..RuleSet::new(root, since, false) }
    }

    /// Everything on real drives that nobody touched since the year began.
    pub fn old_files_on_this_pc(year: u16) -> RuleSet {
        RuleSet::old_files("?:", win::year_start(year))
    }

    pub fn as_old_files(&self) -> Option<&OldFiles> {
        self.old_files.as_ref()
    }

    /// Classifies a folder by its path alone.
    pub fn folder(&self, path: &Path) -> Folder {
        match self.zones.matches(&*format::path(path)).first() {
            None => Folder::Plain,
            Some(&index) => match self.zone_categories[index] {
                Category::UpdateDownloads if self.update_running => Folder::Skip,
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

    /// For a folder below Temp: the folder directly inside Temp that contains it.
    pub fn program_folder(&self, path: &Path) -> Option<PathBuf> {
        let is_temp = |folder: &Path| matches!(self.folder(folder), Folder::Zone(category) if category.is_temp());
        let top = path.ancestors().find(|folder| folder.parent().is_some_and(is_temp))?;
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
        !zone.is_temp() || self.is_older(entry.last_touched(), TEMP_MIN_AGE)
    }

    pub fn is_downloads(&self, folder: &Path) -> bool {
        self.downloads.is_match(&*format::path(folder))
    }

    /// Classifies a file that is not inside any zone.
    pub fn loose_file(&self, folder: &Path, in_downloads: bool, file: &Entry) -> Option<Category> {
        let path = Path::new(&file.name);
        let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
        let old_program = || self.is_older(file.last_touched(), INSTALLER_MIN_AGE);
        if in_downloads && (extension == "iso" || (extension == "exe" && old_program())) {
            Some(Category::OldInstallers)
        } else if extension == "dmp" {
            let system = self.memory_dump.is_match(&*format::path(&folder.join(path)));
            Some(if system { Category::CrashDumps } else { Category::OtherDumps })
        } else if file.size > LARGE_FILE {
            Some(Category::LargeFiles)
        } else {
            None
        }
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
        gate::is_protected(path) || self.not_personal.is_match(&*format::path(path))
    }

    /// Whether an old file is only worth listing as part of an old folder.
    pub fn is_trifle(&self, name: &OsStr) -> bool {
        self.trifles.is_match(name)
    }

    pub fn is_drive_root(&self, folder: &Path) -> bool {
        self.root.is_match(format::path(folder).trim_end_matches('\\'))
    }

    /// Whether a folder is a project, a repository or a program, given what is in it.
    /// Its old files are needed as long as anyone uses the rest.
    pub fn is_whole<'a>(&self, folder: &Path, mut items: impl Iterator<Item = &'a Entry>) -> bool {
        let is_collection =
            || self.is_drive_root(folder) || self.collections.is_match(&*format::path(folder));
        let has_name = |name: &OsStr| WHOLE_FOLDERS.iter().any(|whole| name == *whole);
        folder.file_name().is_some_and(|name| has_name(name) || is_repository(name))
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
        .build()
        .expect("built-in patterns are valid")
}

/// Electron apps, editor extensions and global tools ship `node_modules` that
/// nobody can reinstall by hand. They live in AppData, ProgramData or dot-folders.
/// A package inside `node_modules` is part of the project around it.
fn belongs_to_installed_app(project: &Path) -> bool {
    project.iter().any(|part| {
        ["AppData", "ProgramData", "node_modules"]
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name))
            || part.as_encoded_bytes().starts_with(b".")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1000 * DAY;

    fn rules() -> RuleSet {
        RuleSet::new("?:", NOW, false)
    }

    fn entry(name: &str, size: u64, age_days: u64) -> Entry {
        let time = NOW - age_days * DAY - 1;
        Entry { name: name.into(), size, created: time, modified: time }
    }

    #[test]
    fn only_a_known_time_before_the_date_is_old() {
        let rules = RuleSet::old_files("?:", NOW);
        let old = rules.as_old_files().unwrap();
        let is_old =
            |created, modified| old.is_old(&Entry { name: "a".into(), size: 1, created, modified });
        assert!(is_old(NOW - 1, NOW - 1) && is_old(0, NOW - 1));
        assert!(!is_old(NOW, 1) && !is_old(1, NOW) && !is_old(1, NOW + DAY));
        assert!(!is_old(0, 0), "unknown");
    }

    #[test]
    fn old_files_search_stays_out_of_these() {
        let rules = RuleSet::old_files("?:", NOW);
        let old = rules.as_old_files().unwrap();
        for path in [
            r"C:\Windows\Temp",
            r"C:\Program Files\App",
            r"C:\ProgramData",
            r"C:\PerfLogs",
            r"C:\MSOCache",
            r"C:\Windows.old.001",
            r"D:\$AV_ASW",
            r"D:\FileHistory",
            r"D:\WindowsImageBackup",
            r"D:\.cargo",
            r"D:\go\pkg",
            r"C:\Users\Default",
            r"C:\Users\Dev\appdata",
            r"C:\Users\Dev\.ssh",
            r"C:\Users\Dev\go\pkg",
            r"\\?\C:\Users\Dev\scoop",
        ] {
            assert!(old.is_off_limits(Path::new(path)), "{path}");
        }
        for path in [r"C:\Users\Dev\Documents", r"D:\Games", r"D:\code\.idea"] {
            assert!(!old.is_off_limits(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn markers_make_a_folder_whole_except_where_things_gather() {
        let rules = RuleSet::old_files("?:", NOW);
        let old = rules.as_old_files().unwrap();
        let is_whole =
            |folder: &str, item: &str| old.is_whole(Path::new(folder), [entry(item, 1, 1)].iter());
        for item in [
            "game.EXE",
            "a.dll",
            "x.csproj",
            "Cargo.toml",
            "package.json",
            "Makefile",
            ".git",
            "HEAD",
            "PG_VERSION",
            "ibdata1",
            "WiredTiger",
            "vm.vmx",
            "docker-compose.yml",
        ] {
            assert!(is_whole(r"D:\stuff\thing", item), "{item}");
            assert!(!is_whole(r"C:\Users\Dev\Downloads", item), "{item}");
            assert!(!is_whole(r"\\?\D:\", item), "{item}");
        }
        assert!(!is_whole(r"D:\stuff\thing", "letter.txt"));
        assert!(is_whole(r"C:\Users\Dev\Documents\.git", "config"));
    }

    #[test]
    fn dates_are_local() {
        for year in [2001, 2020, win::current_year()] {
            let start = win::year_start(year);
            assert_eq!(win::date(start), format!("{year}-01-01"));
            assert_eq!(win::date(start - 1), format!("{}-12-31", year - 1));
        }
    }

    #[test]
    fn this_year_began_in_the_past() {
        let year = win::current_year();
        let start = win::year_start(year);
        assert!(start <= win::now() && win::now() - start < 367 * DAY);
        assert!((365 * DAY..=366 * DAY).contains(&(start - win::year_start(year - 1))));
    }

    #[test]
    fn table_is_in_category_order() {
        for (index, info) in CATEGORIES.iter().enumerate() {
            assert_eq!(info.category as usize, index);
        }
    }

    #[test]
    fn design_document_folders_map_to_their_category() {
        use Category::*;
        for (path, category) in [
            (r"C:\Users\Dev\AppData\Local\Temp", UserTemp),
            (r"\\?\c:\users\dev\appdata\local\TEMP", UserTemp),
            (r"C:\Windows\Temp", WindowsTemp),
            (r"C:\Windows\SoftwareDistribution\Download", UpdateDownloads),
            (
                r"C:\Users\Dev\AppData\Local\Google\Chrome\User Data\Profile 1\Cache\Cache_Data",
                BrowserCache,
            ),
            (
                r"C:\Users\Dev\AppData\Local\Microsoft\Edge\User Data\Default\Code Cache",
                BrowserCache,
            ),
            (
                r"C:\Users\Dev\AppData\Local\Mozilla\Firefox\Profiles\ab.default\cache2",
                BrowserCache,
            ),
            (r"C:\Users\Dev\AppData\Local\CrashDumps", CrashDumps),
            (r"C:\Users\Dev\.cargo\registry\cache", PackageCache),
            (r"C:\Users\Dev\AppData\Local\npm-cache", PackageCache),
            (r"C:\ProgramData\Microsoft\Windows\WER", ErrorReports),
            (r"C:\Windows\SoftwareDistribution\DeliveryOptimization", DeliveryOptimization),
            (r"C:\Windows.old", PreviousWindows),
            (r"C:\Windows.old.000", PreviousWindows),
            (r"C:\Windows\Installer\$PatchCache$", PatchCache),
        ] {
            assert_eq!(rules().folder(Path::new(path)), Folder::Zone(category), "{path}");
        }
        for path in [r"C:\Users\Dev", r"C:\Users\Dev\Temp", r"D:\x\Users\Dev\AppData\Local\Temp"] {
            assert_eq!(rules().folder(Path::new(path)), Folder::Plain, "{path}");
        }
    }

    #[test]
    fn every_category_has_the_planned_level() {
        use Category::*;
        let with_level = |level| {
            let infos = CATEGORIES.iter().filter(move |info| info.level == level);
            infos.map(|info| info.category).collect::<Vec<_>>()
        };
        assert_eq!(
            with_level(RiskLevel::Safe),
            [UserTemp, WindowsTemp, UpdateDownloads, BrowserCache, CrashDumps]
        );
        assert_eq!(
            with_level(RiskLevel::Caution),
            [
                PackageCache,
                NodeModules,
                RustTarget,
                ErrorReports,
                DeliveryOptimization,
                ShaderCache
            ]
        );
        assert_eq!(
            with_level(RiskLevel::Review),
            [PreviousWindows, PatchCache, OldInstallers, OtherDumps, LargeFiles, OldFiles]
        );
    }

    #[test]
    fn update_downloads_are_skipped_while_the_service_runs() {
        let path = Path::new(r"C:\Windows\SoftwareDistribution\Download");
        assert_eq!(RuleSet::new("?:", NOW, true).folder(path), Folder::Skip);
        assert_eq!(RuleSet::new("?:", NOW, true).scan_root(&path.join("x")), Folder::Skip);
    }

    #[test]
    fn scan_root_inside_a_zone_belongs_to_it() {
        let path = Path::new(r"\\?\C:\Users\Dev\AppData\Local\Temp\a\b");
        assert_eq!(rules().scan_root(path), Folder::Zone(Category::UserTemp));
        assert_eq!(rules().scan_root(Path::new(r"D:\Projects")), Folder::Plain);
        let temp = Path::new(r"\\?\C:\Users\Dev\AppData\Local\Temp");
        assert_eq!(rules().program_folder(path), Some(temp.join("a")));
        assert_eq!(rules().program_folder(&temp.join("a")), Some(temp.join("a")));
        assert_eq!(rules().program_folder(temp), None);
    }

    #[test]
    fn temp_items_ripen_after_a_day() {
        let zone = Category::UserTemp;
        for zone in [zone, Category::WindowsTemp] {
            assert!(rules().is_ripe(zone, &entry("a", 1, 1)));
            assert!(!rules().is_ripe(zone, &entry("a", 1, 0)));
        }
        let copied = Entry { created: NOW, ..entry("a", 1, 400) };
        assert!(!rules().is_ripe(zone, &copied));
        let future = Entry { modified: NOW + DAY, ..entry("a", 1, 400) };
        assert!(!rules().is_ripe(zone, &future));
        assert!(rules().is_ripe(Category::BrowserCache, &entry("a", 1, 0)));
    }

    #[test]
    fn node_modules_needs_a_lockfile_and_a_real_project() {
        fn check(project: &str, file: &str) -> Option<Category> {
            let folder = entry("node_modules", 0, 90);
            rules().project_folder(Path::new(project), &[entry(file, 1, 90)], &folder)
        }
        assert_eq!(check(r"D:\app", "package-lock.json"), Some(Category::NodeModules));
        assert_eq!(check(r"D:\app", "package.json"), None);
        for installed in [
            r"C:\Users\Dev\AppData\Local\App\resources",
            r"C:\ProgramData\App",
            r"C:\Users\Dev\.vscode\extensions\x",
            r"D:\app\node_modules\dep",
        ] {
            assert_eq!(check(installed, "yarn.lock"), None, "{installed}");
        }
    }

    #[test]
    fn a_month_without_changes_means_idle() {
        assert!(rules().is_project_activity(&entry("a", 1, 29)));
        assert!(!rules().is_project_activity(&entry("a", 1, 30)));
    }

    #[test]
    fn rust_target_needs_cargo_lock() {
        let project = Path::new(r"D:\Projects\app");
        let folder = entry("target", 0, 90);
        let rules = rules();
        let found = rules.project_folder(project, &[entry("Cargo.lock", 1, 90)], &folder);
        assert_eq!(found, Some(Category::RustTarget));
        assert_eq!(rules.project_folder(project, &[entry("a.txt", 1, 90)], &folder), None);
    }

    #[test]
    fn loose_files() {
        use Category::*;
        let downloads = Path::new(r"C:\Users\Dev\Downloads");
        assert!(rules().is_downloads(downloads));
        assert!(!rules().is_downloads(Path::new(r"C:\Users\Dev\Downloads\sub")));
        let other = Path::new(r"D:\data");
        for (folder, file, expected) in [
            (downloads, entry("ubuntu.ISO", 5, 0), Some(OldInstallers)),
            (downloads, entry("setup.exe", 5, 61), Some(OldInstallers)),
            (downloads, entry("setup.exe", 5, 59), None),
            (other, entry("setup.exe", 5, 61), None),
            (other, entry("export.dmp", 5, 0), Some(OtherDumps)),
            (Path::new(r"C:\Windows"), entry("MEMORY.DMP", 5, 0), Some(CrashDumps)),
            (other, entry("vm.vhdx", (1 << 30) + 1, 0), Some(LargeFiles)),
            (other, entry("vm.vhdx", 1 << 30, 0), None),
        ] {
            let found = rules().loose_file(folder, folder == downloads, &file);
            assert_eq!(found, expected, "{file:?}");
        }
    }
}
