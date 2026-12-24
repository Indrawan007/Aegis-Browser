use thiserror::Error;

/// Errors returned by the storage service.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("invalid storage partition: opaque origins cannot use persistent storage")]
    OpaquePartition,

    #[error("invalid cookie attribute: {0}")]
    InvalidCookie(String),

    #[error("storage database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("storage I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("the storage database is damaged")]
    Damaged,

    #[error("the site stores too much")]
    Full,

    #[error("another browser uses the profile already")]
    ProfileInUse,

    #[error("storage path is not a file: {0}")]
    NotAFile(String),
}
