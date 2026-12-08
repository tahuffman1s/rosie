use std::fmt;

/// Everything that can go wrong in this crate.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Http(String),
    Json(serde_json::Error),
    /// Signature missing, malformed, or not made by the expected key.
    Signature(String),
    /// Package content is invalid or unsafe (traversal, bad hash, ...).
    Package(String),
    /// Rollback state problem.
    State(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "io: {e}"),
            Error::Http(e) => write!(f, "http: {e}"),
            Error::Json(e) => write!(f, "json: {e}"),
            Error::Signature(e) => write!(f, "signature: {e}"),
            Error::Package(e) => write!(f, "package: {e}"),
            Error::State(e) => write!(f, "state: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}
