use thiserror::Error;

/// Result alias used by `storage`.
pub type Result<T, E = StorageError> = std::result::Result<T, E>;

/// Errors produced by the persistence layer.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StorageError {
    /// SQLite or sqlx returned an error.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    /// Local I/O failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// A stored value could not be decoded.
    #[error("invalid stored data: {0}")]
    Encoding(String),
}
