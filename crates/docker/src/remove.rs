//! Removes single items through Docker, never with force: whatever is in use by now is
//! refused by Docker itself.

use serde::Deserialize;

use crate::{
    http::escape,
    parse,
    unused::{list, real},
    Docker, Error, Item, Kind, Result,
};

impl Docker {
    /// Removes an item from [`Docker::unused`] and returns the space this frees, as far
    /// as Docker knows.
    pub fn remove(&self, item: &Item) -> Result<u64> {
        let id = escape(&item.id);
        let size = item.size.unwrap_or(0);
        match item.kind {
            Kind::UntaggedImage | Kind::UnusedImage => self.remove_image(item)?,
            Kind::BuildCache => return self.prune_build_cache(),
            // Without `v`: its volumes stay, and are listed next time.
            Kind::StoppedContainer => self.delete(&format!("/containers/{id}"))?,
            Kind::UnusedVolume => {
                #[derive(Deserialize)]
                #[serde(rename_all = "PascalCase")]
                struct Volume {
                    created_at: Option<String>,
                }
                let path = format!("/volumes/{id}");
                let now: Volume = parse(&self.request("GET", &path)?)?;
                if !item.marks.iter().eq(&now.created_at) {
                    return Err(Error::Changed);
                }
                self.delete(&path)?;
            }
        }
        Ok(size)
    }

    fn remove_image(&self, item: &Item) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Image {
            #[serde(default, deserialize_with = "list")]
            repo_tags: Vec<String>,
        }
        let path = format!("/images/{}", escape(&item.id));
        // A build may have moved a name to another image, or named this one.
        let now: Image = parse(&self.request("GET", &format!("{path}/json"))?)?;
        let mut tags = real(&now.repo_tags);
        tags.sort();
        if tags != item.marks {
            return Err(Error::Changed);
        }
        // By its ID alone, Docker only removes an image with more than one name by force.
        for tag in &tags {
            self.delete(&format!("/images/{}", escape(tag)))?;
        }
        match self.delete(&path) {
            // It usually goes with its last name.
            Err(Error::Refused { status: 404, .. }) if !tags.is_empty() => Ok(()),
            result => result,
        }
    }

    fn prune_build_cache(&self) -> Result<u64> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Pruned {
            space_reclaimed: u64,
        }
        let pruned: Pruned = parse(&self.request("POST", "/build/prune?all=true")?)?;
        Ok(pruned.space_reclaimed)
    }

    fn delete(&self, path: &str) -> Result<()> {
        self.request("DELETE", path).map(drop)
    }
}
