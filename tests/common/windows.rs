//! Fixtures that need Windows.

use std::{
    fs::{self, File, FileTimes, OpenOptions},
    io,
    os::windows::fs::{FileTimesExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use grf::windows::{
    files::Places,
    records::Registry,
    registry::{Key, Value},
};

use super::{time_before, Fixture};

impl Fixture {
    /// A program that keeps running for a while when started, last touched long ago.
    pub fn program(&self, path: &str) -> PathBuf {
        let path = self.file(path, 0, 90);
        let ping = Path::new(&std::env::var("SystemRoot").unwrap()).join(r"System32\ping.exe");
        fs::write(&path, fs::read(ping).unwrap()).unwrap();
        age(&path, 90);
        path
    }

    /// An empty registry of its own.
    pub fn registry(&self) -> Registry {
        let hive = Key::private(&self.root.join("registry.hiv")).unwrap();
        let [machine, user] = ["machine", "user"].map(|name| hive.create(name).unwrap());
        Registry { machine, user }
    }

    /// The usual folders of apps, below the fixture.
    pub fn places(&self) -> Places {
        let folder = |name: &str| {
            fs::create_dir_all(self.root.join(name)).unwrap();
            PathBuf::from(self.text(name))
        };
        Places {
            programs: vec![folder("Programs")],
            data: vec![folder(r"me\Roaming"), folder(r"me\Local"), folder("AllUsers")],
            menus: vec![folder("Menu")],
            dumps: Some(folder(r"me\Local\CrashDumps")),
            profile: Some(folder("me")),
            documents: vec![folder(r"me\Documents")],
            search_path: vec![folder("Tools")],
        }
    }

    /// A path inside the fixture as programs write it.
    pub fn text(&self, path: &str) -> String {
        plain(&self.root.join(path)).to_owned()
    }
}

/// Creates a key with text values.
pub fn key(root: &Key, path: &str, values: &[(&str, &str)]) -> Key {
    let key = root.create(path).unwrap();
    for (name, text) in values {
        key.set(&Value::text(name, text)).unwrap();
    }
    key
}

/// Stands in for the Recycle Bin and refuses anything outside of a fixture.
pub fn fake_recycle(path: &Path) -> io::Result<()> {
    assert!(path.to_str().unwrap().contains(r"\tmp\fixture-"), "{path:?}");
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn age(path: &Path, days: u64) {
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    // For links: the link itself.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let time = time_before(days);
    let file: File = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .unwrap();
    file.set_times(FileTimes::new().set_modified(time).set_created(time)).unwrap();
}

/// Marks a file like one whose content is only in the cloud.
pub fn make_online_only(path: &Path) {
    let status = Command::new("attrib").arg("+O").arg(plain(path)).status();
    assert!(status.unwrap().success());
}

fn plain(path: &Path) -> &str {
    path.to_str().unwrap().trim_start_matches(r"\\?\")
}

/// Junctions need no privileges, unlike symlinks.
pub fn junction(link: &Path, target: &Path) {
    let output =
        Command::new("cmd").args(["/c", "mklink", "/J", plain(link), plain(target)]).output();
    assert!(output.unwrap().status.success());
}

/// Runs a program from [`Fixture::program`] until dropped.
pub struct Running(Child);

impl Running {
    pub fn start(program: &Path) -> Running {
        let plain = program.to_str().unwrap().trim_start_matches(r"\\?\");
        let args = ["-n", "60", "127.0.0.1"];
        Running(Command::new(plain).args(args).stdout(Stdio::null()).spawn().unwrap())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
