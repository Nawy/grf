//! Never talks to the real Docker, only to a stand-in.
mod common;
#[path = "../crates/docker/tests/server/mod.rs"]
mod server;

use std::{
    io,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use common::Fixture;
use grf::{
    clean::Progress,
    delete::Mode,
    docker::{self, Docker, Item, Outcome},
    report,
};
use server::Server;

fn run(docker: &Docker, items: &[Item], mode: Mode, fixture: &Fixture) -> Outcome {
    docker::run(docker, items, mode, &fixture.root.join("logs"), &Progress::default()).unwrap()
}

#[test]
fn the_list_has_kinds_levels_and_sizes() {
    let server = Server::start();
    server.edit(|usage| {
        usage["Volumes"][1]["UsageData"]["Size"] = (-1).into();
        usage["Containers"][1]["Names"][0] = "/a\x1b[2Jb".into();
    });
    let docker = server.connect().unwrap();
    let print = |items: &[Item]| {
        let mut out = Vec::new();
        report::docker(docker.version(), items, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    let text = print(&docker::find(&docker).unwrap());
    for part in [
        "Docker 28.4.0",
        "Untagged images (1), Safe, 300 B: ",
        "Build cache (1), Caution, 70 B: ",
        "Unused images (2), Caution, 905 B: ",
        "     900 B  node:20 ",
        "Unused volumes (1), Review, 0 B: ",
        "   unknown  shop_data ",
    ] {
        assert!(text.contains(part), "{part:?} missing in {text}");
    }
    assert!(!text.contains('\x1b'), "names cannot control the terminal");
    assert!(print(&[]).contains("Nothing unused found"));
}

#[test]
fn a_dry_run_changes_nothing() {
    let (server, fixture) = (Server::start(), Fixture::new());
    let docker = server.connect().unwrap();
    let outcome = run(&docker, &docker::find(&docker).unwrap(), Mode::DryRun, &fixture);
    assert_eq!((outcome.removed, outcome.bytes), (6, 5286));
    assert_eq!(server.changes(), [""; 0]);
    let log = std::fs::read_to_string(&outcome.log).unwrap();
    assert!(log.contains("dry run") && log.contains("would remove"), "{log}");
}

#[test]
fn refusals_are_counted_and_logged_and_the_rest_goes() {
    let (server, fixture) = (Server::start(), Fixture::new());
    let docker = server.connect().unwrap();
    let items = docker::find(&docker).unwrap();
    server.refuse(&format!("DELETE /images/{}", server::id('b')), 409, "image is being\nused");
    server.refuse("DELETE /containers", 500, "disk error");
    server.edit(|usage| usage["Volumes"][1]["UsageData"]["RefCount"] = 1.into());
    let outcome = run(&docker, &items, Mode::Delete, &fixture);
    assert_eq!((outcome.removed, outcome.bytes), (3, 1271));
    let kept: Vec<_> = outcome.kept.clone().into_iter().collect();
    let expected = [("changed since the search", 1), ("error, see the log", 1), ("in use", 1)];
    assert_eq!(kept, expected);
    let log = std::fs::read_to_string(&outcome.log).unwrap();
    for part in
        ["removed           300", "KEPT  Unused images: alpine:3", "being used", "disk error"]
    {
        assert!(log.contains(part), "{part:?} missing in {log}");
    }
    let lines = report::docker_lines(&outcome).join("\n");
    assert!(lines.contains("Removed 3 items, about 1.24 KB"), "{lines}");
}

#[test]
fn a_dry_run_notices_changes_too() {
    let (server, fixture) = (Server::start(), Fixture::new());
    let docker = server.connect().unwrap();
    let items = docker::find(&docker).unwrap();
    server.edit(|usage| usage["Images"][1]["RepoTags"] = serde_json::json!(["other:1"]));
    let outcome = run(&docker, &items, Mode::DryRun, &fixture);
    assert_eq!((outcome.removed, outcome.kept["changed since the search"]), (5, 1));
}

#[test]
fn the_run_ends_when_docker_does() {
    let (server, fixture) = (Server::start(), Fixture::new());
    // One for the version, two for each of two searches, two for the first image.
    let left = AtomicUsize::new(7);
    let docker = Docker::connect(move || match left.load(Relaxed) {
        0 => Err(io::ErrorKind::NotFound.into()),
        count => {
            left.store(count - 1, Relaxed);
            server.open()
        }
    });
    let docker = docker.unwrap();
    let items = docker::find(&docker).unwrap();
    let outcome = run(&docker, &items, Mode::Delete, &fixture);
    assert_eq!(outcome.kept.values().sum::<usize>(), 1, "{outcome:?}");
    assert!(outcome.removed > 0 && outcome.stopped.unwrap().contains("not running"));
}

#[test]
fn it_can_be_stopped_and_needs_a_log() {
    let (server, fixture) = (Server::start(), Fixture::new());
    let docker = server.connect().unwrap();
    let items = docker::find(&docker).unwrap();
    let progress = Progress::default();
    progress.cancel.store(true, Relaxed);
    let logs = fixture.root.join("logs");
    let outcome = docker::run(&docker, &items, Mode::Delete, &logs, &progress).unwrap();
    assert_eq!((outcome.removed, outcome.stopped.as_deref()), (0, Some("stopped by you")));

    let blocked = fixture.file("blocked", 1, 0);
    assert!(docker::run(&docker, &items, Mode::Delete, &blocked, &Progress::default()).is_err());
    assert_eq!(server.changes(), [""; 0]);
}
