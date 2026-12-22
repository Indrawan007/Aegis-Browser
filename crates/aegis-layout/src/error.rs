use aegis_dom::NodeId;
use aegis_style::StyleError;

/// Errors produced by layout. Malformed content normally produces a smaller
/// tree rather than an error; resource limits and invalid API use are explicit.
#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    #[error("DOM error: {0}")]
    Dom(#[from] aegis_dom::DomError),
    #[error("style error: {0}")]
    Style(#[from] StyleError),
    #[error("no computed style for element {0:?}")]
    MissingStyle(NodeId),
    #[error("layout resource limit exceeded: {0}")]
    LimitExceeded(&'static str),
    #[error("layout produced a non-finite or invalid value")]
    InvalidGeometry,
}
