use aegis_dom::DomError;
use thiserror::Error;

/// Errors produced while parsing HTML.
///
/// Malformed markup is never an error: the parser recovers and updates the DOM.
/// Errors here represent resource limits or internal contract violations.
#[derive(Debug, Error)]
pub enum HtmlError {
    #[error("maximum number of DOM nodes exceeded: {max}")]
    NodeLimitExceeded { max: u64 },

    #[error("maximum HTML nesting depth exceeded: {max}")]
    DepthLimitExceeded { max: u32 },

    #[error("input was fed after the parser was finished")]
    AlreadyFinished,

    #[error(transparent)]
    Dom(#[from] DomError),
}
