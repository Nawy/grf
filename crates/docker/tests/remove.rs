mod server;

use grf_docker::{Docker, Error, Item, Kind};
use serde_json::json;
use server::{id, image, Server};

fn start() -> (Server, Docker, Vec<Item>) {
    let server = Server::start();
    let docker = server.connect().unwrap();
    let items = docker.unused().unwrap();
    (server, docker, items)
}

fn first(items: &[Item], kind: Kind) -> &Item {
    items.iter().find(|item| item.kind == kind).unwrap()
}

#[test]
fn every_kind_is_removed_and_nothing_else() {
    let (server, docker, items) = start();
    let freed: Vec<u64> = items.iter().map(|item| docker.remove(item).unwrap()).collect();
    // For the build cache, what Docker says it was.
    assert_eq!(freed, [300, 71, 900, 5, 11, 4000]);
    assert!(docker.unused().unwrap().is_empty());
    server.edit(|usage| {
        assert_eq!(usage["Images"][0]["RepoTags"], json!(["postgres:16"]));
        assert_eq!(usage["Containers"][0]["Names"], json!(["/db"]));
        assert_eq!(usage["Volumes"][0]["Name"], "db_data");
    });
    let changes = server.changes();
    assert!(changes.contains(&"DELETE /images/node:20".to_owned()), "{changes:?}");
    assert!(!changes.iter().any(|request| request.contains("force")), "{changes:?}");
}

#[test]
fn what_is_in_use_by_now_is_refused() {
    let (server, docker, items) = start();
    server.edit(|usage| {
        usage["Images"][1]["Containers"] = 1.into();
        usage["Containers"][1]["State"] = "running".into();
        usage["Volumes"][1]["UsageData"]["RefCount"] = 1.into();
    });
    let alpine = items.iter().find(|item| item.name == "alpine:3").unwrap();
    for item in [alpine, first(&items, Kind::StoppedContainer), first(&items, Kind::UnusedVolume)] {
        assert_eq!(docker.remove(item).unwrap_err().reason(), "in use", "{item:?}");
    }
}

#[test]
fn what_changed_is_not_touched() {
    let (server, docker, items) = start();
    server.edit(|usage| {
        // A build named the leftover, and another one took over a name.
        usage["Images"][0]["RepoTags"] = json!(["mine:1"]);
        usage["Images"][2]["RepoTags"] = json!(["node:lts"]);
        let newer = image('e', &["node:20"], 1, 0, 0);
        usage["Images"].as_array_mut().unwrap().push(newer);
        usage["Volumes"][1]["CreatedAt"] = "2026-02-02T00:00:00Z".into();
    });
    for kind in [Kind::UntaggedImage, Kind::UnusedImage, Kind::UnusedVolume] {
        let error = docker.remove(first(&items, kind)).unwrap_err();
        assert!(matches!(error, Error::Changed), "{kind:?}: {error:?}");
    }
    assert_eq!(server.changes(), [""; 0]);
    let now = docker.unused().unwrap();
    let is_same = |id: String| {
        let of = |items: &[Item]| items.iter().find(|item| item.id == id).unwrap().clone();
        of(&items).is_same(&of(&now))
    };
    assert!(!is_same(id('c')) && is_same(id('b')));
}
