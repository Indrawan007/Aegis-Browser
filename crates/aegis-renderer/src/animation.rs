//! Images that move: GIF and WebP files with several frames.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use aegis_compositor::ImageBitmap;
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::{LoopCount, Orientation};
use image::{
    AnimationDecoder, Frames, ImageDecoder, ImageFormat, ImageResult, Limits, Rgba, RgbaImage,
};

use crate::decode::{DECODER_OVERHEAD, check_webp_pictures};

/// Largest image that moves. Others would take too long for each frame.
const MAX_PIXELS: u64 = 4 * 1024 * 1024;
/// Memory for each pixel while a frame is decoded: the picture, the one before, and
/// what the file has of it.
const BYTES_PER_PIXEL: u64 = 16;
/// Many files have no useful duration. All browsers show such frames for as long.
const SHORTEST_FRAME: Duration = Duration::from_millis(10);
const USUAL_FRAME: Duration = Duration::from_millis(100);

/// One picture of an [`Animation`].
pub struct AnimationFrame {
    picture: RgbaImage,
    /// How long it is shown.
    pub duration: Duration,
}

impl AnimationFrame {
    /// The whole image, not only what changed.
    #[must_use]
    pub fn into_bitmap(self) -> Option<ImageBitmap> {
        let (width, height) = self.picture.dimensions();
        ImageBitmap::from_rgba8(width, height, self.picture.as_raw())
    }
}

/// The frames of an image, starting with the one that `decode_image` returns. They
/// are decoded one at a time, so a long animation takes no more memory than a short
/// one.
pub struct Animation {
    file: Arc<[u8]>,
    format: ImageFormat,
    pixels: u64,
    frames: Frames<'static>,
    /// Frames since the start of this pass.
    count: usize,
    /// How often to start again. `None` if it never ends.
    passes_left: Option<u32>,
}

impl Animation {
    /// Returns `None` if the image does not move, as far as its header tells, or if it
    /// is too large for that.
    #[must_use]
    pub fn new(file: Vec<u8>) -> Option<Self> {
        let format = image::guess_format(&file).ok()?;
        let file: Arc<[u8]> = file.into();
        let (frames, pixels, passes_left) = open(&file, format).ok()??;
        Some(Self {
            file,
            format,
            pixels,
            frames,
            count: 0,
            passes_left,
        })
    }

    /// Memory that it takes, in bytes.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.file.len() as u64 + self.pixels * BYTES_PER_PIXEL
    }

    fn decode(&mut self) -> Option<AnimationFrame> {
        // The rest of a broken file does not matter.
        let frame = self.frames.next()?.ok()?;
        self.count += 1;
        let duration = Duration::from(frame.delay());
        Some(AnimationFrame {
            picture: frame.into_buffer(),
            duration: if duration <= SHORTEST_FRAME {
                USUAL_FRAME
            } else {
                duration
            },
        })
    }
}

impl Iterator for Animation {
    type Item = AnimationFrame;

    /// The next frame. After the last one, the image stays as it is.
    fn next(&mut self) -> Option<AnimationFrame> {
        if let Some(frame) = self.decode() {
            return Some(frame);
        }
        // Many GIF files have only one frame.
        if self.count < 2 || self.passes_left == Some(0) {
            self.passes_left = Some(0);
            return None;
        }
        self.passes_left = self.passes_left.map(|passes| passes - 1);
        self.count = 0;
        (self.frames, ..) = open(&self.file, self.format).ok()??;
        self.decode()
    }
}

/// The frames of a file, the size of the image, and how often it starts again.
type Opened = (Frames<'static>, u64, Option<u32>);

fn open(file: &Arc<[u8]>, format: ImageFormat) -> ImageResult<Option<Opened>> {
    let reader = Cursor::new(Arc::clone(file));
    let passes = |count| match count {
        LoopCount::Infinite => None,
        LoopCount::Finite(passes) => Some(passes.get()),
    };
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(reader)?;
            let Some(pixels) = pixels_of(&decoder) else {
                return Ok(None);
            };
            // A frame can be larger than the image.
            let mut limits = Limits::no_limits();
            limits.max_alloc = Some(pixels * BYTES_PER_PIXEL + DECODER_OVERHEAD);
            decoder.set_limits(limits)?;
            // The number tells how often to repeat it. The decoder does not tell whether
            // there is one.
            let repeats = if file.windows(11).any(|name| name == b"NETSCAPE2.0") {
                passes(decoder.loop_count())
            } else {
                Some(0)
            };
            Ok(Some((decoder.into_frames(), pixels, repeats)))
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(reader)?;
            // The picture that is there already is turned. Nobody makes such files.
            let is_turned = !matches!(
                decoder.orientation(),
                Ok(Orientation::NoTransforms) | Err(_)
            );
            let pixels = pixels_of(&decoder);
            let Some(pixels) = pixels.filter(|_| decoder.has_animation() && !is_turned) else {
                return Ok(None);
            };
            let (width, height) = decoder.dimensions();
            if check_webp_pictures(file, width, height).is_err() {
                return Ok(None);
            }
            // Otherwise frames that should disappear stay. Browsers do not use the
            // color in the file either.
            decoder.set_background_color(Rgba([0; 4]))?;
            let repeats = passes(decoder.loop_count()).map(|passes| passes - 1);
            Ok(Some((decoder.into_frames(), pixels, repeats)))
        }
        _ => Ok(None),
    }
}

fn pixels_of(decoder: &impl ImageDecoder) -> Option<u64> {
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    (1..=MAX_PIXELS).contains(&pixels).then_some(pixels)
}
