use std::io::Cursor;

use aegis_compositor::ImageBitmap;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

/// Largest number of bytes a decoded pixel can take: 16-bit RGBA.
const MAX_BYTES_PER_PIXEL: u64 = 8;
/// Memory granted to a decoder besides the pixels, e.g. for color profiles.
const DECODER_OVERHEAD: u64 = 1024 * 1024;

/// Why an image could not be decoded.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("only PNG and JPEG images are supported")]
    UnsupportedFormat,
    #[error("the image has {width}x{height} pixels, more than the {limit} allowed")]
    TooLarge { width: u32, height: u32, limit: u64 },
    #[error("invalid image: {0}")]
    Invalid(#[from] image::ImageError),
}

/// Decode a PNG or JPEG file with at most `max_pixels` pixels.
///
/// The format is detected from the data, as servers often declare a wrong one.
/// The size is checked before memory for the pixels is allocated.
pub fn decode_image(bytes: &[u8], max_pixels: u64) -> Result<ImageBitmap, ImageError> {
    let format = match image::guess_format(bytes) {
        Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) => format,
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
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let image = image.into_rgba8();
    ImageBitmap::from_rgba8(image.width(), image.height(), image.as_raw()).ok_or(too_large)
}
