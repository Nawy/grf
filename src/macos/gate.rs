//! The immutable deny-list. Nothing in here is configurable, on purpose.
//!
//! The gate is a pure function of the path. It does not resolve links; callers pass real
//! paths. `/System/Volumes/Data/Users` is another way to say `/Users`; like everything
//! in `/System` it is protected.

use std::path::{Component, Path};

/// Folders in the root of any disk that are never touched, besides hidden ones.
const PROTECTED_ROOT_FOLDERS: &[&str] = &[
    "Applications",
    "Library",
    "Network",
    "System",
    "bin",
    "cores",
    "dev",
    "etc",
    "home",
    "net",
    "nix",
    "opt",
    "private",
    "sbin",
    "tmp",
    "usr",
    "var",
];

/// Folders in the home folder that are never touched, with exceptions.
const PROTECTED_HOME_FOLDERS: &[&str] = &["Library"];

/// Protected wherever they are, since a home folder can be anywhere: keys, passwords, and
/// the local history of editors, which is kept next to their caches but cannot be made
/// again.
const PROTECTED_NAMES: &[&str] =
    &["*.keychain", "*.keychain-db", ".ssh", ".gnupg", ".Trash", "LocalHistory"];

/// Folders inside protected ones whose *contents* may be removed.
const EXEMPT_FOLDERS: &[&str] = &[
    "private/tmp",
    "private/var/folders/*/*/T",
    "Users/*/Library/Caches",
    "Users/*/Library/Logs",
    "Users/*/Library/Containers/*/Data/Library/Caches",
    "Users/*/Library/Developer/CoreSimulator/Caches",
    "Users/*/Library/Developer/Xcode/Archives",
    "Users/*/Library/Developer/Xcode/DerivedData",
    "Users/*/Library/Developer/Xcode/* DeviceSupport",
    "Users/*/Library/Application Support/CrashReporter",
    "Users/*/Library/Application Support/MobileSync/Backup",
    "Users/*/Library/pnpm/store",
];

/// The same, by name, for caches that apps keep among their data: in the folder of an
/// app, of an app of a vendor, or of a profile of either.
const APP_FOLDERS: &[&str] = &[
    "Users/*/Library/Application Support/*",
    "Users/*/Library/Application Support/*/*",
    "Users/*/Library/Application Support/*/*/*",
];
const EXEMPT_IN_APP_FOLDERS: &[&str] = &["Cache", "Code Cache", "GPUCache", "CachedData"];

/// Exceptions from the exceptions.
const PROTECTED_AFTER_ALL: &[&str] =
    &["Users/*/Library/Caches/com.apple.*", "Users/*/Library/Containers/com.apple.*"];

/// What macOS keeps in `Library` without saying `com.apple`.
const OF_MACOS: &[&str] = &[
    "AAProfilePicture*",
    "Accounts",
    "AddressBook",
    "AMSDataMigratorTool",
    "Animoji",
    "App Store",
    "AskPermission*",
    "Automator",
    "CallHistory*",
    "CloudDocs",
    "CloudKit",
    "contactsd",
    "ControlCenter",
    "CrashReporter",
    "DiagnosticReports",
    "DifferentialPrivacy",
    "DiskImages",
    "Dock",
    "FaceTime",
    "FamilyCircle*",
    "FileProvider",
    "GameKit",
    "GeoServices",
    "homeenergyd",
    "icdd",
    "iCloud",
    "identityservicesd",
    "iLifeMediaBrowser",
    "iTunes",
    "Knowledge",
    "locationaccessstored",
    "MobileSync",
    "Music",
    "networkserviceproxy",
    "PassKit",
    "Photos",
    "privatecloudcomputed",
    "Quick Look",
    "RemoteConfiguration*",
    "SESStorage",
    "Spotlight",
    "stickersd",
    "SyncServices",
    "tipsd",
    "transparencyd",
    "videosubscriptionsd",
];

/// Whether `path` must never be deleted. Anything the gate does not understand
/// (relative or containing `..`) counts as protected.
pub fn is_protected(path: &Path) -> bool {
    let Some(parts) = components(path) else { return true };
    let Some(first) = parts.first() else { return true };
    if parts.iter().any(|part| is_protected_name(part)) || is_protected_after_all(&parts) {
        return true;
    }
    if is_exempt(&parts) {
        return false;
    }
    let is_one_of = |name: &str, list: &[&str]| list.iter().any(|other| matches(name, other));
    first.starts_with('.')
        || is_one_of(first, PROTECTED_ROOT_FOLDERS)
        || parts.len() > 2
            && matches(first, "Users")
            && is_one_of(&parts[2], PROTECTED_HOME_FOLDERS)
}

fn is_protected_after_all(parts: &[String]) -> bool {
    PROTECTED_AFTER_ALL.iter().any(|folder| is_at_or_below(parts, folder))
        || is_at_or_below(parts, "Users/*/Library/Caches/*") && is_of_macos(&parts[4])
}

/// Whether something in a protected folder may be removed.
fn is_exempt(parts: &[String]) -> bool {
    let in_app_folder = |folder: &&str| {
        let depth = folder.split('/').count();
        is_at_or_below(parts, folder)
            && parts.len() > depth + 1
            && EXEMPT_IN_APP_FOLDERS.iter().any(|name| matches(&parts[depth], name))
    };
    EXEMPT_FOLDERS
        .iter()
        .any(|folder| parts.len() > folder.split('/').count() && is_at_or_below(parts, folder))
        || APP_FOLDERS.iter().any(in_app_folder)
}

/// Whether a protected folder still has to be walked because removable content
/// lies below it.
pub fn leads_to_exemption(folder: &Path) -> bool {
    let Some(parts) = components(folder) else { return false };
    if is_protected_after_all(&parts) {
        return false;
    }
    let leads_to = |exempt: &str| {
        let exempt: Vec<&str> = exempt.split('/').collect();
        parts.len() <= exempt.len()
            && parts.iter().zip(&exempt).all(|(part, name)| matches(part, name))
    };
    EXEMPT_FOLDERS.iter().any(|exempt| leads_to(exempt))
        || APP_FOLDERS.iter().any(|folder| {
            leads_to(folder)
                || EXEMPT_IN_APP_FOLDERS.iter().any(|name| leads_to(&format!("{folder}/{name}")))
        })
}

/// Whether a name is protected regardless of its folder.
pub fn is_protected_name(name: &str) -> bool {
    PROTECTED_NAMES.iter().any(|other| matches(name, other))
}

/// Whether an app may own this as a whole, so that it can be moved to the Trash. Unlike
/// [`is_protected`] this allows apps, and what is directly in some folders of `Library`.
pub fn may_trash(path: &Path) -> bool {
    /// With how deep below them the folders of apps can be.
    const OF_APPS: &[(&str, usize)] = &[
        ("Application Scripts", 1),
        ("Application Support", 2),
        ("Caches", 2),
        ("Containers", 1),
        ("Cookies", 1),
        ("Group Containers", 1),
        ("HTTPStorages", 1),
        ("LaunchAgents", 1),
        ("Logs", 2),
        ("Preferences", 1),
        ("Preferences/ByHost", 1),
        ("Saved Application State", 1),
        ("WebKit", 1),
    ];
    let Some(parts) = components(path) else { return false };
    let is = |index: usize, name: &str| parts.get(index).is_some_and(|part| matches(part, name));
    if parts.iter().any(|part| is_protected_name(part) || is_of_apple(part)) {
        return false;
    }
    if is(0, "Applications") {
        return (2..=3).contains(&parts.len()) && is(parts.len() - 1, "*.app");
    }
    if is(0, "Users") && is(2, "Library") {
        if parts.get(4).is_some_and(|name| is_of_macos(name)) {
            return false;
        }
        return OF_APPS.iter().any(|(folder, depth)| {
            let folder = format!("Users/*/Library/{folder}");
            let above = folder.split('/').count();
            is_at_or_below(&parts, &folder) && (1..=*depth).contains(&(parts.len() - above))
        }) && !matches!(parts.last().map(String::as_str), Some("ByHost"));
    }
    !is_protected(path) && (!is(0, "Users") || parts.len() > 3)
}

/// Whether a name says that it belongs to Apple, like `com.apple.dock.plist` or
/// `group.com.apple.notes`.
pub fn is_of_apple(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("com.apple.") || name.contains(".com.apple.") || name == "com.apple"
}

/// Whether a folder directly in one of those in `Library` is part of macOS, although it
/// has a plain name.
pub fn is_of_macos(name: &str) -> bool {
    OF_MACOS.iter().any(|other| matches(name, other))
}

/// Splits `/a/b` into `[a, b]`. The root of another disk counts as `/`.
fn components(path: &Path) -> Option<Vec<String>> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    let names = parts.map(|part| match part {
        Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
        _ => None,
    });
    let mut names: Vec<String> = names.collect::<Option<_>>()?;
    if names.len() >= 2 && matches(&names[0], "Volumes") {
        names.drain(..2);
    }
    Some(names)
}

fn is_at_or_below(parts: &[String], folder: &str) -> bool {
    let mut parts = parts.iter();
    folder.split('/').all(|name| parts.next().is_some_and(|part| matches(part, name)))
}

/// Compares names ignoring case, like the disk does. The pattern can begin or end with
/// `*`.
fn matches(name: &str, pattern: &str) -> bool {
    let (name, pattern) = (name.as_bytes(), pattern.as_bytes());
    let part = |range: Option<&[u8]>, other: &[u8]| {
        range.is_some_and(|range| range.eq_ignore_ascii_case(other))
    };
    match pattern {
        [b'*', end @ ..] => {
            part(name.len().checked_sub(end.len()).and_then(|start| name.get(start..)), end)
        }
        [start @ .., b'*'] => part(name.get(..start.len()), start),
        _ => name.eq_ignore_ascii_case(pattern),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protected(path: &str) -> bool {
        is_protected(Path::new(path))
    }

    #[test]
    fn system_and_personal_folders_are_protected() {
        for path in [
            "/",
            "/System/Library/CoreServices/Finder.app",
            "/system/library/a",
            "/System/Volumes/Data/Users/me/Downloads/a",
            "/usr/local/bin/tool",
            "/bin/sh",
            "/sbin/mount",
            "/etc",
            "/opt/homebrew/bin/git",
            "/Applications/App.app",
            "/Library/Caches/a",
            "/private/var/vm/sleepimage",
            "/private/var/db/a",
            "/private/var/folders/ab/cd/C/a",
            "/private/tmp",
            "/.fseventsd/a",
            "/Volumes/Backup/.Spotlight-V100/a",
            "/Volumes/Backup/System/a",
            "/Users/me/Library",
            "/Users/me/Library/Keychains/login.keychain-db",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.txt",
            "/Users/me/Library/CloudStorage/OneDrive/a.txt",
            "/Users/me/Library/Mail/a",
            "/Users/me/Library/Preferences/com.app.plist",
            "/Users/me/Library/Application Support/App/data.db",
            "/Users/me/Library/Application Support/App/Cache",
            "/Users/me/Library/Caches",
            "/Users/me/Library/Caches/CloudKit/a",
            "/Users/me/Library/Caches/GeoServices/a",
            "/Volumes/Data/me/.ssh/id_ed25519",
            "/Volumes/Data/me/.Trash/a",
            "/Users/me/Library/Caches/com.apple.Safari/a",
            "/Users/me/Library/Containers/com.apple.mail/Data/Library/Caches/a",
            "/Users/me/Library/Containers/com.app/Data/Documents/a",
            "/Users/me/Library/Caches/JetBrains/IntelliJIdea2025.2/LocalHistory/changes",
            "/Users/me/.ssh/id_ed25519",
            "/Users/me/.Trash/a",
            "/Users/me/backup.keychain",
            "/Volumes/Old/Users/me/Library/Keychains/a",
            "relative/file",
            "/Users/me/../../System/a",
        ] {
            assert!(protected(path), "{path}");
        }
    }

    #[test]
    fn garbage_and_personal_files_are_not() {
        for path in [
            "/private/tmp/a",
            "/private/var/folders/ab/cd/T/a",
            "/Users/me/Library/Caches/com.app/a",
            "/Users/me/Library/Logs/App/a.log",
            "/Users/me/Library/Containers/com.app/Data/Library/Caches/a",
            "/Users/me/Library/Developer/Xcode/DerivedData/App/a",
            "/Users/me/Library/Developer/Xcode/iOS DeviceSupport/17.0/a",
            "/Users/me/Library/Application Support/App/Cache/a",
            "/Users/me/Library/Application Support/Google/Chrome/Default/Code Cache/a",
            "/Users/me/Downloads/a.dmg",
            "/Users/me/code/library/target/a",
            "/Users/me/.npm/_cacache/a",
            "/Volumes/Data/films/a.mov",
        ] {
            assert!(!protected(path), "{path}");
        }
    }

    #[test]
    fn only_folders_above_garbage_are_walked() {
        for (path, leads) in [
            ("/", true),
            ("/private", true),
            ("/private/var/folders/ab", true),
            ("/private/var/db", false),
            ("/System", false),
            ("/Users/me/Library", true),
            ("/Users/me/Library/Caches", true),
            ("/Users/me/Library/Caches/com.apple.Safari", false),
            ("/Users/me/Library/Application Support/App/Default", true),
            ("/Users/me/Library/Application Support/App/a/b/c", false),
            ("/Users/me/Library/Keychains", false),
            ("/Users/me/Library/Containers/com.apple.mail", false),
        ] {
            assert_eq!(leads_to_exemption(Path::new(path)), leads, "{path}");
        }
    }

    #[test]
    fn only_folders_of_apps_may_go_to_the_trash() {
        for (path, may) in [
            ("/Applications/App.app", true),
            ("/Applications/Vendor/App.app", true),
            ("/Applications/Vendor", false),
            ("/Applications/App.app/Contents/MacOS", false),
            ("/System/Applications/Mail.app", false),
            ("/Users/me/Applications/App.app", true),
            ("/Users/me/Applications", false),
            ("/Users/me/Library/Preferences/com.app.plist", true),
            ("/Users/me/Library/Preferences/com.apple.dock.plist", false),
            ("/Users/me/Library/Preferences/ByHost", false),
            ("/Users/me/Library/Application Support/Google/Chrome", true),
            ("/Users/me/Library/Application Support/Google/Chrome/Default", false),
            ("/Users/me/Library/Application Support", false),
            ("/Users/me/Library/Application Support/AddressBook", false),
            ("/Users/me/Library/Application Support/CallHistoryDB", false),
            ("/Users/me/Library/Keychains/a", false),
            ("/Users/me/Library/Group Containers/group.com.apple.notes", false),
            ("/Users/me/Documents", false),
            ("relative", false),
        ] {
            assert_eq!(may_trash(Path::new(path)), may, "{path}");
        }
    }
}
