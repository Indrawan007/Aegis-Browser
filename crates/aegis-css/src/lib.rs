#![forbid(unsafe_code)]
//! Pure CSS parsing for the Aegis browser engine.
//!
//! `aegis-css` is deliberately DOM-independent: it tokenizes and parses CSS
//! into stylesheets, selectors, declarations, media queries, and typed value
//! primitives. Selector matching and the cascade live in `aegis-style`.
//!
//! All parsers are error-recovering and never panic on malformed input.

pub mod calc;
pub mod media;
pub mod parser;
pub mod selectors;
pub mod tokenizer;
pub mod values;

pub use calc::Calc;
pub use media::{
    ColorScheme, LengthComparison, MediaContext, MediaFeature, MediaQuery, MediaQueryList,
    MediaType, Orientation,
};
pub use parser::{
    BlockKind, ComponentValue, Declaration, MediaRule, Rule, StyleRule, Stylesheet,
    parse_component_values, parse_declarations, parse_stylesheet,
};
pub use selectors::{
    AttributeOperator, AttributeSelector, Combinator, ComplexSelector, CompoundSelector,
    NthPattern, PseudoClass, SelectorList, SimpleSelector, Specificity,
};
pub use tokenizer::{Token, tokenize};
pub use values::{
    Color, Length, LengthContext, LengthPercentage, LengthUnit, is_color_ident, parse_angle,
    parse_ident, parse_integer, parse_number, parse_percentage,
};
