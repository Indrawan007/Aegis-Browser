use std::io::Cursor;
use std::sync::Arc;

use aegis_compositor::ImageBitmap;
use aegis_core::Size;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use crate::svg::{SvgImage, looks_like_svg};

/// Largest number of bytes a decoded pixel can take: 16-bit RGBA.
const MAX_BYTES_PER_PIXEL: u64 = 8;
/// Memory granted to a decoder besides the pixels, e.g. for color profiles.
pub(crate) const DECODER_OVERHEAD: u64 = 1024 * 1024;

/// Why an image could not be decoded.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("only PNG, JPEG, WebP, GIF, and SVG images are supported")]
    UnsupportedFormat,
    #[error("the image has {width}x{height} pixels, more than the {limit} allowed")]
    TooLarge { width: u32, height: u32, limit: u64 },
    #[error("invalid image: {0}")]
    Invalid(#[from] image::ImageError),
    #[error("invalid SVG image: {0}")]
    InvalidSvg(String),
}

/// An image that can be shown in an `<img>` element or that a stylesheet refers to.
#[derive(Clone, Debug)]
pub enum LoadedImage {
    Bitmap(Arc<ImageBitmap>),
    Svg(Arc<SvgImage>),
}

impl LoadedImage {
    /// Natural size in CSS pixels.
    #[must_use]
    pub fn size(&self) -> Size {
        match self {
            Self::Bitmap(image) => Size {
                width: image.width() as f32,
                height: image.height() as f32,
            },
            Self::Svg(image) => image.size(),
        }
    }

    /// Whether the size is more than a proportion.
    pub(crate) fn has_natural_size(&self) -> bool {
        match self {
            Self::Bitmap(_) => true,
            Self::Svg(image) => image.has_natural_size(),
        }
    }
}

impl From<Arc<ImageBitmap>> for LoadedImage {
    fn from(image: Arc<ImageBitmap>) -> Self {
        Self::Bitmap(image)
    }
}

impl From<Arc<SvgImage>> for LoadedImage {
    fn from(image: Arc<SvgImage>) -> Self {
        Self::Svg(image)
    }
}

/// Decode a bitmap file with at most `max_pixels` pixels like [`decode_image`], or
/// parse an SVG file, whose size does not matter.
pub fn load_image(bytes: &[u8], max_pixels: u64) -> Result<LoadedImage, ImageError> {
    match decode_image(bytes, max_pixels) {
        Ok(image) => Ok(LoadedImage::Bitmap(Arc::new(image))),
        Err(ImageError::UnsupportedFormat) if looks_like_svg(bytes) => {
            Ok(LoadedImage::Svg(Arc::new(SvgImage::parse(bytes)?)))
        }
        Err(error) => Err(error),
    }
}

/// Refuse a WebP file with a picture that is larger than the image it belongs to. The
/// decoder compares them only after it decoded the picture, and has no limit for it.
pub(crate) fn check_webp_pictures(file: &[u8], width: u32, height: u32) -> Result<(), ImageError> {
    // Name and length of the chunk, flags, start code, width, height.
    for chunk in file.windows(18) {
        if &chunk[..4] != b"VP8 " || chunk[11..14] != [0x9d, 0x01, 0x2a] {
            continue;
        }
        // The upper bits tell how to scale it.
        let side = |index| u32::from(u16::from_le_bytes([chunk[index], chunk[index + 1]]) & 0x3fff);
        let picture = (side(14), side(16));
        if picture.0 > width || picture.1 > height {
            return Err(ImageError::TooLarge {
                width: picture.0,
                height: picture.1,
                limit: u64::from(width) * u64::from(height),
            });
        }
    }
    Ok(())
}

/// Decode a PNG, JPEG, WebP, or GIF file with at most `max_pixels` pixels. Of one
/// that moves, this is the first frame; [`crate::Animation`] has the others.
///
/// The format is detected from the data, as servers often declare a wrong one.
/// The size is checked before memory for the pixels is allocated.
pub fn decode_image(bytes: &[u8], max_pixels: u64) -> Result<ImageBitmap, ImageError> {
    let format = match image::guess_format(bytes) {
        Ok(
            format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif),
        ) => format,
        _ => return Err(ImageError::UnsupportedFormat),
    };
    let mut limits = Limits::default();
    limits.max_alloc = Some(
        max_pixels
            .saturating_mul(MAX_BYTES_PER_PIXEL)
            .saturating_add(DECODER_OVERHEAD),
    );
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let too_large = ImageError::TooLarge {
        width,
        height,
        limit: max_pixels,
    };
    if u64::from(width) * u64::from(height) > max_pixels {
        return Err(too_large);
    }
    if format == ImageFormat::WebP {
        check_webp_pictures(bytes, width, height)?;
    }
    // The picture is there without it, too.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let image = image.into_rgba8();
    ImageBitmap::from_rgba8(image.width(), image.height(), image.as_raw()).ok_or(too_large)
}
