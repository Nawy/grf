//! Whether a program that the registry mentions is still on the disk.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use crate::win;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    Present,
    /// Provably not there: a full path on a connected local drive, outside Windows.
    Missing(PathBuf),
    /// Anything else, such as an unplugged drive. The reason is for the user.
    Unknown(&'static str),
}

use Presence::{Missing, Present, Unknown};

/// Looks for a file or folder.
pub fn path(text: &str) -> Presence {
    only_if_same_for_all(text, look_for(text))
}

/// These have another value for every user, and an entry may be meant for all of them.
fn only_if_same_for_all(text: &str, presence: Presence) -> Presence {
    const OF_ONE_USER: [&str; 8] = [
        "%localappdata%",
        "%appdata%",
        "%userprofile%",
        "%homepath%",
        "%username%",
        "%onedrive",
        "%temp%",
        "%tmp%",
    ];
    let text = text.to_ascii_lowercase();
    match presence {
        Missing(_) if OF_ONE_USER.iter().any(|name| text.contains(name)) => {
            Unknown("differs from user to user")
        }
        presence => presence,
    }
}

fn look_for(text: &str) -> Presence {
    let text = expand(text.trim().trim_matches('"').trim());
    let bytes = text.as_bytes();
    if text.starts_with(r"\\") {
        return Unknown("on the network");
    }
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || !matches!(&bytes[1..3], b":\\" | b":/")
    {
        return Unknown("no full path");
    }
    if text.contains(['%', '*', '?', '"', '<', '>', '|', '\0']) {
        return Unknown("unusual path");
    }
    // Also tidies `C:/a` and `C:\\a`.
    let path: PathBuf = Path::new(&text).components().collect();
    match fs::metadata(&path) {
        Ok(_) => return Present,
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Unknown("no access"),
        Err(_) => {}
    }
    // A link to something that is gone, or a cloud file: there is still something.
    if path.symlink_metadata().is_ok() {
        return Present;
    }
    let drive = &text[..2];
    if fs::read_dir(format!("{drive}\\")).is_err() {
        return Unknown("the drive is not connected");
    }
    // Another stick or network folder may have this letter at the moment.
    if !win::is_fixed_drive(&format!("{drive}\\")) {
        return Unknown("not on a built-in drive");
    }
    if is_behind_dead_link(&path) {
        return Unknown("behind a link that leads nowhere");
    }
    if path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("WindowsApps")) {
        return Unknown("belongs to the Microsoft Store");
    }
    if is_in_windows(&path) {
        // 32-bit entries say System32 and mean SysWOW64, among other special cases.
        return Unknown("inside Windows");
    }
    // Entries of 32-bit programs may have been written with the 64-bit name or the
    // other way around.
    if other_program_files(&path).is_some_and(|other| Path::new(&other).exists()) {
        return Present;
    }
    Missing(path)
}

/// Whether the last part of the path that exists is a link to something that does not,
/// such as a folder that was moved to a drive which is not connected.
fn is_behind_dead_link(path: &Path) -> bool {
    path.ancestors()
        .find_map(|part| Some((part, part.symlink_metadata().ok()?)))
        .is_none_or(|(part, _)| fs::metadata(part).is_err())
}

/// Looks for the program that a command line starts.
pub fn command(line: &str) -> Presence {
    only_if_same_for_all(line, look_for_program(line))
}

fn look_for_program(line: &str) -> Presence {
    let line = expand(line.trim());
    if let Some(rest) = line.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((program, _)) => executable(program),
            None => Unknown("unusual command"),
        };
    }
    let first = line.split_whitespace().next().unwrap_or_default();
    if !first.is_empty() && !first.contains(['\\', '/', ':']) && is_on_search_path(first) {
        return Present;
    }
    // Without quotes, spaces may belong to the path. Windows tries every space too.
    let ends = line.match_indices(char::is_whitespace).map(|(at, _)| at).chain([line.len()]);
    let mut first_unknown = None;
    let mut missing = None;
    for end in ends {
        let candidate = &line[..end];
        match executable(candidate) {
            Present => return Present,
            Unknown(why) => first_unknown = first_unknown.or(Some(why)),
            Missing(path) => {
                // The shortest that looks like a program is the best one to show.
                if missing.is_none() && has_program_extension(candidate) {
                    missing = Some(path);
                }
            }
        }
    }
    match (missing, first_unknown) {
        // Anything after the program is an argument and says nothing about it.
        (Some(path), _) => Missing(path),
        (None, Some(why)) => Unknown(why),
        // No extension anywhere, so it is unclear where the program name ends.
        (None, None) => Unknown("unusual command"),
    }
}

/// Splits a command line into the program, which must exist or be quoted, and the rest.
pub fn split(line: &str) -> Option<(PathBuf, String)> {
    let line = expand(line.trim());
    if let Some(rest) = line.strip_prefix('"') {
        let (program, arguments) = rest.split_once('"')?;
        return Some((program.into(), arguments.trim().to_owned()));
    }
    let ends = line.match_indices(char::is_whitespace).map(|(at, _)| at).chain([line.len()]);
    let mut best = None;
    for end in ends {
        let (program, arguments) = line.split_at(end);
        let result = || Some((PathBuf::from(program), arguments.trim().to_owned()));
        if Path::new(program).is_file() {
            return result();
        }
        if best.is_none() && has_program_extension(program) {
            best = result();
        }
    }
    best
}

/// Whether Windows finds a program, such as `rundll32` or `winget`, by its name alone.
fn is_on_search_path(name: &str) -> bool {
    let system = Path::new(&windows_folder()).join("System32");
    let others = env::var_os("PATH").unwrap_or_default();
    // `winget` is a special link that only `symlink_metadata` can read.
    let exists = |path: PathBuf| path.symlink_metadata().is_ok_and(|entry| !entry.is_dir());
    [system]
        .into_iter()
        .chain(env::split_paths(&others))
        .any(|folder| exists(folder.join(name)) || exists(folder.join(format!("{name}.exe"))))
}

/// Windows also finds programs that are named without their extension.
fn executable(text: &str) -> Presence {
    let is_folder = |text: &str| Path::new(&expand(text.trim())).is_dir();
    let found = path(text);
    if found == Present && !is_folder(text) {
        return Present;
    }
    let names = ["exe", "com", "bat", "cmd"].map(|extension| format!("{text}.{extension}"));
    if names.iter().any(|name| path(name) == Present && !is_folder(name)) {
        return Present;
    }
    match found {
        // `C:\Program Files` in front of ` (x86)\...` is not the program.
        Present => Unknown("a folder, not a program"),
        found => found,
    }
}

fn has_program_extension(text: &str) -> bool {
    let extension = Path::new(text).extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["exe", "com", "bat", "cmd", "scr", "msi", "dll", "vbs", "js", "ps1"]
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension))
    })
}

/// Looks for a folder with something in it.
pub fn filled_folder(text: &str) -> Presence {
    let found = path(text);
    if found == Present {
        let folder = PathBuf::from(expand(text.trim().trim_matches('"').trim()));
        if fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_none())
            && !is_in_windows(&folder)
        {
            return only_if_same_for_all(text, Missing(folder));
        }
    }
    found
}

fn windows_folder() -> String {
    env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned()).to_ascii_lowercase()
}

pub fn is_in_windows(path: &Path) -> bool {
    Path::new(&path.to_string_lossy().to_ascii_lowercase()).starts_with(windows_folder())
}

/// The same path in the other of the two program folders.
fn other_program_files(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let native = env::var("ProgramFiles").ok()?;
    let x86 = env::var("ProgramFiles(x86)").ok()?;
    let swap = |from: &str, to: &str| {
        let start = path.get(..from.len()).filter(|start| start.eq_ignore_ascii_case(from));
        // Not `C:\Program Files (x86)` for `C:\Program Files`.
        let rest = &path[start?.len()..];
        rest.starts_with('\\').then(|| format!("{to}{rest}"))
    };
    swap(&native, &x86).or_else(|| swap(&x86, &native))
}

/// Replaces `%NAME%`. Unknown names stay as they are.
pub fn expand(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        match after.split_once('%').and_then(|(name, tail)| Some((env::var(name).ok()?, tail))) {
            Some((value, tail)) => {
                out.push_str(&value);
                rest = tail;
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_proof_counts_as_missing() {
        assert_eq!(path(r"C:\Windows"), Present);
        assert!(matches!(path(r"C:\no-such-folder\a.exe"), Missing(_)));
        for unclear in [
            "",
            "a.exe",
            r"\\server\share\a.exe",
            r"C:\Windows\System32\no-such.dll",
            r"%NO_SUCH_VARIABLE%\a.exe",
            r"C:\no-such\*.exe",
            r"\no-such\a.exe",
            "steam://run/1",
        ] {
            assert!(matches!(path(unclear), Unknown(_)), "{unclear}");
        }
        let free =
            (b'D'..=b'Z').map(char::from).find(|drive| !Path::new(&format!("{drive}:\\")).exists());
        let unplugged = path(&format!(r"{}:\Games\game.exe", free.unwrap()));
        assert_eq!(unplugged, Unknown("the drive is not connected"));
    }

    #[test]
    fn the_other_program_folder_is_tried_in_any_case() {
        let other = other_program_files(Path::new(r"c:\program files\App\a.exe")).unwrap();
        assert_eq!(other, format!(r"{}\App\a.exe", env::var("ProgramFiles(x86)").unwrap()));
        assert!(other_program_files(Path::new(r"C:\Program FilesX\a.exe")).is_none());
        let back = other_program_files(Path::new(&other)).unwrap();
        assert_eq!(back, format!(r"{}\App\a.exe", env::var("ProgramFiles").unwrap()));
    }

    #[test]
    fn slashes_do_not_matter() {
        let tidy = Missing(r"C:\no such\a.exe".into());
        assert_eq!(path("C:/no such//a.exe"), tidy);
        assert_eq!(path(r"C:\\no such\\a.exe"), tidy);
    }

    #[test]
    fn commands_are_split_like_windows_does() {
        let missing = |line: &str, program: &str| {
            assert_eq!(command(line), Missing(program.into()), "{line}");
        };
        missing(r#""C:\no such\a.exe" /x "C:\Windows""#, r"C:\no such\a.exe");
        missing(r"C:\no such\a.exe /x", r"C:\no such\a.exe");
        missing("C:\\no such\\a.exe -open \"%1\"", r"C:\no such\a.exe");
        missing(r"C:\no such\a (1).exe", r"C:\no such\a (1).exe");
        missing(r"%ProgramFiles%\no such\a.exe", &expand(r"%ProgramFiles%\no such\a.exe"));
        // Its beginning, `C:\Program Files`, exists.
        missing(
            r"C:\Program Files (x86)\no such\a.exe /x",
            r"C:\Program Files (x86)\no such\a.exe",
        );
        let shell = expand(r"%SystemRoot%\System32\cmd");
        for present in [
            &shell,
            &format!("{shell} /c x"),
            &format!("\"{shell}.exe\" /c"),
            "rundll32 a,b",
            "powershell -c x",
        ] {
            assert_eq!(command(present), Present, "{present}");
        }
        for unclear in [
            "",
            "\"C:\\no-such\\a.exe",
            r"C:\no such\folder x",
            "no-such-tool /x",
            "\"C:\\Windows\" /x",
            r"%LOCALAPPDATA%\no such\a.exe",
            r"%OneDrive%\no such\a.exe",
        ] {
            assert!(matches!(command(unclear), Unknown(_)), "{unclear}");
        }
    }
}
