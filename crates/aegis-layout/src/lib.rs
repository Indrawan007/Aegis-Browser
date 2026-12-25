#![forbid(unsafe_code)]
//! Layout engine for Aegis.
//!
//! Layout consumes an arena [`aegis_dom::Document`] and its computed
//! [`aegis_style::StyledDocument`] and produces an immutable, separate
//! [`LayoutTree`]. The tree contains border-box geometry, content boxes,
//! margin/border/padding edges, inline line boxes and text fragments, flex and
//! grid placement, and scroll extents. Scroll offsets live in the layout tree
//! separately from box geometry so scrolling never requires relayout.
//!
//! Malformed or unsupported styles produce a conservative box model instead of
//! panicking. Untrusted documents are additionally bounded by
//! [`LayoutLimits`].

mod builder;
mod error;
mod geometry;
mod limits;
mod text;
mod tree;

pub use builder::{SELECT_ARROW_WIDTH, text_directions};
pub use error::LayoutError;
pub use geometry::{Edges, Viewport, sanitize_extent};
pub use limits::LayoutLimits;
pub use text::{SimpleTextShaper, TextMetrics, TextShaper};
pub use tree::{BorderSource, BoxKind, LayoutBox, LayoutBoxId, LayoutTree, Side, StickyBox};

use std::collections::HashMap;

use aegis_core::Size;
use aegis_dom::{Document, NodeId};
use aegis_style::StyledDocument;

/// Natural sizes, in CSS pixels, of the images that have been decoded.
pub type ImageSizes = HashMap<NodeId, Size>;

/// Configuration for a layout pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutConfig {
    pub viewport: Viewport,
    pub limits: LayoutLimits,
}

impl LayoutConfig {
    #[must_use]
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            limits: LayoutLimits::default(),
        }
    }
}

/// Stateless layout entry point. Cloning a configured engine is cheap; each
/// call builds a fresh [`LayoutTree`] from the current DOM and computed styles.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutEngine {
    config: LayoutConfig,
}

impl LayoutEngine {
    #[must_use]
    pub fn new(viewport: Viewport) -> Self {
        Self {
            config: LayoutConfig::new(viewport),
        }
    }

    #[must_use]
    pub fn with_config(config: LayoutConfig) -> Self {
        Self { config }
    }

    #[must_use]
    pub fn config(&self) -> LayoutConfig {
        self.config
    }

    pub fn layout(
        &self,
        document: &Document,
        styles: &StyledDocument,
    ) -> Result<LayoutTree, LayoutError> {
        self.layout_with_shaper(document, styles, &SimpleTextShaper)
    }

    pub fn layout_with_shaper(
        &self,
        document: &Document,
        styles: &StyledDocument,
        shaper: &dyn TextShaper,
    ) -> Result<LayoutTree, LayoutError> {
        self.layout_with_images(document, styles, shaper, &ImageSizes::new())
    }

    /// Lay out with the natural sizes of loaded images. An `<img>` without an
    /// entry is sized by its styles and attributes, or as 300x150.
    pub fn layout_with_images(
        &self,
        document: &Document,
        styles: &StyledDocument,
        shaper: &dyn TextShaper,
        images: &ImageSizes,
    ) -> Result<LayoutTree, LayoutError> {
        let builder = builder::Builder::new(
            document,
            styles,
            shaper,
            images,
            self.config.viewport,
            self.config.limits,
        );
        builder.build()
    }
}

/// Convenience function using default limits and the deterministic
/// [`SimpleTextShaper`].
pub fn layout_document(
    document: &Document,
    styles: &StyledDocument,
    viewport: Viewport,
) -> Result<LayoutTree, LayoutError> {
    LayoutEngine::new(viewport).layout(document, styles)
}

/// Convenience function with a caller-supplied [`TextShaper`].
pub fn layout_document_with_shaper(
    document: &Document,
    styles: &StyledDocument,
    viewport: Viewport,
    shaper: &dyn TextShaper,
) -> Result<LayoutTree, LayoutError> {
    LayoutEngine::new(viewport).layout_with_shaper(document, styles, shaper)
}
