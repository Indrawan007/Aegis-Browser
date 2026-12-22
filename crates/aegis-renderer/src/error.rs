use aegis_compositor::CompositorError;
use aegis_html::HtmlError;
use aegis_layout::LayoutError;
use aegis_style::StyleError;

/// Errors produced by the rendering pipeline.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("HTML error: {0}")]
    Html(#[from] HtmlError),
    #[error("style error: {0}")]
    Style(#[from] StyleError),
    #[error("layout error: {0}")]
    Layout(#[from] LayoutError),
    #[error("compositor error: {0}")]
    Compositor(#[from] CompositorError),
    #[error("viewport dimensions must be finite and positive")]
    InvalidViewport,
    #[error("no document is loaded")]
    NoDocument,
    #[error("no compositor frame has been produced")]
    NoFrame,
}
