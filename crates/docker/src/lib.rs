//! Finds and removes what local Docker does not use.
//!
//! Talks to the Docker Engine API directly. Only [`endpoint`] knows about the
//! differences between systems, so this works wherever Docker runs.

mod endpoint;
mod error;
mod http;
mod remove;
mod unused;

use std::{io, sync::Arc};

use serde::{de::DeserializeOwned, Deserialize};

pub use endpoint::Endpoint;
pub use error::{Error, Result};
pub use http::Stream;
pub use unused::{Item, Kind};

/// The newest version of the API with all the fields used here. 1.53 drops some.
const API: Version = Version(1, 44);

type Connect = dyn Fn() -> io::Result<Box<dyn Stream>> + Send + Sync;

/// A running Docker on this computer. Stays with the same one, even if the user
/// switches to another in the meantime.
#[derive(Clone)]
pub struct Docker {
    connect: Arc<Connect>,
    api: Version,
    version: String,
}

impl Docker {
    /// Finds the Docker that the `docker` command would use.
    pub fn local() -> Result<Docker> {
        let endpoint = Endpoint::of_this_user()?;
        Docker::connect(move || endpoint.open())
    }

    /// Uses any connection; every request opens a new one.
    pub fn connect(
        connect: impl Fn() -> io::Result<Box<dyn Stream>> + Send + Sync + 'static,
    ) -> Result<Docker> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct About {
            version: String,
            api_version: String,
            #[serde(rename = "MinAPIVersion", default)]
            min_api_version: String,
            #[serde(default, deserialize_with = "unused::list")]
            components: Vec<Component>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Component {
            name: String,
        }
        let about: About = parse(&http::request(connect()?, "GET", "/version")?)?;
        // It leaves out the names and parents of images, so used ones would look unused.
        if let Some(podman) = about.components.iter().find(|part| part.name.contains("Podman")) {
            return Err(Error::NotDocker(podman.name.clone()));
        }
        let newest = Version::parse(&about.api_version)
            .ok_or_else(|| Error::Unexpected("no API version".to_owned()))?;
        // Older ones do not know 1.44, and much newer ones may no longer know it.
        let oldest = Version::parse(&about.min_api_version).unwrap_or(newest.min(API));
        let api = API.min(newest).max(oldest);
        Ok(Docker { connect: Arc::new(connect), api, version: about.version })
    }

    /// The version of Docker itself, such as `28.4.0`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The version of the API in use, such as `v1.44`.
    pub fn api(&self) -> String {
        let Version(major, minor) = self.api;
        format!("v{major}.{minor}")
    }

    fn request(&self, method: &str, path: &str) -> Result<Vec<u8>> {
        http::request((self.connect)()?, method, &format!("/{}{path}", self.api()))
    }
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|error| Error::Unexpected(error.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u32, u32);

impl Version {
    fn parse(text: &str) -> Option<Version> {
        let (major, minor) = text.split_once('.')?;
        Some(Version(major.parse().ok()?, minor.parse().ok()?))
    }
}
