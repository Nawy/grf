//! Where garbage is on macOS, and what is off limits in a search for old files.

use std::{ffi::OsStr, path::Path};

use globset::{Glob, GlobMatcher, GlobSet, GlobSetBuilder};

use super::{api, gate};
use crate::{
    delete::Refusal,
    format,
    rules::{CategoryInfo, Entry, Folder, RiskLevel, RuleSet, DAY},
};

/// A glob for the root of any disk. The startup disk has nothing before the first `/`.
const ROOT: &str = "{,/Volumes/*}";

/// Kinds of folders that the Finder shows as one document.
macro_rules! documents {
    () => {
        "band,bundle,cmproj,cocatalog,cosessiondb,docset,download,dtBase2,dtSparse,fcpproject,framework,graffle,hype,key,logicx,lrcat-data,lrdata,mindnode,numbers,ooutline,pages,plugin,pvm,pxd,rcproject,rtfd,screenflow,scriv,tmbundle,trec,ulysses,utm,vmwarevm,xcarchive"
    };
}

/// Folders in the `Library` of a home folder. One that is not in `/Users`, such as a copy
/// of an old one, is told by these.
const OTHER_HOMES: &str = "**/Library/{Accounts,Application Support,Calendars,CloudStorage,Containers,Cookies,Daemon Containers,Developer,Fonts,Group Containers,HomeKit,IdentityServices,Keychains,Mail,Messages,Metadata,Mobile Documents,Photos,Preferences,Reminders,Safari,Suggestions}";

/// Why a scan cannot start in a folder that is skipped.
pub const SKIPPED: &str = "this folder is a package or belongs to an app, so grf leaves it alone";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    AppCache,
    BrowserCache,
    Logs,
    Temp,
    PackageCache,
    NodeModules,
    RustTarget,
    DeveloperCache,
    XcodeArchives,
    DeviceBackups,
    OldInstallers,
    LargeFiles,
    /// Only found by a search for old files, which finds nothing else.
    OldFiles,
}

/// In [`Category`] order, which is also display order. Where zones overlap, the later
/// one counts.
pub const CATEGORIES: &[CategoryInfo] = &[
    CategoryInfo {
        category: Category::AppCache,
        title: "App caches",
        hint: "Apps fill them again; what a running app uses stays",
        level: RiskLevel::Safe,
        zones: &[
            "Users/*/Library/Caches/*",
            "Users/*/Library/Containers/*/Data/Library/Caches/*",
            "Users/*/Library/Application Support/*/{Cache,Code Cache,GPUCache,CachedData}",
        ],
    },
    CategoryInfo {
        category: Category::BrowserCache,
        title: "Browser caches",
        hint: "Pages load a little slower the first time",
        level: RiskLevel::Safe,
        zones: &[
            "Users/*/Library/Caches/{Google/Chrome,Microsoft Edge,BraveSoftware,Firefox,Vivaldi,Chromium,Arc,com.operasoftware.*}",
            "Users/*/Library/Application Support/{Google/Chrome,Microsoft Edge,BraveSoftware/Brave-Browser,Vivaldi,Chromium}/*/{Cache,Code Cache,GPUCache}",
        ],
    },
    CategoryInfo {
        category: Category::Logs,
        title: "Logs and crash reports",
        hint: "Only useful to look into a problem; older than a week",
        level: RiskLevel::Safe,
        zones: &[
            "Users/*/Library/Logs/*",
            "Users/*/Library/Application Support/CrashReporter",
        ],
    },
    CategoryInfo {
        category: Category::Temp,
        title: "Temporary files",
        hint: "Left behind by programs; nothing changed for three days or more",
        level: RiskLevel::Safe,
        zones: &["private/tmp", "private/var/folders/*/*/T"],
    },
    CategoryInfo {
        category: Category::PackageCache,
        title: "Package manager caches",
        hint: "Packages and tools are downloaded again when needed",
        level: RiskLevel::Caution,
        zones: &[
            "Users/*/Library/Caches/{Homebrew,CocoaPods,Cypress,Yarn,bun,cargo-vet,composer,deno,electron,electron-builder,go-build,goimports,golangci-lint,gopls,grype,ms-playwright-go,node-gyp,org.R-project.R,org.swift.swiftpm,pip,pnpm,staticcheck,trivy,typescript,uv}",
            "Users/*/Library/Caches/pypoetry/{artifacts,cache}",
            "Users/*/Library/pnpm/store",
            // Not the profiles of browsers next to them.
            "Users/*/Library/Caches/ms-playwright/{chromium,ffmpeg,firefox,webkit}*",
            // Only what is known: some tools keep their data in here.
            "Users/*/.cache/{act,bazel,bazelisk,buf,ccache,codex-runtimes,deno,electron,giget,go-build,golangci-lint,grype,huggingface/{hub,datasets,xet},node,node-gyp,pip,pnpm,pre-commit,prisma,puppeteer,sccache,torch,trivy,typescript,uv,vcpkg,yarn,zig,zizmor}",
            "Users/*/.bun/install/cache",
            "Users/*/.cargo/registry/{cache,src}",
            "Users/*/.composer/cache",
            "Users/*/.gradle/caches",
            "Users/*/.npm/_cacache",
            "Users/*/.yarn/berry/cache",
            "Users/*/go/pkg/mod/cache/download",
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
        category: Category::DeveloperCache,
        title: "Xcode and IDE build data",
        hint: "The next build or start takes longer",
        level: RiskLevel::Caution,
        zones: &[
            "Users/*/Library/Developer/Xcode/DerivedData",
            "Users/*/Library/Developer/Xcode/* DeviceSupport",
            "Users/*/Library/Developer/CoreSimulator/Caches",
            "Users/*/Library/Caches/{JetBrains,Google}/*/{caches,index}",
        ],
    },
    CategoryInfo {
        category: Category::XcodeArchives,
        title: "Xcode archives",
        hint: "Older than 30 days; needed to read crashes of versions you released",
        level: RiskLevel::Review,
        zones: &["Users/*/Library/Developer/Xcode/Archives"],
    },
    CategoryInfo {
        category: Category::DeviceBackups,
        title: "iPhone and iPad backups",
        hint: "May be the only backup of a device",
        level: RiskLevel::Review,
        zones: &["Users/*/Library/Application Support/MobileSync/Backup"],
    },
    CategoryInfo {
        category: Category::OldInstallers,
        title: "Installers in Downloads",
        hint: "Disk images and installer packages",
        level: RiskLevel::Review,
        zones: &[],
    },
    CategoryInfo {
        category: Category::LargeFiles,
        title: "Large files",
        hint: "Over 1 GB; may be videos, virtual machines or models you need",
        level: RiskLevel::Review,
        zones: &[],
    },
    CategoryInfo {
        category: Category::OldFiles,
        title: "Old files",
        // The time when a file was added is not known: unpacking and copying take over
        // the old times.
        hint: "Not changed since the date you chose",
        level: RiskLevel::Review,
        zones: &[],
    },
];

/// Folders that belong to macOS or hold apps and their data, relative to the root of a
/// disk. They may be old and still needed.
pub const NOT_PERSONAL: &[&str] = &[
    ".*",
    // Time Machine keeps old versions on purpose.
    "Backups.backupdb",
    "*.{backup,backupbundle,inprogress,previous,sparsebundle}",
    "Users/*/Library",
    OTHER_HOMES,
    "Users/*/Applications",
    "Users/*/.*",
    "Users/*/go/pkg",
    // Apps have a page of their own. Libraries are databases of an app, which has its own
    // way to remove what is in them.
    "**/*.{app,aplibrary,fcpbundle,imovielibrary,lrlibrary,migratedphotolibrary,musiclibrary,photolibrary,photoslibrary,theater,tvlibrary}",
];

/// Folders where unrelated things gather. A stray project file in here says nothing about
/// the rest.
pub const COLLECTIONS: &[&str] =
    &["Users", "Users/*", "Users/*/{Desktop,Documents,Downloads,Movies,Music,Pictures,Public}"];

/// Folders that only make sense as a whole. Most are packages, which the Finder shows
/// like a file.
pub const WHOLE_FOLDERS: &[&str] = &[
    ".venv",
    "node_modules",
    concat!("*.{", documents!(), ",playground,scptd,xcodeproj,xcworkspace}"),
];

/// What the top folder of a project, a database or a virtual machine contains.
pub const WHOLE_MARKERS: &[&str] = &[
    "*.{dylib,sln,csproj,xcodeproj,xcworkspace}",
    "Cargo.toml",
    "Package.swift",
    "Podfile",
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
    "*.{vbox,vmx}",
];

/// Files that are not worth a look on their own. They go along with an old folder.
pub const TRIFLES: &[&str] = &[".DS_Store", ".localized", "Icon\r"];

/// Installed apps are packages or in `Library`, and neither is searched for projects.
pub const INSTALLED_APPS: &[&str] = &[];

impl Category {
    /// Items that were touched within this time stay.
    pub fn min_age(self) -> u64 {
        match self {
            Category::Temp => 3 * DAY,
            Category::Logs => 7 * DAY,
            Category::XcodeArchives => 30 * DAY,
            _ => 0,
        }
    }

    /// Whether the zone has one folder for each program or project that is in use on its
    /// own.
    pub fn has_program_folders(self) -> bool {
        self == Category::Temp
    }

    /// Whether each of these program folders stays until everything in it is old. A part of
    /// a checkout or an unpacked archive is of no use.
    pub fn is_old_as_a_whole(self) -> bool {
        self == Category::Temp
    }

    /// Whether the zone as a whole belongs to one program. Nothing in it goes while the
    /// program uses any of it.
    pub fn is_of_one_program(self) -> bool {
        matches!(
            self,
            Category::AppCache
                | Category::BrowserCache
                | Category::PackageCache
                | Category::NodeModules
                | Category::RustTarget
                | Category::DeveloperCache
                | Category::DeviceBackups
        )
    }

    /// Whether an item with this name may be offered.
    pub fn takes(self, name: &OsStr) -> bool {
        self != Category::Logs || is_log(name)
    }

    /// Why nothing of this category may go right now.
    pub fn busy(self) -> Option<Refusal> {
        None
    }

    /// Whether these files usually need more rights than a program has. What does is not
    /// even searched.
    pub fn needs_admin(self) -> bool {
        false
    }

    /// Whether the zone folder itself goes away with its contents. Folders of apps are
    /// only emptied, since their owners expect them.
    pub fn removes_zone_folder(self) -> bool {
        matches!(self, Category::NodeModules | Category::RustTarget)
    }
}

/// Also those that were rotated, like `app.log.1`.
fn is_log(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_lowercase();
    [".log", ".crash", ".diag", ".hang", ".ips", ".spin"].iter().any(|kind| name.ends_with(kind))
        || name.contains(".log.")
}

/// Checks that no list of folders can express.
pub struct Special {
    packages: GlobMatcher,
    library: GlobMatcher,
    other_homes: GlobMatcher,
    /// The record of what grf did.
    own_logs: GlobMatcher,
    shared: GlobSet,
    logs: GlobMatcher,
}

/// Packages look like files to the user, and the app that made one expects all of it.
const PACKAGES: &str = concat!(
    "**/*.{",
    documents!(),
    ",app,aplibrary,backupbundle,fcpbundle,imovielibrary,lrlibrary,migratedphotolibrary,musiclibrary,photolibrary,photoslibrary,sparsebundle,theater,tvlibrary}"
);

/// Folders among the caches that several programs share, or that hold more than a cache:
/// environments, local history, an access token, a browser profile, or with rclone files
/// that are not uploaded yet. Only zones inside of them count.
const SHARED: &[&str] =
    &["Users/*/Library/Caches/{Google,JetBrains,ms-playwright,pypoetry,rclone}"];

impl Special {
    /// `glob` makes a glob that is relative to the root of a disk.
    pub fn new(glob: impl Fn(&str) -> Glob) -> Special {
        let set = |patterns: &[&str]| {
            let mut set = GlobSetBuilder::new();
            for pattern in patterns {
                set.add(glob(pattern));
            }
            set.build().expect("built-in patterns are valid")
        };
        Special {
            packages: glob(PACKAGES).compile_matcher(),
            library: glob("Users/*/Library/**").compile_matcher(),
            other_homes: glob(OTHER_HOMES).compile_matcher(),
            own_logs: glob("Users/*/Library/Logs/grf").compile_matcher(),
            shared: set(SHARED),
            logs: glob("Users/*/Library/Logs").compile_matcher(),
        }
    }

    /// Decides about a folder before the zones do.
    pub fn folder(&self, path: &str) -> Option<Folder> {
        // In `Library`, `com.vendor.app` is the name of a folder.
        let is_closed = || {
            (self.packages.is_match(path) || self.other_homes.is_match(path))
                && !self.library.is_match(path)
        };
        if self.own_logs.is_match(path) || is_closed() {
            Some(Folder::Skip)
        } else {
            self.shared.is_match(path).then_some(Folder::Plain)
        }
    }

    /// Classifies a file that is not inside any zone. `is_older` compares its age.
    pub fn file(
        &self,
        folder: &Path,
        in_downloads: bool,
        file: &Entry,
        is_older: impl Fn(u64) -> bool,
    ) -> Option<Category> {
        const INSTALLERS: &[&str] = &["dmg", "iso", "mpkg", "pkg", "xip"];
        let extension = Path::new(&file.name).extension().unwrap_or_default();
        if in_downloads && INSTALLERS.iter().any(|kind| extension.eq_ignore_ascii_case(kind)) {
            return Some(Category::OldInstallers);
        }
        let is_old_log = is_log(&file.name)
            && is_older(Category::Logs.min_age())
            && self.logs.is_match(&*format::path(folder));
        is_old_log.then_some(Category::Logs)
    }
}

/// Whether a search for old files has to stay away from a path, whatever the rules say.
pub fn is_closed_to_old_files(path: &Path) -> bool {
    gate::is_protected(path)
}

/// Whether the folder of these files has a program that may be running. Old files are only
/// looked up one by one, so a project that is offered as a whole counts as one.
pub fn has_program(is_whole: bool, _: &[Entry]) -> bool {
    is_whole
}

impl RuleSet {
    /// Rules for real disks, as of now.
    pub fn for_this_pc() -> RuleSet {
        RuleSet::new(ROOT, api::now(), None)
    }

    /// Everything on real disks that nobody touched since the year began.
    pub fn old_files_on_this_pc(year: u16) -> RuleSet {
        RuleSet::old_files(ROOT, api::year_start(year))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1000 * DAY;

    fn rules() -> RuleSet {
        RuleSet::new(ROOT, NOW, None)
    }

    fn zone(path: &str) -> Folder {
        rules().folder(Path::new(path))
    }

    fn entry(name: &str, size: u64, age_days: u64) -> Entry {
        let time = NOW - age_days * DAY;
        Entry { name: name.into(), size, created: time, modified: time }
    }

    #[test]
    fn categories_are_in_order_and_their_zones_pass_the_gate() {
        for (index, info) in CATEGORIES.iter().enumerate() {
            assert_eq!(info.category as usize, index);
            for zone in info.zones {
                // Any file in the zone, with a name for each wildcard and alternative.
                let mut path = format!("/{}/a", zone.replace('*', "x"));
                while let Some(start) = path.find('{') {
                    let end = start + path[start..].find('}').unwrap();
                    let first = path[start + 1..end].split(',').next().unwrap().to_owned();
                    path.replace_range(start..=end, &first);
                }
                assert!(!gate::is_protected(Path::new(&path)), "{path}");
                let folder = Path::new(&path).parent().unwrap();
                assert!(
                    !gate::is_protected(folder) || gate::leads_to_exemption(folder),
                    "{folder:?} would not be entered"
                );
            }
        }
    }

    #[test]
    fn zones_are_recognized() {
        for (path, category) in [
            ("/Users/me/Library/Caches/com.app", Category::AppCache),
            ("/Users/me/Library/Containers/com.app/Data/Library/Caches/x", Category::AppCache),
            ("/Users/me/Library/Application Support/Slack/Code Cache", Category::AppCache),
            ("/Users/me/Library/Caches/Google/Chrome", Category::BrowserCache),
            ("/Users/me/Library/Caches/Firefox", Category::BrowserCache),
            (
                "/Users/me/Library/Application Support/Google/Chrome/Default/Cache",
                Category::BrowserCache,
            ),
            ("/Users/me/Library/Logs/DiagnosticReports", Category::Logs),
            ("/private/var/folders/ab/cdef/T", Category::Temp),
            ("/Users/me/Library/Caches/Homebrew", Category::PackageCache),
            ("/Users/me/.cache/uv", Category::PackageCache),
            ("/Users/me/Library/Caches/ms-playwright/chromium-1200", Category::PackageCache),
            ("/Users/me/Library/Caches/org.R-project.R", Category::PackageCache),
            ("/Users/me/.cache/huggingface/hub", Category::PackageCache),
            ("/Users/me/Library/Developer/Xcode/DerivedData", Category::DeveloperCache),
            ("/Users/me/Library/Developer/Xcode/iOS DeviceSupport", Category::DeveloperCache),
            (
                "/Users/me/Library/Caches/JetBrains/IntelliJIdea2025.2/caches",
                Category::DeveloperCache,
            ),
            ("/Users/me/Library/Developer/Xcode/Archives", Category::XcodeArchives),
            ("/Users/me/Library/Application Support/MobileSync/Backup", Category::DeviceBackups),
            ("/Volumes/Old Mac/Users/me/.npm/_cacache", Category::PackageCache),
        ] {
            assert_eq!(zone(path), Folder::Zone(category), "{path}");
        }
    }

    #[test]
    fn what_cannot_be_made_again_is_not_in_a_zone() {
        for path in [
            "/Users/me/Library/Caches/JetBrains",
            "/Users/me/Library/Caches/JetBrains/IntelliJIdea2025.2",
            "/Users/me/Library/Caches/JetBrains/IntelliJIdea2025.2/LocalHistory",
            "/Users/me/Library/Caches/Google/AndroidStudio2025.1",
            "/Users/me/Library/Caches/pypoetry/virtualenvs",
            "/Users/me/.cache/huggingface",
            "/Users/me/.cache/lm-studio",
            "/Users/me/.cache/chrome-devtools-mcp",
            "/Users/me/Library/Caches/rclone",
            "/Users/me/Library/Caches/rclone/vfs",
            "/Users/me/Library/Caches/ms-playwright",
            "/Users/me/Library/Caches/ms-playwright/mcp-chrome-profile",
            "/Users/me/.npm/_npx",
            "/Users/me/Library/Application Support/Slack",
            "/Users/me/Documents",
        ] {
            assert_eq!(zone(path), Folder::Plain, "{path}");
        }
        for path in [
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Users/me/Downloads/App.app",
            "/Users/me/Virtual Machines/Linux.utm",
            "/Users/me/Library/Logs/grf",
            "/Users/me/Documents/Novel.scriv",
            "/Users/me/Documents/Research.dtBase2",
            "/Volumes/Data/me/Library/Messages",
        ] {
            assert_eq!(zone(path), Folder::Skip, "{path}");
        }
    }

    #[test]
    fn logs_go_by_name_and_age() {
        for (name, age, ripe) in [
            ("app.log", 8, true),
            ("App-2026.IPS", 8, true),
            ("app.log.3", 8, true),
            ("app.log", 6, false),
            ("settings.json", 90, false),
        ] {
            assert_eq!(rules().is_ripe(Category::Logs, &entry(name, 1, age)), ripe, "{name}");
        }
        let logs = Path::new("/Users/me/Library/Logs");
        let loose = |folder, name| rules().loose_file(folder, false, &entry(name, 1, 30));
        assert_eq!(loose(logs, "app.log"), Some(Category::Logs));
        assert_eq!(loose(Path::new("/Users/me/code"), "app.log"), None);
    }

    #[test]
    fn installers_and_large_files_are_found() {
        let downloads = Path::new("/Users/me/Downloads");
        assert!(rules().is_downloads(downloads));
        let find = |name, size| rules().loose_file(downloads, true, &entry(name, size, 1));
        assert_eq!(find("App.DMG", 1), Some(Category::OldInstallers));
        assert_eq!(find("tool.pkg", 1), Some(Category::OldInstallers));
        assert_eq!(find("photo.jpg", 1), None);
        assert_eq!(find("film.mov", 2 << 30), Some(Category::LargeFiles));
    }

    #[test]
    fn old_files_leave_out_apps_and_their_data() {
        let rules = RuleSet::old_files(ROOT, NOW);
        let old = rules.as_old_files().unwrap();
        for path in [
            "/Applications",
            "/Users/me/Library",
            "/Users/me/.config",
            "/Users/me/Downloads/App.app",
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Volumes/Disk/Backups.backupdb",
            "/Volumes/Disk/me/.ssh",
            "/Volumes/Disk/me/Library/Mail",
            "/opt",
        ] {
            assert!(old.is_off_limits(Path::new(path)), "{path}");
        }
        for path in ["/Users", "/Users/me", "/Users/me/Documents/a.txt", "/Volumes/Disk/film.mov"] {
            assert!(!old.is_off_limits(Path::new(path)), "{path}");
        }
        for path in ["/", "/Volumes/Disk"] {
            assert!(old.is_drive_root(Path::new(path)), "{path}");
        }
        assert!(!old.is_drive_root(Path::new("/Users")));
        for path in ["/Users/me/Letter.pages", "/Users/me/Novel.scriv"] {
            assert!(old.is_whole(Path::new(path), [].iter()), "{path}");
        }
        let marker = entry("Package.swift", 1, 1);
        assert!(old.is_whole(Path::new("/Users/me/code/app"), [&marker].into_iter()));
        assert!(!old.is_whole(Path::new("/Users/me/Downloads"), [&marker].into_iter()));
    }
}
