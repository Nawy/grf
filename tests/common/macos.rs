//! Fixtures that need macOS.

use std::{
    fs::{self, File, FileTimes},
    io,
    os::{darwin::fs::FileTimesExt, unix::fs::symlink},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use grf::macos::apps::Places;

use super::{time_before, Fixture};

impl Fixture {
    /// A program that keeps running for a while when started, last touched long ago.
    pub fn program(&self, path: &str) -> PathBuf {
        let path = self.file(path, 0, 90);
        // This program itself, because macOS ends copies of its own ones, such as `sleep`.
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        age(&path, 90);
        path
    }

    /// The usual folders of apps, below the fixture.
    pub fn places(&self) -> Places {
        let folder = |name: &str| {
            let path = self.root.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        };
        Places {
            apps: vec![folder("Apps")],
            library: folder("me/Lib"),
            agents: vec![folder("Agents"), folder("me/Lib/LaunchAgents")],
            commands: vec![folder("bin")],
            plugins: vec![folder("Plug-Ins")],
            spotlight: false,
        }
    }

    /// An app that runs for a while when started.
    pub fn app(&self, name: &str, id: &str) -> PathBuf {
        let program = self.program(&format!("Apps/{name}.app/Contents/MacOS/{name}"));
        let path = program.ancestors().nth(3).unwrap().to_owned();
        let info = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <plist version="1.0"><dict>
            <key>CFBundleIdentifier</key><string>{id}</string>
            <key>CFBundleName</key><string>{name}</string>
            <key>CFBundleExecutable</key><string>{name}</string>
            </dict></plist>"#
        );
        fs::write(path.join("Contents/Info.plist"), info).unwrap();
        path
    }
}

/// Stands in for the Trash and refuses anything outside of a fixture.
pub fn fake_trash(path: &Path) -> io::Result<()> {
    assert!(path.to_str().unwrap().contains("/tmp/fixture-"), "{path:?}");
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn age(path: &Path, days: u64) {
    let time = time_before(days);
    let times = FileTimes::new().set_modified(time).set_created(time);
    File::open(path).unwrap().set_times(times).unwrap();
}

pub fn link(link: &Path, target: &Path) {
    symlink(target, link).unwrap();
}

/// Runs a program from [`Fixture::program`] until dropped. See `keeps_running`.
pub struct Running(Child);

impl Running {
    pub fn start(program: &Path) -> Running {
        Running(
            Command::new(program)
                .args(["--ignored", "--exact", "keeps_running"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Otherwise the test has shown nothing.
        let ended = self.0.try_wait().unwrap();
        assert!(ended.is_none() || std::thread::panicking(), "ended by itself: {ended:?}");
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A small disk of its own, mounted at a folder until dropped.
pub struct Disk(PathBuf);

impl Disk {
    pub fn mount(fixture: &Fixture, path: &str) -> Disk {
        let (image, folder) = (fixture.root.join("disk.dmg"), fixture.root.join(path));
        fs::create_dir_all(&folder).unwrap();
        let run = |command: &mut Command| {
            let output = command.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        run(Command::new("hdiutil")
            .args(["create", "-size", "10m", "-fs", "HFS+", "-volname", "grf-test"])
            .arg(&image));
        run(Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .args([&folder, &image]));
        Disk(folder)
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil").args(["detach", "-force"]).arg(&self.0).output();
    }
}
