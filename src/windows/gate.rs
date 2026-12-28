//! The immutable deny-list. Nothing in here is configurable, on purpose.
//!
//! The gate is a pure function of the path. It does not resolve links or short
//! names; callers pass real paths.

use std::path::Path;

/// Folders in the root of any drive that are never touched.
const PROTECTED_ROOT_FOLDERS: &[&str] = &[
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "Program Files (Arm)",
    "WindowsApps",
    "Boot",
    "EFI",
    "Recovery",
    "System Volume Information",
    "$Recycle.Bin",
    "$WinREAgent",
    "$Windows.~BT",
    "$Windows.~WS",
    "$SysReset",
    "Config.Msi",
];

/// Files in the root of any drive that are never touched.
const PROTECTED_ROOT_FILES: &[&str] = &[
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "bootmgr",
    "BOOTNXT",
    "BOOTSECT.BAK",
    "DumpStack.log",
    "DumpStack.log.tmp",
];

/// Registry hives and their transaction logs, protected wherever they are.
const PROTECTED_NAME_PREFIXES: &[&str] = &["ntuser.dat", "usrclass.dat"];

/// Folders inside `X:\Windows` whose *contents* may be removed.
const EXEMPT_FOLDERS: &[&[&str]] = &[
    &["Windows", "Temp"],
    &["Windows", "SoftwareDistribution", "Download"],
    &["Windows", "SoftwareDistribution", "DeliveryOptimization"],
    &["Windows", "Minidump"],
    &["Windows", "LiveKernelReports"],
    &["Windows", "Installer", "$PatchCache$"],
    &[
        "Windows",
        "ServiceProfiles",
        "NetworkService",
        "AppData",
        "Local",
        "Microsoft",
        "Windows",
        "DeliveryOptimization",
        "Cache",
    ],
];

/// Single files inside `X:\Windows` that may be removed.
const EXEMPT_FILES: &[&[&str]] = &[&["Windows", "MEMORY.DMP"]];

/// Whether `path` must never be deleted. Anything the gate does not understand
/// (relative, network, containing `..` or a stream name) counts as protected.
pub fn is_protected(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let Some(parts) = components(&text) else { return true };
    let Some(first) = parts.first() else { return true };

    if parts.iter().any(|part| is_protected_name(part)) {
        return true;
    }
    if EXEMPT_FOLDERS.iter().any(|folder| parts.len() > folder.len() && starts_with(&parts, folder))
        || EXEMPT_FILES.iter().any(|file| parts.len() == file.len() && starts_with(&parts, file))
    {
        return false;
    }
    PROTECTED_ROOT_FOLDERS.iter().chain(PROTECTED_ROOT_FILES).any(|name| same(first, name))
}

/// Whether an app may own this file or folder as a whole, so that it can be moved to the
/// Recycle Bin. Unlike [`is_protected`] this allows single folders of programs.
pub fn may_recycle(path: &Path) -> bool {
    const OF_WINDOWS: &[&str] = &["Common Files", "WindowsApps", "ModifiableWindowsApps", "dotnet"];
    let text = path.to_string_lossy();
    let Some(parts) = components(&text) else { return false };
    if parts.iter().any(|part| is_protected_name(part)) {
        return false;
    }
    let is = |index: usize, name: &str| parts.get(index).is_some_and(|part| same(part, name));
    let is_of_windows = |index: usize| {
        let name = parts.get(index).copied().unwrap_or_default().to_ascii_lowercase();
        OF_WINDOWS.iter().any(|own| same(&name, own))
            || ["windows", "internet explorer"].iter().any(|own| name.starts_with(own))
    };
    if ["Program Files", "Program Files (x86)", "Program Files (Arm)"].iter().any(|p| is(0, p)) {
        return parts.len() >= 2 && !is_of_windows(1);
    }
    if is_protected(path) || is(0, "Windows") || is(0, "Windows.old") {
        return false;
    }
    if is(0, "ProgramData") {
        return parts.len() >= 2 && (!is(1, "Microsoft") || is_shortcut(&parts[1..]));
    }
    if is(0, "Users") {
        // `Users\me\AppData\Local\App`, or `Users\me\.app`.
        return if is(2, "AppData") {
            let is_known = ["Local", "LocalLow", "Roaming"].iter().any(|name| is(3, name));
            let is_programs = parts.len() == 5 && is(4, "Programs");
            let is_allowed = !is(4, "Microsoft") || is_shortcut(&parts[4..]);
            parts.len() >= 5 && is_known && !is_programs && is_allowed
        } else {
            parts.len() >= 4 || parts.len() == 3 && parts[2].starts_with('.')
        };
    }
    !parts.is_empty()
}

fn is_shortcut(parts: &[&str]) -> bool {
    const MENU: &[&str] = &["Microsoft", "Windows", "Start Menu", "Programs"];
    parts.len() > MENU.len() && starts_with(parts, MENU)
}

/// Whether a protected folder still has to be walked because removable content
/// lies at or below it.
pub fn leads_to_exemption(folder: &Path) -> bool {
    let text = folder.to_string_lossy();
    let Some(parts) = components(&text) else { return false };
    EXEMPT_FOLDERS
        .iter()
        .chain(EXEMPT_FILES)
        .any(|exempt| parts.len() <= exempt.len() && starts_with(exempt, &parts))
}

/// Whether a file name is protected regardless of its folder.
pub fn is_protected_name(name: &str) -> bool {
    PROTECTED_NAME_PREFIXES.iter().any(|prefix| {
        name.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    })
}

/// Splits `X:\a\b` (or `\\?\X:\a\b`) into `[a, b]`; `None` for any other shape.
fn components(path: &str) -> Option<Vec<&str>> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let rest = path.strip_prefix(|c: char| c.is_ascii_alphabetic())?.strip_prefix(':')?;
    let rest = rest.strip_prefix(['\\', '/'])?;
    let parts: Vec<&str> = rest.split(['\\', '/']).filter(|part| !part.is_empty()).collect();
    let suspicious = parts.iter().any(|part| matches!(*part, "." | "..") || part.contains(':'));
    (!suspicious).then_some(parts)
}

fn starts_with(path: &[&str], prefix: &[&str]) -> bool {
    path.len() >= prefix.len() && path.iter().zip(prefix).all(|(a, b)| same(a, b))
}

/// Compares names like Win32 does: ignoring case and trailing dots and spaces.
fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(b.trim_end_matches(['.', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protected(path: &str) -> bool {
        is_protected(Path::new(path))
    }

    #[test]
    fn system_paths_are_protected() {
        for path in [
            r"C:\Windows\System32\kernel32.dll",
            r"C:\Windows\SysWOW64\user32.dll",
            r"C:\Windows\WinSxS\amd64_x\a.dll",
            r"C:\Windows\Boot\EFI\bootmgfw.efi",
            r"C:\EFI\Microsoft\Boot\BCD",
            r"C:\Program Files\App\app.exe",
            r"C:\Program Files (x86)\App\app.exe",
            r"C:\pagefile.sys",
            r"C:\hiberfil.sys",
            r"C:\swapfile.sys",
            r"C:\Users\Dev\NTUSER.DAT",
            r"C:\Users\Dev\ntuser.dat.LOG1",
            r"C:\Users\Dev\AppData\Local\Microsoft\Windows\UsrClass.dat",
            r"C:\Windows.old\Users\Dev\NTUSER.DAT",
            r"C:\Windows",
            r"C:\Windows\explorer.exe",
        ] {
            assert!(protected(path), "{path}");
        }
    }

    #[test]
    fn protection_ignores_case_drive_prefix_and_trailing_dots() {
        for path in [
            r"c:\WINDOWS\system32\a.dll",
            r"D:\Windows\System32\a.dll",
            r"\\?\C:\Windows\System32\a.dll",
            r"C:/Windows/System32/a.dll",
            r"C:\Windows.\System32\a.dll",
            r"C:\\Windows\System32\a.dll",
        ] {
            assert!(protected(path), "{path}");
        }
    }

    #[test]
    fn unclear_paths_are_protected() {
        for path in [
            "",
            "file.txt",
            r"C:",
            r"C:\",
            r"C:file.txt",
            r"\\server\share\a.tmp",
            r"\\?\UNC\server\share\a.tmp",
            r"\\?\Volume{1}\a.tmp",
            r"C:\Windows\Temp\..\System32\a.dll",
            r"C:\Users\Dev\a.txt:stream",
        ] {
            assert!(protected(path), "{path}");
        }
    }

    #[test]
    fn exempt_contents_are_removable_but_their_folder_is_not() {
        for folder in [
            r"C:\Windows\Temp",
            r"C:\Windows\SoftwareDistribution\Download",
            r"C:\Windows\Installer\$PatchCache$",
            r"C:\Windows\Minidump",
        ] {
            assert!(protected(folder), "{folder}");
            assert!(!protected(&format!(r"{folder}\x\a.tmp")), "{folder}");
        }
        assert!(!protected(r"C:\Windows\MEMORY.DMP"));
        assert!(protected(r"C:\Windows\MEMORY.DMP\x"));
        assert!(protected(r"C:\Windows\Temporary\a.tmp"));
        assert!(protected(r"C:\Windows\Installer\a.msi"));
    }

    #[test]
    fn ordinary_paths_are_not_protected() {
        for path in [
            r"C:\Users\Dev\Downloads\a.iso",
            r"C:\Windows.old\Windows\System32\a.dll",
            r"D:\Projects\Windows\a.txt",
            r"D:\pagefile.sys.txt",
        ] {
            assert!(!protected(path), "{path}");
        }
    }

    #[test]
    fn only_single_folders_of_apps_may_be_recycled() {
        for path in [
            r"C:\Program Files\App",
            r"C:\Program Files (x86)\Maker\App",
            r"C:\ProgramData\App",
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\App.lnk",
            r"C:\Users\Dev\AppData\Local\App",
            r"C:\Users\Dev\AppData\Local\Programs\App",
            r"C:\Users\Dev\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\App",
            r"C:\Users\Dev\.app",
            r"C:\Users\Dev\Documents\App",
            r"D:\Games\App",
            r"D:\App",
        ] {
            assert!(may_recycle(Path::new(path)), "{path}");
        }
        for path in [
            r"C:\",
            r"App",
            r"\\server\share\App",
            r"C:\Windows\Temp\App",
            r"C:\Windows\App",
            r"C:\Program Files",
            r"C:\Program Files\Common Files\App",
            r"C:\Program Files\WindowsApps\App",
            r"C:\Program Files\Windows Defender",
            r"C:\Program Files\App\..\Windows NT",
            r"C:\ProgramData",
            r"C:\ProgramData\Microsoft\App",
            r"C:\Users",
            r"C:\Users\Dev",
            r"C:\Users\Dev\Documents",
            r"C:\Users\Dev\AppData",
            r"C:\Users\Dev\AppData\Local",
            r"C:\Users\Dev\AppData\Local\Programs",
            r"C:\Users\Dev\AppData\Roaming\Microsoft",
            r"C:\Users\Dev\AppData\Roaming\Microsoft\Windows\Start Menu\Programs",
            r"C:\Windows.old\Users\Dev\App",
        ] {
            assert!(!may_recycle(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn only_ancestors_of_exemptions_are_walked() {
        for path in [r"C:\Windows", r"C:\Windows\SoftwareDistribution", r"C:\Windows\Temp"] {
            assert!(leads_to_exemption(Path::new(path)), "{path}");
        }
        for path in [r"C:\Windows\System32", r"C:\Program Files", r"C:\Windows\Temp\x"] {
            assert!(!leads_to_exemption(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn non_ascii_names_do_not_panic() {
        assert!(!protected("C:\\Users\\Иван\\файлфайл.bin"));
    }
}
