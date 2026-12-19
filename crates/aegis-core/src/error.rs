use thiserror::Error;

/// Errors produced by shared Aegis domain operations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("invalid site: {0}")]
    InvalidSite(String),
    #[error("origin is opaque and cannot be used for persistent storage")]
    OpaqueOrigin,
}
