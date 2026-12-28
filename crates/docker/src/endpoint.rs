//! Where Docker listens. The same rules as for the `docker` command, except that only
//! this computer counts.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{Error, Result, Stream};

/// A connection point on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A named pipe of Windows, such as `\\.\pipe\docker_engine`.
    Pipe(String),
    /// A Unix socket.
    Socket(PathBuf),
}

const DEFAULT: &str =
    if cfg!(windows) { "npipe:////./pipe/docker_engine" } else { "unix:///var/run/docker.sock" };

impl Endpoint {
    pub fn of_this_user() -> Result<Endpoint> {
        let variable = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let folder = match variable("DOCKER_CONFIG") {
            Some(folder) => Some(PathBuf::from(folder)),
            None => env::home_dir().map(|home| home.join(".docker")),
        };
        Endpoint::find(variable, folder.as_deref())
    }

    /// `folder` has the settings of the `docker` command.
    fn find(variable: impl Fn(&str) -> Option<String>, folder: Option<&Path>) -> Result<Endpoint> {
        if let Some(host) = variable("DOCKER_HOST") {
            return Endpoint::parse(&host);
        }
        let context = match variable("DOCKER_CONTEXT") {
            Some(name) => Some(name),
            None => folder.map(current_context).transpose()?.flatten(),
        };
        match (context, folder) {
            (Some(name), Some(folder)) if name != "default" => {
                Endpoint::parse(&host_of_context(folder, &name)?)
            }
            (Some(name), None) if name != "default" => Err(unknown_context(&name)),
            _ => Endpoint::parse(DEFAULT),
        }
    }

    fn parse(host: &str) -> Result<Endpoint> {
        // `npipe:////server/pipe/x` would be on another computer.
        if let Some(name) = host.strip_prefix("npipe:////./pipe/") {
            return Ok(Endpoint::Pipe(format!(r"\\.\pipe\{}", name.replace('/', r"\"))));
        }
        match host.strip_prefix("unix://") {
            Some(path) if path.starts_with('/') => Ok(Endpoint::Socket(path.into())),
            _ => Err(Error::NotLocal(host.to_owned())),
        }
    }

    pub(crate) fn open(&self) -> io::Result<Box<dyn Stream>> {
        match self {
            #[cfg(windows)]
            Endpoint::Pipe(name) => Ok(Box::new(open_pipe(name)?)),
            #[cfg(unix)]
            Endpoint::Socket(path) => Ok(Box::new(std::os::unix::net::UnixStream::connect(path)?)),
            #[allow(unreachable_patterns)] // depends on the system
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this kind of address does not work on this system",
            )),
        }
    }
}

#[cfg(windows)]
fn open_pipe(name: &str) -> io::Result<fs::File> {
    use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};
    const ERROR_PIPE_BUSY: i32 = 231;
    // Without this, whoever runs the pipe could act as the user, maybe an administrator.
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    let mut attempts = 0;
    loop {
        let result = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name);
        match result {
            // Docker offers a new instance right after somebody took the last one.
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 40 => {
                attempts += 1;
                thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

fn current_context(folder: &Path) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Config {
        #[serde(rename = "currentContext")]
        current_context: Option<String>,
    }
    let path = folder.join("config.json");
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(settings(&path, error)),
    };
    let config: Config = serde_json::from_slice(&text).map_err(|error| settings(&path, error))?;
    Ok(config.current_context.filter(|name| !name.is_empty()))
}

/// Each context has a folder named after the hash of its name. Reading them all saves
/// calculating it.
fn host_of_context(folder: &Path, wanted: &str) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Context {
        name: String,
        endpoints: Endpoints,
    }
    #[derive(Deserialize)]
    struct Endpoints {
        docker: Option<Host>,
    }
    #[derive(Deserialize)]
    struct Host {
        #[serde(rename = "Host")]
        host: String,
    }
    let folders = fs::read_dir(folder.join("contexts").join("meta")).into_iter().flatten();
    folders
        .flatten()
        .filter_map(|entry| fs::read(entry.path().join("meta.json")).ok())
        // Others may be broken without any harm.
        .filter_map(|text| serde_json::from_slice::<Context>(&text).ok())
        .find(|context| context.name == wanted)
        .and_then(|context| context.endpoints.docker)
        .map(|docker| docker.host)
        .ok_or_else(|| unknown_context(wanted))
}

fn unknown_context(name: &str) -> Error {
    Error::Settings(format!("there is no context named {name}"))
}

fn settings(path: &Path, error: impl std::fmt::Display) -> Error {
    Error::Settings(format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe(name: &str) -> Endpoint {
        Endpoint::Pipe(format!(r"\\.\pipe\{name}"))
    }

    /// Settings with the context `desktop` in use, and `server` on another computer.
    fn folder() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let contexts =
            [("desktop", "npipe:////./pipe/desktop"), ("server", "ssh://me@example.com")];
        for (name, host) in contexts {
            let path = folder.path().join("contexts/meta").join(name);
            fs::create_dir_all(&path).unwrap();
            let meta = serde_json::json!({
                "Name": name, "Metadata": {}, "Endpoints": { "docker": { "Host": host } },
            });
            fs::write(path.join("meta.json"), meta.to_string()).unwrap();
        }
        fs::write(folder.path().join("config.json"), r#"{"currentContext":"desktop"}"#).unwrap();
        folder
    }

    fn find(variables: &[(&str, &str)], folder: Option<&Path>) -> Result<Endpoint> {
        let variable = |name: &str| {
            variables.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned())
        };
        Endpoint::find(variable, folder)
    }

    #[test]
    fn the_first_setting_wins() {
        let folder = folder();
        let host = ("DOCKER_HOST", "unix:///run/my.sock");
        let context = ("DOCKER_CONTEXT", "default");
        let at = Some(folder.path());
        assert_eq!(find(&[host, context], at).unwrap(), Endpoint::Socket("/run/my.sock".into()));
        assert_eq!(find(&[context], at).unwrap(), Endpoint::parse(DEFAULT).unwrap());
        assert_eq!(find(&[], at).unwrap(), pipe("desktop"));
        assert_eq!(find(&[], None).unwrap(), Endpoint::parse(DEFAULT).unwrap());
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(find(&[], Some(empty.path())).unwrap(), Endpoint::parse(DEFAULT).unwrap());
    }

    #[test]
    fn docker_on_another_computer_is_refused() {
        let folder = folder();
        let server = find(&[("DOCKER_CONTEXT", "server")], Some(folder.path()));
        assert!(matches!(server, Err(Error::NotLocal(host)) if host == "ssh://me@example.com"));
        for host in [
            "tcp://10.0.0.1:2376",
            "tcp://localhost:2375",
            "npipe:////server/pipe/docker_engine",
            "unix://docker.sock",
            "",
        ] {
            assert!(matches!(Endpoint::parse(host), Err(Error::NotLocal(_))), "{host}");
        }
    }

    #[test]
    fn unclear_settings_are_an_error_and_not_the_default() {
        let folder = folder();
        let at = Some(folder.path());
        let missing = find(&[("DOCKER_CONTEXT", "gone")], at).unwrap_err().to_string();
        assert!(missing.contains("no context named gone"), "{missing}");
        fs::write(folder.path().join("config.json"), "{").unwrap();
        assert!(matches!(find(&[], at), Err(Error::Settings(_))));
    }

    #[test]
    fn nobody_listening_means_not_running() {
        let endpoint = if cfg!(windows) {
            pipe("grf-test-nobody")
        } else {
            Endpoint::Socket("/tmp/grf-test-nobody.sock".into())
        };
        let error = Error::from(endpoint.open().err().unwrap());
        assert!(matches!(error, Error::NotRunning), "{error:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_without_a_server_means_not_running() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("docker.sock");
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let error = Error::from(Endpoint::Socket(path).open().err().unwrap());
        assert!(matches!(error, Error::NotRunning), "{error:?}");
    }
}
