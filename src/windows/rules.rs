//! Where garbage is on Windows, and what is off limits in a search for old files.

use std::{ffi::OsStr, path::Path};

use globset::{Glob, GlobMatcher};

use super::{api, gate};
use crate::{
    delete::Refusal,
    format,
    rules::{CategoryInfo, Entry, Folder, RiskLevel, RuleSet, DAY},
};

/// A glob for the root of any drive.
const ROOT: &str = "?:";

/// Why a scan cannot start in a folder that is skipped.
pub const SKIPPED: &str = "Windows Update is running; try again later";

const INSTALLER_MIN_AGE: u64 = 60 * DAY;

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
pub const NOT_PERSONAL: &[&str] = &[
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
pub const COLLECTIONS: &[&str] = &[
    "Users",
    "Users/*",
    "Users/*/{Desktop,Documents,Downloads,Music,Pictures,Videos}",
    "Users/*/OneDrive*",
    "Users/*/OneDrive*/{Desktop,Documents,Pictures}",
];

/// Other folders that only make sense as a whole.
pub const WHOLE_FOLDERS: &[&str] = &[".venv", "node_modules"];

/// What the top folder of a project, a program, a database or a virtual machine contains.
pub const WHOLE_MARKERS: &[&str] = &[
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
pub const TRIFLES: &[&str] = &["*.lnk", "desktop.ini", "Thumbs.db"];

/// Electron apps, editor extensions and global tools ship `node_modules` that nobody can
/// reinstall by hand. They live in these folders.
pub const INSTALLED_APPS: &[&str] = &["AppData", "ProgramData"];

impl Category {
    /// Items that were touched within this time stay.
    pub fn min_age(self) -> u64 {
        match self {
            Category::UserTemp | Category::WindowsTemp => DAY,
            _ => 0,
        }
    }

    /// Whether the zone has one folder for each program that keeps live state there.
    pub fn has_program_folders(self) -> bool {
        matches!(self, Category::UserTemp | Category::WindowsTemp)
    }

    /// Whether each of these program folders stays until everything in it is old.
    pub fn is_old_as_a_whole(self) -> bool {
        false
    }

    /// Whether the zone as a whole belongs to one program.
    pub fn is_of_one_program(self) -> bool {
        false
    }

    /// Whether an item with this name may be offered.
    pub fn takes(self, _: &OsStr) -> bool {
        true
    }

    /// Why nothing of this category may go right now.
    pub fn busy(self) -> Option<Refusal> {
        (self == Category::UpdateDownloads && api::update_service_running())
            .then_some(Refusal::Busy("Windows Update is running"))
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

/// Checks that no list of folders can express.
pub struct Special {
    memory_dump: GlobMatcher,
}

impl Special {
    /// `glob` makes a glob that is relative to the drive root.
    pub fn new(glob: impl Fn(&str) -> Glob) -> Special {
        Special { memory_dump: glob("Windows/MEMORY.DMP").compile_matcher() }
    }

    /// Decides about a folder before the zones do.
    pub fn folder(&self, _: &str) -> Option<Folder> {
        None
    }

    /// Classifies a file that is not inside any zone. `is_older` compares its age.
    pub fn file(
        &self,
        folder: &Path,
        in_downloads: bool,
        file: &Entry,
        is_older: impl Fn(u64) -> bool,
    ) -> Option<Category> {
        let name = Path::new(&file.name);
        let extension = name.extension().unwrap_or_default().to_ascii_lowercase();
        if in_downloads
            && (extension == "iso" || (extension == "exe" && is_older(INSTALLER_MIN_AGE)))
        {
            Some(Category::OldInstallers)
        } else if extension == "dmp" {
            let system = self.memory_dump.is_match(&*format::path(&folder.join(name)));
            Some(if system { Category::CrashDumps } else { Category::OtherDumps })
        } else {
            None
        }
    }
}

/// Whether a search for old files has to stay away from a path, whatever the rules say.
pub fn is_closed_to_old_files(path: &Path) -> bool {
    gate::is_protected(path)
}

/// Whether the folder of these files has a program that may be running.
pub fn has_program(_is_whole: bool, files: &[Entry]) -> bool {
    files.iter().any(|file| {
        Path::new(&file.name).extension().is_some_and(|kind| kind.eq_ignore_ascii_case("exe"))
    })
}

impl RuleSet {
    /// Rules for real drives, as of now.
    pub fn for_this_pc() -> RuleSet {
        let busy = Category::UpdateDownloads.busy().map(|_| Category::UpdateDownloads);
        RuleSet::new(ROOT, api::now(), busy)
    }

    /// Everything on real drives that nobody touched since the year began.
    pub fn old_files_on_this_pc(year: u16) -> RuleSet {
        RuleSet::old_files(ROOT, api::year_start(year))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1000 * DAY;

    fn rules() -> RuleSet {
        RuleSet::new("?:", NOW, None)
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
        for year in [2001, 2020, api::current_year()] {
            let start = api::year_start(year);
            assert_eq!(api::date(start), format!("{year}-01-01"));
            assert_eq!(api::date(start - 1), format!("{}-12-31", year - 1));
        }
    }

    #[test]
    fn this_year_began_in_the_past() {
        let year = api::current_year();
        let start = api::year_start(year);
        assert!(start <= api::now() && api::now() - start < 367 * DAY);
        assert!((365 * DAY..=366 * DAY).contains(&(start - api::year_start(year - 1))));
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
        assert_eq!(
            RuleSet::new("?:", NOW, Some(Category::UpdateDownloads)).folder(path),
            Folder::Skip
        );
        assert_eq!(
            RuleSet::new("?:", NOW, Some(Category::UpdateDownloads)).scan_root(&path.join("x")),
            Folder::Skip
        );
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
