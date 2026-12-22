use aegis_dom::DomError;
use aegis_js::JsError;
use thiserror::Error;

/// Errors surfaced by the Web API scripting context.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum WebError {
    #[error(transparent)]
    Js(#[from] JsError),

    #[error(transparent)]
    Dom(#[from] DomError),

    #[error("invalid Web API configuration: {0}")]
    InvalidConfig(String),
}
