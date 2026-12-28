use std::{fmt, io};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    /// Nobody listens. There is no way to tell whether Docker is installed at all.
    NotRunning,
    NoPermission,
    /// The user works with Docker on another computer.
    NotLocal(String),
    /// Something else that speaks the same language, but means other things by it.
    NotDocker(String),
    /// The settings of the `docker` command cannot be understood.
    Settings(String),
    /// Docker is there and refuses.
    Refused {
        status: u16,
        message: String,
    },
    Connection(io::Error),
    /// An answer that makes no sense.
    Unexpected(String),
    /// It is no longer what the user saw.
    Changed,
}

impl Error {
    /// Whether asking for something else makes no sense either.
    pub fn is_fatal(&self) -> bool {
        matches!(self, Error::NotRunning | Error::NoPermission | Error::Connection(_))
    }

    /// A few words, to count similar problems.
    pub fn reason(&self) -> &'static str {
        match self {
            Error::Refused { status: 409, .. } => "in use",
            Error::Refused { status: 404, .. } | Error::Changed => "changed since the search",
            _ => "error, see the log",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::NotRunning => {
                write!(f, "Docker is not running on this computer. Start it and try again")
            }
            Error::NoPermission => write!(f, "no permission to use Docker on this computer"),
            Error::NotLocal(address) => write!(
                f,
                "Docker is set to {address}. Only Docker on this computer can be cleaned: \
                 switch with `docker context use` or clear DOCKER_HOST"
            ),
            Error::NotDocker(name) => {
                write!(f, "this is {name}, not Docker. Only Docker can be cleaned")
            }
            Error::Settings(why) => write!(f, "cannot read the settings of Docker: {why}"),
            Error::Refused { status, message } => {
                write!(f, "Docker answered: {message} (status {status})")
            }
            Error::Connection(error) => write!(f, "lost the connection to Docker: {error}"),
            Error::Unexpected(what) => write!(f, "cannot understand the answer of Docker: {what}"),
            Error::Changed => write!(f, "changed since the search"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Error {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Error::NotRunning,
            io::ErrorKind::PermissionDenied => Error::NoPermission,
            _ => Error::Connection(error),
        }
    }
}
