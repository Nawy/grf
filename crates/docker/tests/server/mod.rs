//! Stands in for Docker, so that tests never touch the real one. Also used by the tests
//! of `grf`.
#![allow(dead_code)] // each test binary uses a different subset

use std::{
    io::{self, BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

use grf_docker::{Docker, Result, Stream};
use serde_json::{json, Value};

pub struct Server {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
}

struct State {
    about: Value,
    usage: Value,
    is_damaged: bool,
    refusals: Vec<(String, u16, String)>,
    requests: Vec<String>,
}

impl Server {
    pub fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State {
            about: json!({ "Version": "28.4.0", "ApiVersion": "1.51", "MinAPIVersion": "1.24" }),
            usage: usage(),
            is_damaged: false,
            refusals: Vec::new(),
            requests: Vec::new(),
        }));
        let shared = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let _ = serve(stream.unwrap(), &shared);
            }
        });
        Server { address, state }
    }

    pub fn connect(&self) -> Result<Docker> {
        let address = self.address;
        Docker::connect(move || open(address))
    }

    pub fn open(&self) -> io::Result<Box<dyn Stream>> {
        open(self.address)
    }

    pub fn set_versions(&self, newest: &str, oldest: &str) {
        let mut state = self.state.lock().unwrap();
        state.about["ApiVersion"] = newest.into();
        state.about["MinAPIVersion"] = oldest.into();
    }

    pub fn set_usage(&self, usage: Value) {
        self.state.lock().unwrap().usage = usage;
    }

    /// Changes what Docker says about itself.
    pub fn edit_about(&self, edit: impl FnOnce(&mut Value)) {
        edit(&mut self.state.lock().unwrap().about);
    }

    /// As if the files of a layer were gone.
    pub fn damage(&self) {
        self.state.lock().unwrap().is_damaged = true;
    }

    /// Everything but reading, in order.
    pub fn changes(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state.requests.iter().filter(|request| !request.starts_with("GET")).cloned().collect()
    }

    /// Changes what Docker has.
    pub fn edit(&self, edit: impl FnOnce(&mut Value)) {
        edit(&mut self.state.lock().unwrap().usage);
    }

    /// Answers requests that start like this, without the version, with an error.
    pub fn refuse(&self, request: &str, status: u16, message: &str) {
        let refusal = (request.to_owned(), status, message.to_owned());
        self.state.lock().unwrap().refusals.push(refusal);
    }
}

fn open(address: SocketAddr) -> io::Result<Box<dyn Stream>> {
    Ok(Box::new(TcpStream::connect(address)?))
}

fn serve(stream: TcpStream, state: &Mutex<State>) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        header.clear();
    }
    let mut words = first.split(' ');
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    // `/v1.44/system/df` → `/system/df`
    let path = match path.strip_prefix("/v1.") {
        Some(rest) => &rest[rest.find('/').unwrap()..],
        None => path,
    };
    let (status, body) = state.lock().unwrap().answer(&format!("{method} {path}"));
    let body = body.to_string();
    let length = body.len();
    if status == 204 {
        return write!(reader.get_mut(), "HTTP/1.1 204 No Content\r\n\r\n");
    }
    write!(reader.get_mut(), "HTTP/1.1 {status} x\r\nContent-Length: {length}\r\n\r\n{body}")
}

impl State {
    fn answer(&mut self, request: &str) -> (u16, Value) {
        self.requests.push(request.to_owned());
        let refusal = self.refusals.iter().find(|(start, ..)| request.starts_with(start));
        if let Some((_, status, message)) = refusal {
            return (*status, json!({ "message": message }));
        }
        match request {
            "GET /version" => (200, self.about.clone()),
            "GET /system/df" if self.is_damaged => {
                (500, json!({ "message": "lstat /snapshots/1/fs: no such file or directory" }))
            }
            "GET /system/df" => (200, self.usage.clone()),
            "GET /system/df?type=container&type=volume&type=build-cache" => {
                let mut usage = self.usage.clone();
                usage["Images"] = Value::Null;
                (200, usage)
            }
            "GET /images/json?shared-size=1" => {
                let mut images = self.usage["Images"].clone();
                for image in images.as_array_mut().unwrap() {
                    image["Containers"] = (-1).into();
                }
                (200, images)
            }
            "POST /build/prune?all=true" => {
                self.list("BuildCache").retain(|record| record["InUse"] == true);
                (200, json!({ "CachesDeleted": ["1", "2"], "SpaceReclaimed": 71 }))
            }
            _ => self.answer_for_one(request).unwrap_or_else(|| {
                (404, json!({ "message": format!("no such thing: {request}") }))
            }),
        }
    }

    fn list(&mut self, name: &str) -> &mut Vec<Value> {
        self.usage[name].as_array_mut().unwrap()
    }

    /// Follows the rules of Docker for requests without force.
    fn answer_for_one(&mut self, request: &str) -> Option<(u16, Value)> {
        let conflict = |why: &str| Some((409, json!({ "message": why })));
        let (method, path) = request.split_once(' ')?;
        let (kind, name) = path.strip_prefix('/')?.split_once('/')?;
        match (method, kind) {
            ("GET", "images") => {
                let name = name.strip_suffix("/json")?;
                let image = self.list("Images").iter().find(|image| image["Id"] == *name)?;
                Some((200, image.clone()))
            }
            ("GET", "containers") => {
                let id = name.strip_suffix("/json")?;
                let containers = self.list("Containers");
                let container = containers.iter().find(|container| container["Id"] == *id)?;
                let started = &container["Started"];
                let state = json!({ "StartedAt": started, "FinishedAt": "2026-01-02T00:00:00Z" });
                Some((200, json!({ "State": state })))
            }
            ("DELETE", "images") => {
                let images = self.list("Images");
                let at = images.iter().position(|image| {
                    let tags = image["RepoTags"].as_array().unwrap();
                    image["Id"] == *name || tags.iter().any(|tag| tag == name)
                })?;
                let is_used = images[at]["Containers"] != 0;
                let tags = images[at]["RepoTags"].as_array_mut().unwrap();
                if name.starts_with("sha256:") && tags.len() > 1 {
                    return conflict("image is referenced in multiple repositories");
                }
                if is_used && tags.len() <= 1 {
                    return conflict("image is being used by a container");
                }
                tags.retain(|tag| tag != name && !name.starts_with("sha256:"));
                if tags.is_empty() {
                    images.remove(at);
                }
                Some((200, json!([])))
            }
            ("DELETE", "containers") => {
                let containers = self.list("Containers");
                let at = containers.iter().position(|container| container["Id"] == *name)?;
                if containers[at]["State"] == "running" {
                    return conflict("cannot remove a running container");
                }
                containers.remove(at);
                Some((204, Value::Null))
            }
            (_, "volumes") => {
                let volumes = self.list("Volumes");
                let at = volumes.iter().position(|volume| volume["Name"] == *name)?;
                if method == "GET" {
                    return Some((200, volumes[at].clone()));
                }
                if volumes[at]["UsageData"]["RefCount"] != 0 {
                    return conflict("volume is in use");
                }
                volumes.remove(at);
                Some((204, Value::Null))
            }
            _ => None,
        }
    }
}

/// One image and one volume in use, and at least one unused thing of each kind.
pub fn usage() -> Value {
    let mut project = volume("shop_data", 4000, 0);
    project["Labels"] = json!({ "com.docker.compose.project": "shop" });
    json!({
        "LayersSize": 1,
        "Images": [
            image('a', &[], 1000, 700, 0),
            image('b', &["alpine:3"], 5, 0, 0),
            image('c', &["node:lts", "node:20"], 1000, 100, 0),
            image('d', &["postgres:16"], 400, 0, 2),
        ],
        "Containers": [
            container("db", "postgres:16", 'd', "running"),
            container("old-db", "postgres:16", 'd', "exited"),
        ],
        "Volumes": [volume("db_data", 9000, 1), project],
        "BuildCache": [
            { "ID": "1", "InUse": false, "Shared": false, "Size": 50 },
            { "ID": "2", "InUse": false, "Shared": false, "Size": 20 },
            { "ID": "3", "InUse": false, "Shared": true, "Size": 600 },
            { "ID": "4", "InUse": true, "Shared": false, "Size": 600 },
        ],
    })
}

pub fn id(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

pub fn image(digit: char, tags: &[&str], size: i64, shared: i64, containers: i64) -> Value {
    json!({
        "Id": id(digit), "ParentId": "", "RepoTags": tags, "RepoDigests": [], "Created": 1,
        "Size": size, "SharedSize": shared, "Labels": null, "Containers": containers,
    })
}

pub fn container(name: &str, image: &str, image_digit: char, state: &str) -> Value {
    json!({
        "Id": format!("id-of-{name}"), "Names": [format!("/{name}")], "Image": image,
        "ImageID": id(image_digit), "State": state, "Status": "Exited (0) 2 weeks ago",
        "SizeRw": 11, "SizeRootFs": 411, "Mounts": [],
        // Not part of the real answer; see `answer_for_one`.
        "Started": "2026-01-01T00:00:00Z",
    })
}

pub fn volume(name: &str, size: i64, containers: i64) -> Value {
    json!({
        "Name": name, "Driver": "local", "CreatedAt": "2026-01-01T00:00:00Z", "Labels": null,
        "UsageData": { "Size": size, "RefCount": containers },
    })
}
