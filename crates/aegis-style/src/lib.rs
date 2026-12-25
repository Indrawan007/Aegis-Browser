#![forbid(unsafe_code)]
//! Style engine for the Aegis browser engine.
//!
//! `aegis-style` matches parsed CSS selectors against the arena DOM, resolves
//! the cascade across user-agent, user, author, and inline origins, handles
//! inheritance, CSS custom properties, media queries, and produces typed
//! [`ComputedStyle`] values for layout and paint.

mod gradient;
mod layers;
mod logical;
mod matching;
mod parse;
mod rules;
mod serialize;
mod shadow;
mod transform;

pub mod computed;
pub mod engine;

pub use computed::{
    AlignItems, AlignSelf, AspectRatio, BorderCollapse, BorderSpacing, BorderStyle, BoxSizing,
    Clear, ComputedStyle, ContentPart, ContentSize, Direction, Display, FlexBasis, FlexDirection,
    FlexWrap, Float, FontStyle, GridAutoFlow, GridTemplate, JustifyContent, LineHeight,
    ListStyleType, MarginValue, ObjectFit, Overflow, PaddingValue, Position, PseudoKind, Size,
    TextAlign, TextDecorationLine, TrackSize, UnicodeBidi, VerticalAlign, WhiteSpace,
};
pub use engine::{StyleEngine, StyledDocument};
pub use gradient::{Gradient, GradientShape, GradientSize, GradientStop};
pub use layers::{
    BoxArea, ImageLayer, ImageLayers, ImagePosition, ImageRepeat, ImageSize, ImageUrl, LayerImage,
};
pub use matching::matches_selector;
pub use serialize::{COMPUTED_PROPERTIES, UsedSizes};
pub use shadow::BoxShadow;

use aegis_dom::NodeId;

/// Whether the engine understands a declaration. Custom properties always count.
#[must_use]
pub fn supports(property: &str, value: &str) -> bool {
    let values = aegis_css::parse_component_values(value);
    property.starts_with("--")
        || parse::parse_declaration_value(&property.to_ascii_lowercase(), &values).is_some()
}

/// Errors returned by style computation.
#[derive(Debug, thiserror::Error)]
pub enum StyleError {
    #[error("DOM error: {0}")]
    Dom(#[from] aegis_dom::DomError),
    #[error("node {0:?} is not an element")]
    NotElement(NodeId),
}
