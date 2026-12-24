#![forbid(unsafe_code)]
//! Bundled fonts, text measurement, and glyph rasterization.
//!
//! Aegis never reads fonts installed on the machine. Pages therefore look the
//! same everywhere, and the set of installed fonts cannot be used to
//! fingerprint a user. Layout and painting must both go through [`Typeface`]
//! so that measured and drawn advances agree.
//!
//! Chinese, Japanese, and emoji come from fallback fonts with a single weight.
//!
//! Arabic is shaped, so that its letters join. Every other character maps to one
//! glyph, without kerning or ligatures. Ordering text that mixes directions is up
//! to the layout, which passes the direction of each run to [`Typeface::shape`].

mod font;
mod raster;
mod shape;

pub use font::{FontFamily, FontMetrics, Glyph, Typeface, interface_fonts};
pub use raster::{GlyphMask, MAX_GLYPH_SIZE};
pub use shape::ShapedGlyph;
