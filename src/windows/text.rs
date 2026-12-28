//! What the shared parts say about Windows.

pub const ABOUT: &str = "Get rid of it: a fast, safety-first disk cleaner for Windows";
pub const AFTER_HELP: &str = "Run grf without arguments to look for garbage, old files, broken apps, files of removed apps, dead registry entries or what Docker does not use, and clean up.";
pub const TARGET_HELP: &str = r"Drive or folder, such as C: or D:\Projects";
pub const DEFAULT_TARGET: &str = "C:";
pub const WITHOUT_SCREEN: &str = "`grf scan`, `grf clean`, `grf apps --list`, `grf leftovers --list`, `grf registry --list` or `grf docker --list`";

/// Shown at the top, depending on the rights of grf.
pub const FULL_ACCESS: &str = "administrator";
pub const LIMITED_ACCESS: &str = "standard user";
/// What to do about files that denied access.
pub const HOW_TO_GET_ACCESS: &str = "Run grf as administrator to remove files that denied access";
/// The same after a search that could not open some folders.
pub const HOW_TO_SEE_MORE: Option<&str> = None;
pub const NEEDS_ACCESS: &str = "they need administrator rights";

pub const NOT_IN_TRASH: &str = "Files are removed permanently, not moved to the Recycle Bin.";
pub const LEFT_OUT_OF_OLD_FILES: &str =
    "Windows, installed programs and their settings are left out.";
