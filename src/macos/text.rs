//! What the shared parts say about macOS.

pub const ABOUT: &str = "Get rid of it: a fast, safety-first disk cleaner for macOS";
pub const AFTER_HELP: &str = "Run grf without arguments to look for garbage, old files, apps you no longer use, files of removed apps or what Docker does not use, and clean up.";
pub const TARGET_HELP: &str = "Disk or folder, such as / or ~/Projects";
pub const DEFAULT_TARGET: &str = "/";
pub const WITHOUT_SCREEN: &str =
    "`grf scan`, `grf clean`, `grf apps --list`, `grf leftovers --list` or `grf docker --list`";

/// Shown at the top, depending on the rights of grf.
pub const FULL_ACCESS: &str = "full disk access";
pub const LIMITED_ACCESS: &str = "limited disk access";
/// What to do about files that denied access.
pub const HOW_TO_GET_ACCESS: &str = "If macOS denied access, allow it for your terminal: System Settings > Privacy & Security > Full Disk Access";
/// The same after a search that could not open some folders.
pub const HOW_TO_SEE_MORE: Option<&str> = Some(
    "To search more folders, give your terminal Full Disk Access in System Settings > Privacy & Security",
);
pub const NEEDS_ACCESS: &str = "they need Full Disk Access";

pub const NOT_IN_TRASH: &str = "Files are removed permanently, not moved to the Trash.";
pub const LEFT_OUT_OF_OLD_FILES: &str = "macOS, apps, their data and photo libraries are left out.";
