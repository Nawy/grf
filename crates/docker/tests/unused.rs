mod server;

use grf_docker::{Error, Item, Kind};
use serde_json::{json, Value};
use server::{container, id, image, usage, volume, Server};

fn unused(usage: Value) -> Vec<Item> {
    let server = Server::start();
    server.set_usage(usage);
    server.connect().unwrap().unused().unwrap()
}

fn names(items: &[Item]) -> Vec<(Kind, &str)> {
    items.iter().map(|item| (item.kind, &*item.name)).collect()
}

#[test]
fn everything_unused_is_found_by_kind_and_the_largest_first() {
    let items = unused(usage());
    let found: Vec<_> =
        items.iter().map(|item| (item.kind, &*item.name, item.size, &*item.detail)).collect();
    assert_eq!(
        found,
        [
            (Kind::UntaggedImage, "aaaaaaaaaaaa", Some(300), ""),
            (Kind::BuildCache, "Build cache", Some(70), "2 records"),
            (Kind::UnusedImage, "node:20", Some(900), "also node:lts"),
            (Kind::UnusedImage, "alpine:3", Some(5), ""),
            (Kind::StoppedContainer, "old-db", Some(11), "postgres:16, Exited (0) 2 weeks ago"),
            (Kind::UnusedVolume, "shop_data", Some(4000), "of the project shop"),
        ]
    );
}

#[test]
fn what_any_container_or_image_needs_is_not_listed() {
    let mut usage = usage();
    // Known to be used although no container in the list says so.
    usage["Images"] = json!([
        image('1', &["counted:1"], 1, 0, 1),
        image('2', &["base:1"], 1, 0, 0),
        image('3', &["running:1"], 1, 0, 0),
        image('4', &["stopped:1"], 1, 0, 0),
        image('5', &["child:1"], 1, 0, 0),
    ]);
    usage["Images"][4]["ParentId"] = id('2').into();
    let states = ["running", "paused", "restarting", "removing", "exited", "created", "dead"];
    usage["Containers"] =
        states.iter().map(|state| container(state, "x", '3', state)).collect::<Vec<_>>().into();
    usage["Containers"][4]["ImageID"] = id('4').into();
    usage["Volumes"] = json!([
        volume("used", 1, 1),
        volume("unknown", 1, -1),
        { "Name": "server", "Driver": "nfs", "UsageData": { "Size": -1, "RefCount": 0 } },
        { "Name": "no-usage", "Driver": "local", "UsageData": null },
    ]);
    usage["BuildCache"] = json!([{ "InUse": true, "Shared": false, "Size": 1 }]);
    assert_eq!(
        names(&unused(usage)),
        [
            (Kind::UnusedImage, "child:1"),
            (Kind::StoppedContainer, "created"),
            (Kind::StoppedContainer, "dead"),
            (Kind::StoppedContainer, "exited"),
        ]
    );
}

#[test]
fn an_image_known_by_its_digest_is_no_leftover() {
    let mut usage = usage();
    let mut pinned = image('1', &[], 10, -1, -1);
    pinned["RepoDigests"] = json!([format!("tool@{}", id('9'))]);
    let mut old_style = image('2', &["<none>:<none>"], 10, 4, 0);
    old_style["RepoDigests"] = json!(["<none>@<none>"]);
    usage["Images"] = json!([pinned, old_style]);
    let items = unused(usage);
    assert_eq!((items[0].kind, items[0].size), (Kind::UntaggedImage, Some(6)));
    let pinned = items.iter().find(|item| item.kind == Kind::UnusedImage).unwrap();
    assert!(pinned.name.starts_with("tool@sha256:"));
    assert_eq!(pinned.size, Some(10));
}

#[test]
fn an_empty_docker_is_fine_but_a_missing_list_is_not() {
    let empty = json!({ "Images": null, "Containers": [], "Volumes": null, "BuildCache": null });
    assert!(unused(empty).is_empty());
    let server = Server::start();
    // As of API 1.53.
    server.set_usage(json!({ "ImageUsage": {} }));
    let error = server.connect().unwrap().unused().unwrap_err();
    assert!(matches!(error, Error::Unexpected(_)), "{error:?}");
}

#[test]
fn with_an_image_mounted_into_a_container_no_image_is_listed() {
    let mut usage = usage();
    usage["Containers"][0]["Mounts"] = json!([{ "Type": "image", "Source": "tool:latest" }]);
    let kinds: Vec<_> = unused(usage).iter().map(|item| item.kind).collect();
    assert_eq!(kinds, [Kind::BuildCache, Kind::StoppedContainer, Kind::UnusedVolume]);
}

#[test]
fn a_damaged_layer_does_not_hide_everything() {
    let server = Server::start();
    let docker = server.connect().unwrap();
    let before = docker.unused().unwrap();
    server.damage();
    assert_eq!(docker.unused().unwrap(), before);
}
