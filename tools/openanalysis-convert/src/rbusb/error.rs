//! Crate-wide error type.
//!
//! Every message is carried pre-formatted so Display output stays exactly
//! what the old `Result<_, String>` APIs produced — downstream surfaces
//! (Tauri commands, MCP tools, health-check details) show these strings to
//! users, and tests may match on substrings. The variants classify where an
//! error came from; they don't restructure the message.

/// What went wrong inside the Rekordbox USB writer.
#[derive(Debug, thiserror::Error)]
pub enum RbError {
    /// Explicit caller cancellation; no completed device library was published.
    #[error("export cancelled")]
    Cancelled,
    /// Filesystem or process I/O failure (read/write/copy/spawn).
    #[error("{0}")]
    Io(String),
    /// Audio could not be decoded (probe/codec/packet failures).
    #[error("{0}")]
    Decode(String),
    /// Malformed on-disk data: PDB pages, ANLZ sections, manifests.
    #[error("{0}")]
    Parse(String),
    /// Invalid input or state (bad paths, non-directories).
    #[error("{0}")]
    Invalid(String),
}

/// Lets downstream `Result<_, String>` functions keep using `?` on
/// the Rekordbox USB writer results.
impl From<RbError> for String {
    fn from(e: RbError) -> String {
        e.to_string()
    }
}
