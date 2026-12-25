//! The crate's error type. Messages are carried pre-formatted so the per-file report
//! shows exactly what went wrong.

/// What went wrong while analysing one file.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Filesystem failure (open, read, write).
    #[error("{0}")]
    Io(String),
    /// The audio could not be decoded.
    #[error("{0}")]
    Decode(String),
    /// Unexpected structure in a container or an existing document.
    #[error("{0}")]
    Invalid(String),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
