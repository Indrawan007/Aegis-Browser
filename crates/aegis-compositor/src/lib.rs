#![forbid(unsafe_code)]
//! Display lists, layers, frame encoding, and a deterministic software
//! rasterizer for Aegis.
//!
//! The compositor intentionally knows nothing about the DOM, CSS, layout, or
//! the network. It consumes immutable paint commands whose coordinates are
//! already in device-independent pixels and produces either a validated
//! [`CompositorFrame`] or an RGBA8 [`RasterImage`]. Display lists contain no
//! pointers, so they can be encoded, sent over IPC, or fuzzed without
//! exposing renderer memory.

mod color;
mod display_list;
mod frame;
mod gradient;
mod image;
mod raster;
mod shadow;
mod shape;

pub use color::Rgba;
pub use display_list::{
    BorderStyle, DisplayItem, DisplayList, ImagePattern, MAX_DISPLAY_ITEMS, MAX_MASK_LAYERS,
    MAX_OPACITY_GROUPS, PaintBorder, PaintShadow, PatternSource, TextPaint, Transform,
};
pub use frame::{
    CompositorFrame, DamageRect, FrameError, Layer, LayerId, MAX_FRAME_LAYERS, decode_frame,
    encode_frame,
};
pub use gradient::{Gradient, GradientShape, MAX_GRADIENT_STOPS};
pub use image::{ImageBitmap, ImageStore};
pub use raster::{
    MAX_RASTER_DIMENSION, RasterImage, RasterPart, SoftwareRasterizer, visible_images,
};
pub use shape::RoundRect;

/// Errors shared by frame validation, encoding, and rasterization.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompositorError {
    #[error("invalid compositor frame: {0}")]
    InvalidFrame(&'static str),
    #[error("compositor resource limit exceeded: {0}")]
    LimitExceeded(&'static str),
}
