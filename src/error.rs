//! Error type shared by the whole crate.

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned by `skill-engine`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Caller supplied an invalid value (empty name, unknown preset, bad hex
    /// content hash, content hash mismatch).
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// A requested skill does not exist in the catalog.
    #[error("not found: {0}")]
    NotFound(String),

    /// The requested capability is not supported by this policy or host.
    #[error("unsupported: {0}")]
    Unsupported(String),

    /// JSON serialization or deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
