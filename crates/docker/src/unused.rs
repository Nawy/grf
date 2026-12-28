//! Decides what nobody uses.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer};

use crate::{http::escape, parse, Docker, Error, Result};

/// In display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Has no name any more, usually because a newer build took it.
    UntaggedImage,
    /// All unused records together.
    BuildCache,
    /// Has a name, but no container.
    UnusedImage,
    StoppedContainer,
    UnusedVolume,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::UntaggedImage,
        Kind::BuildCache,
        Kind::UnusedImage,
        Kind::StoppedContainer,
        Kind::UnusedVolume,
    ];
}

/// Something that can be removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// What Docker calls it. Empty for the build cache.
    pub id: String,
    pub name: String,
    pub detail: String,
    /// Space that is freed at least, if Docker knows.
    pub size: Option<u64>,
    /// All names of an image, when a volume was created, or when a container last ran.
    /// Tells whether it is still the same.
    pub(crate) marks: Vec<String>,
}

impl Item {
    /// Whether this is what the user saw.
    pub fn is_same(&self, other: &Item) -> bool {
        // These hold data, and another size means other data. The size of an image only
        // says how much others share, and the build cache is a sum.
        let holds_data = matches!(self.kind, Kind::StoppedContainer | Kind::UnusedVolume);
        (self.kind, &self.id, &self.marks) == (other.kind, &other.id, &other.marks)
            && (!holds_data || self.size == other.size)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Usage {
    // Must be there: without them, nothing would look unused or everything would.
    #[serde(deserialize_with = "list")]
    images: Vec<Image>,
    #[serde(deserialize_with = "list")]
    containers: Vec<Container>,
    #[serde(deserialize_with = "list")]
    volumes: Vec<Volume>,
    #[serde(default, deserialize_with = "list")]
    build_cache: Vec<Record>,
}

/// Docker writes some empty lists as `null`.
pub(crate) fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    from: D,
) -> std::result::Result<Vec<T>, D::Error> {
    Ok(Option::deserialize(from)?.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Image {
    id: String,
    #[serde(default)]
    parent_id: String,
    #[serde(default, deserialize_with = "list")]
    repo_tags: Vec<String>,
    #[serde(default, deserialize_with = "list")]
    repo_digests: Vec<String>,
    size: i64,
    /// -1 if unknown.
    shared_size: i64,
    /// -1 if unknown.
    containers: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Container {
    id: String,
    #[serde(default, deserialize_with = "list")]
    names: Vec<String>,
    image: String,
    #[serde(rename = "ImageID")]
    image_id: String,
    state: String,
    #[serde(default)]
    status: String,
    /// What it wrote itself. Left out if that is nothing.
    #[serde(default)]
    size_rw: i64,
    #[serde(default, deserialize_with = "list")]
    mounts: Vec<Mount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mount {
    #[serde(default, rename = "Type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Volume {
    name: String,
    driver: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    labels: Option<std::collections::HashMap<String, String>>,
    usage_data: Option<VolumeUsage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VolumeUsage {
    /// -1 if unknown.
    size: i64,
    /// Containers that have it, running or not. -1 if unknown.
    ref_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Record {
    #[serde(default)]
    in_use: bool,
    /// Also part of an image, so removing the record frees nothing.
    #[serde(default)]
    shared: bool,
    size: i64,
}

impl Docker {
    /// Everything that can be removed, by kind and the largest first. Takes a while if
    /// there are big volumes, because Docker has to measure them.
    pub fn unused(&self) -> Result<Vec<Item>> {
        let usage = self.usage()?;
        let mut items = Vec::new();
        for mut item in usage.unused() {
            if item.kind == Kind::StoppedContainer {
                match self.last_run(&item.id) {
                    Ok(times) => item.marks = times,
                    // Gone in the meantime.
                    Err(Error::Refused { status: 404, .. }) => continue,
                    Err(error) => return Err(error),
                }
            }
            items.push(item);
        }
        items.sort_by(|a, b| (a.kind, b.size, &a.name).cmp(&(b.kind, a.size, &b.name)));
        Ok(items)
    }

    fn usage(&self) -> Result<Usage> {
        match self.request("GET", "/system/df") {
            // It measures every layer, so a single damaged one makes all of it fail. The
            // parts still work, and the list of images has all but the total. It does not
            // count containers, but those are compared by image anyway.
            Err(Error::Refused { status: 500.., .. }) => {
                let others = "/system/df?type=container&type=volume&type=build-cache";
                let mut usage: Usage = parse(&self.request("GET", others)?)?;
                usage.images = parse(&self.request("GET", "/images/json?shared-size=1")?)?;
                Ok(usage)
            }
            answer => parse(&answer?),
        }
    }

    /// When a container was started and when it ended. Differs if it ran again.
    pub(crate) fn last_run(&self, id: &str) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Details {
            state: State,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct State {
            started_at: String,
            finished_at: String,
        }
        let path = format!("/containers/{}/json", escape(id));
        let Details { state } = parse(&self.request("GET", &path)?)?;
        Ok(vec![state.started_at, state.finished_at])
    }
}

impl Usage {
    fn unused(self) -> Vec<Item> {
        let of_containers: HashSet<&str> =
            self.containers.iter().map(|container| &*container.image_id).collect();
        let parents: HashSet<&str> = self.images.iter().map(|image| &*image.parent_id).collect();
        // Docker neither counts these nor tells which image it is: only a name, which may
        // belong to another image by now. It would not refuse to remove it either.
        let has_mounted_image = self
            .containers
            .iter()
            .flat_map(|container| &container.mounts)
            .any(|mount| mount.kind == "image");
        let is_unused = |image: &&Image| {
            !has_mounted_image
                && image.containers <= 0
                && !of_containers.contains(&*image.id)
                && !parents.contains(&*image.id)
        };
        let images = self.images.iter().filter(is_unused).map(Image::item);
        let containers = self.containers.iter().filter(|container| container.is_stopped());
        let volumes = self.volumes.iter().filter(|volume| volume.is_unused());
        images
            .chain(build_cache(&self.build_cache))
            .chain(containers.map(Container::item))
            .chain(volumes.map(Volume::item))
            .collect()
    }
}

impl Image {
    fn item(&self) -> Item {
        let tags = tags(&self.repo_tags);
        // An image that was asked for by its digest has no tag, but is no leftover.
        let digests = self.repo_tags.iter().chain(&self.repo_digests).map(|name| familiar(name));
        let digest = digests.filter(|name| name.contains('@') && !is_none(name)).min();
        let (kind, name) = match tags.first().map(|tag| &**tag).or(digest) {
            Some(name) => (Kind::UnusedImage, name.to_owned()),
            None => (Kind::UntaggedImage, short(&self.id).to_owned()),
        };
        let detail = match tags.len() {
            0 | 1 => String::new(),
            _ => format!("also {}", tags[1..].join(", ")),
        };
        // What it shares with others stays.
        let size = known(self.size).map(|size| size - size.min(self.shared_size.max(0) as u64));
        Item { kind, id: self.id.clone(), name, detail, size, marks: tags }
    }
}

impl Container {
    /// Paused and restarting ones are in use.
    fn is_stopped(&self) -> bool {
        matches!(&*self.state, "created" | "exited" | "dead")
    }

    fn item(&self) -> Item {
        let name = self.names.first().map_or(short(&self.id), |name| name.trim_start_matches('/'));
        // An image whose name went to another shows up by its ID.
        let image = short(&self.image);
        Item {
            kind: Kind::StoppedContainer,
            id: self.id.clone(),
            name: name.to_owned(),
            detail: format!("{image}, {}", self.status),
            size: known(self.size_rw),
            marks: Vec::new(),
        }
    }
}

impl Volume {
    fn is_unused(&self) -> bool {
        // Other drivers may keep the data on a server.
        self.driver == "local" && self.usage_data.as_ref().is_some_and(|usage| usage.ref_count == 0)
    }

    fn item(&self) -> Item {
        let label = |name: &str| self.labels.as_ref()?.get(name);
        let is_anonymous = label("com.docker.volume.anonymous").is_some()
            || (self.name.len() == 64 && self.name.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let detail = match label("com.docker.compose.project") {
            Some(project) => format!("of the project {project}"),
            None if is_anonymous => "without a name of its own".to_owned(),
            None => String::new(),
        };
        Item {
            kind: Kind::UnusedVolume,
            id: self.name.clone(),
            name: self.name.clone(),
            detail,
            size: self.usage_data.as_ref().and_then(|usage| known(usage.size)),
            // A new one can have the same name.
            marks: self.created_at.iter().cloned().collect(),
        }
    }
}

fn build_cache(records: &[Record]) -> Option<Item> {
    let unused: Vec<_> = records.iter().filter(|record| !record.in_use && !record.shared).collect();
    let count = unused.len();
    (count > 0).then(|| Item {
        kind: Kind::BuildCache,
        id: String::new(),
        name: "Build cache".to_owned(),
        detail: format!("{count} {}", if count == 1 { "record" } else { "records" }),
        size: Some(unused.iter().filter_map(|record| known(record.size)).sum()),
        marks: Vec::new(),
    })
}

/// The names of an image that people gave it, in order. Depending on its version and
/// storage, Docker mixes digests in, or writes Docker Hub names in full.
pub(crate) fn tags(names: &[String]) -> Vec<String> {
    let names = names.iter().map(|name| familiar(name));
    let mut tags: Vec<String> =
        names.filter(|name| !name.contains('@') && !is_none(name)).map(str::to_owned).collect();
    tags.sort();
    tags.dedup();
    tags
}

/// `docker.io/library/alpine:3` → `alpine:3`
fn familiar(name: &str) -> &str {
    let name = name.strip_prefix("docker.io/").unwrap_or(name);
    name.strip_prefix("library/").unwrap_or(name)
}

/// Older versions of Docker write this for a missing name.
fn is_none(name: &str) -> bool {
    name.starts_with("<none>")
}

fn known(size: i64) -> Option<u64> {
    size.try_into().ok()
}

/// `sha256:0123456789abcdef…` → `0123456789ab`, as the `docker` command shows it. Names
/// stay as they are.
fn short(id: &str) -> &str {
    let hash = id.strip_prefix("sha256:").unwrap_or(id);
    let is_hash = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    if is_hash {
        &hash[..12]
    } else {
        id
    }
}
