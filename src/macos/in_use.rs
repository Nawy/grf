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
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let Ok(output) = output else { return InUse::default() };
        // It also reports failure if it could not look at some program of another user.
        let lines = output.stdout.split(|byte| *byte == b'\n');
        let paths = lines.filter_map(|line| line.strip_prefix(b"n"));
        let paths = paths.filter(|path| path.starts_with(b"/"));
        InUse::from_paths(paths.map(|path| PathBuf::from(OsStr::from_bytes(path))))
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

#[cfg(test)]
mod tests {
    use super::*;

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
