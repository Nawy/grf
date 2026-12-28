//! What programs are using.

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    ops::Bound::{Included, Unbounded},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// macOS lets anyone delete an open file, so this has to be asked for. It is a snapshot
/// of everything that programs of the user have open, run or work in.
#[derive(Debug, Default)]
pub struct InUse {
    /// `None` if that is unknown, so that everything counts as in use.
    paths: Option<BTreeSet<PathBuf>>,
}

impl InUse {
    pub fn now() -> InUse {
        // Without waiting for network disks, and names only, each on a line after an `n`.
        let output = Command::new("/usr/sbin/lsof")
            .args(["-w", "-n", "-P", "-b", "-F", "n"])
            // Otherwise it depends on the terminal which letters are escaped.
            .env("LC_ALL", "en_US.UTF-8")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let Ok(output) = output else { return InUse::default() };
        // A list that was cut off would make files look free.
        if output.status.code().is_none() {
            return InUse::default();
        }
        // It also reports failure if it could not look at some program of another user.
        let lines = output.stdout.split(|byte| *byte == b'\n');
        let paths = lines.filter_map(|line| line.strip_prefix(b"n"));
        let paths = paths.filter(|path| path.starts_with(b"/"));
        InUse::from_paths(paths.flat_map(names).map(|path| OsStr::from_bytes(&path).into()))
    }

    /// At least this program itself is running, so an empty list means that it failed.
    pub fn from_paths(paths: impl Iterator<Item = PathBuf>) -> InUse {
        let paths: BTreeSet<PathBuf> = paths.collect();
        InUse { paths: (!paths.is_empty()).then_some(paths) }
    }

    /// Whether a program uses this file.
    pub fn has(&self, file: &Path) -> bool {
        self.paths.as_ref().is_none_or(|paths| paths.contains(file))
    }

    /// Whether any program uses this folder or something in it. `check` can end the
    /// search early.
    pub fn any_below<E>(
        &self,
        folder: &Path,
        check: impl Fn() -> Result<(), E>,
    ) -> Result<bool, E> {
        check()?;
        Ok(self.is_used(folder))
    }

    /// Whether any program uses this folder or something in it.
    pub fn is_used(&self, folder: &Path) -> bool {
        let Some(paths) = &self.paths else { return true };
        // Paths are ordered by their parts, so whatever is below comes right after.
        let mut from = paths.range::<Path, _>((Included(folder), Unbounded));
        from.next().is_some_and(|path| path.starts_with(folder))
    }
}

/// What a name printed by `lsof` can stand for. It escapes what a terminal may not show,
/// but `^A` can be a control character or just these two.
fn names(printed: &[u8]) -> Vec<Vec<u8>> {
    let plain = unescape(printed, false);
    let with_control = unescape(printed, true);
    if plain == with_control {
        vec![plain]
    } else {
        vec![plain, with_control]
    }
}

fn unescape(printed: &[u8], has_control: bool) -> Vec<u8> {
    let mut name = Vec::with_capacity(printed.len());
    let mut rest = printed;
    while let Some((&first, after)) = rest.split_first() {
        let hex = |digits: &[u8]| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok();
        let (byte, length) = match (first, after) {
            (b'\\', [b'x', high, low, ..]) => match hex(&[*high, *low]) {
                Some(byte) => (byte, 4),
                None => (first, 1),
            },
            (b'\\', [b'\\', ..]) => (b'\\', 2),
            (b'\\', [b'b', ..]) => (0x08, 2),
            (b'\\', [b'f', ..]) => (0x0c, 2),
            (b'\\', [b'n', ..]) => (b'\n', 2),
            (b'\\', [b'r', ..]) => (b'\r', 2),
            (b'\\', [b't', ..]) => (b'\t', 2),
            (b'^', [letter @ b'?'..=b'_', ..]) if has_control => (letter ^ 0x40, 2),
            _ => (first, 1),
        };
        name.push(byte);
        rest = &rest[length..];
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusual_names_are_recognized() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let names =
            ["Übersicht", "a\\b", "a\tb", "a\nb", "a\x1bb", "a^Ab", "a\u{200b}b", "😀", "Icon\r"];
        let files = names.map(|name| {
            let path = folder.join(name);
            (std::fs::File::create(&path).unwrap(), path)
        });
        let in_use = InUse::now();
        for (_open, path) in &files {
            assert!(in_use.has(path), "{path:?}");
        }
        assert!(!in_use.has(&folder.join("other")));
    }

    #[test]
    fn a_folder_is_used_with_anything_in_it() {
        let paths = ["/a/b/c", "/a/b c", "/x"].map(PathBuf::from);
        let in_use = InUse::from_paths(paths.into_iter());
        for (path, used) in
            [("/a", true), ("/a/b", true), ("/a/b/c", true), ("/a/b/c/d", false), ("/a/bb", false)]
        {
            assert_eq!(in_use.is_used(Path::new(path)), used, "{path}");
        }
        assert!(in_use.has(Path::new("/x")) && !in_use.has(Path::new("/a")));
    }

    #[test]
    fn without_an_answer_everything_is_in_use() {
        let unknown = InUse::from_paths(std::iter::empty());
        assert!(unknown.has(Path::new("/a")) && unknown.is_used(Path::new("/a")));
    }
}
