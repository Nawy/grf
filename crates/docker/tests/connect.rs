mod server;

use grf_docker::Error;
use server::Server;

#[test]
fn the_newest_common_version_is_used() {
    // Newest and oldest that Docker knows, and what every later request should use.
    for (newest, oldest, used) in [
        ("1.51", "1.24", "v1.44"),
        ("1.44", "1.24", "v1.44"),
        ("1.41", "1.12", "v1.41"),
        ("1.60", "1.50", "v1.50"),
    ] {
        let server = Server::start();
        server.set_versions(newest, oldest);
        let docker = server.connect().unwrap();
        assert_eq!(docker.version(), "28.4.0");
        assert_eq!(docker.api(), used);
    }
}

#[test]
fn podman_is_not_taken_for_docker() {
    let server = Server::start();
    server.edit_about(|about| {
        about["Components"] = serde_json::json!([{ "Name": "Podman Engine", "Version": "5.6.0" }]);
    });
    assert!(matches!(server.connect().err().unwrap(), Error::NotDocker(_)));
}

#[test]
fn docker_that_still_starts_is_an_error_with_its_own_words() {
    let server = Server::start();
    server.refuse("GET /version", 503, "Docker Desktop is starting");
    let error = server.connect().err().unwrap();
    assert!(matches!(error, Error::Refused { status: 503, .. }), "{error:?}");
    assert!(error.to_string().contains("Docker Desktop is starting"));
}
