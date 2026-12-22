use thiserror::Error;

/// Errors surfaced by the JavaScript runtime wrapper.
///
/// Host bindings should convert these into normal JavaScript exceptions where
/// appropriate. None of these errors abort the process or unwind through the
/// browser engine.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum JsError {
    /// The script source exceeded the configured size limit.
    #[error("script exceeds maximum size: {actual} > {max} bytes")]
    ScriptTooLarge { actual: usize, max: usize },

    /// The script could not be parsed.
    #[error("JavaScript syntax error: {message}")]
    Syntax { message: String },

    /// The script threw an exception while executing.
    #[error("JavaScript runtime error: {message}")]
    Runtime { message: String },

    /// A configured execution resource limit was hit.
    #[error("JavaScript resource limit exceeded: {message}")]
    LimitExceeded { message: String },

    /// A host binding returned an error.
    #[error("JavaScript host error: {message}")]
    Host { message: String },

    /// A host object type was registered twice or was malformed.
    #[error("invalid host binding: {message}")]
    InvalidHostBinding { message: String },

    /// A retained callback handle is no longer valid.
    #[error("invalid JavaScript function handle")]
    InvalidFunctionHandle,

    /// The configured number of retained function handles was reached.
    #[error("too many retained JavaScript function handles")]
    TooManyFunctionHandles,
}

impl JsError {
    /// Convenience constructor for host binding errors.
    #[must_use]
    pub fn host(message: impl Into<String>) -> Self {
        Self::Host {
            message: message.into(),
        }
    }
}
