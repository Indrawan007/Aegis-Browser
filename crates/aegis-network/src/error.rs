use aegis_core::RequestId;
use thiserror::Error;

/// Errors produced by the network client.
///
/// All failures are returned as values; malformed requests, untrusted
/// certificates, timeouts, and response limit violations never panic.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum NetworkError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("unsupported URL scheme `{0}`; only http and https are allowed")]
    UnsupportedScheme(String),

    #[error("request authorization is for request {expected}, not {actual}")]
    AuthorizationMismatch {
        expected: RequestId,
        actual: RequestId,
    },

    #[error("request authorization has expired")]
    AuthorizationExpired,

    #[error("invalid HTTP method: {0}")]
    InvalidMethod(String),

    #[error("invalid header {name:?}: {reason}")]
    InvalidHeader { name: String, reason: String },

    #[error("request was blocked by interceptor: {0}")]
    Intercepted(String),

    #[error("response body exceeds maximum size of {max} bytes")]
    BodyTooLarge { max: usize },

    #[error("request timed out during {phase}")]
    Timeout { phase: &'static str },

    #[error("TLS certificate validation failed: {0}")]
    TlsValidation(String),

    #[error("connection failed: {0}")]
    Connect(String),

    #[error("DNS resolution failed: {0}")]
    Dns(String),

    #[error("HTTP response error: {0}")]
    Response(String),

    #[error("cannot decode the response body: {0}")]
    Encoding(String),

    #[error("invalid redirect: {0}")]
    InvalidRedirect(String),

    #[error("invalid network configuration: {0}")]
    InvalidConfig(String),
}

impl NetworkError {
    /// Whether this error came from TLS certificate validation or handshake.
    #[must_use]
    pub const fn is_tls_error(&self) -> bool {
        matches!(self, Self::TlsValidation(_))
    }
}
