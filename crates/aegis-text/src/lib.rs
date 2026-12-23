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
//! There is no shaping: every character maps to one glyph, without kerning,
//! ligatures, or bidirectional reordering.

mod font;
mod raster;

pub use font::{FontFamily, FontMetrics, Typeface};
pub use raster::{GlyphMask, MAX_GLYPH_SIZE};
