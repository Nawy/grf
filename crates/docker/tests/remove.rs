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

#[test]
fn what_was_used_in_the_meantime_is_not_what_the_user_saw() {
    let (server, docker, items) = start();
    server.edit(|usage| {
        usage["Containers"][1]["Started"] = "2026-03-03T00:00:00Z".into();
        usage["Volumes"][1]["UsageData"]["Size"] = 4001.into();
        // Only says that another image shares more by now.
        usage["Images"][0]["SharedSize"] = 900.into();
    });
    let now = docker.unused().unwrap();
    let is_same = |kind| first(&items, kind).is_same(first(&now, kind));
    assert!(!is_same(Kind::StoppedContainer) && !is_same(Kind::UnusedVolume));
    assert!(is_same(Kind::UntaggedImage));
    let error = docker.remove(first(&items, Kind::StoppedContainer)).unwrap_err();
    assert!(matches!(error, Error::Changed), "{error:?}");
    assert_eq!(server.changes(), [""; 0]);
}

#[test]
fn every_way_to_write_names_is_understood() {
    let server = Server::start();
    let digest = format!("alpine@{}", id('9'));
    server.edit(|usage| {
        usage["Images"] = json!([
            image('1', &["docker.io/library/alpine:3", "docker.io/me/a:1", &digest], 1, 0, 0),
            image('2', &["docker.io/library/node:20"], 1, 0, 0),
            image('3', &[&digest], 1, 0, 0),
        ]);
    });
    let docker = server.connect().unwrap();
    let items = docker.unused().unwrap();
    let images: Vec<_> = items.iter().filter(|item| item.kind == Kind::UnusedImage).collect();
    let names: Vec<_> = images.iter().map(|item| &*item.name).collect();
    assert_eq!(names, ["alpine:3", &*digest, "node:20"]);
    assert_eq!(images[0].detail, "also me/a:1");
    // Docker writes the names differently when asked for one image.
    server.edit(|usage| usage["Images"][0]["RepoTags"] = json!(["me/a:1", "alpine:3"]));
    for item in &images {
        docker.remove(item).unwrap();
    }
    server.edit(|usage| assert_eq!(usage["Images"], json!([])));
    // One name: by ID, so that another image with that name by now would be safe.
    assert!(!server.changes().iter().any(|request| request.contains("node")));
}

#[test]
fn an_image_that_goes_with_its_first_name_counts_as_removed() {
    let (server, docker, items) = start();
    server.refuse("DELETE /images/node:20", 404, "no such image");
    server.refuse(&format!("DELETE /images/{}", id('c')), 404, "no such image");
    let node = items.iter().find(|item| item.name == "node:20").unwrap();
    assert_eq!(docker.remove(node).unwrap(), 900);
}
