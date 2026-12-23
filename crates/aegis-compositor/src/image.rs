use std::collections::HashMap;
use std::sync::Arc;

use crate::Rgba;

/// Decoded images by the `image_id` of [`crate::DisplayItem::Image`].
///
/// Pixels travel next to a frame rather than inside it, so display lists stay
/// small and an image that appears twice is stored once.
pub type ImageStore = HashMap<u64, Arc<ImageBitmap>>;

/// A decoded image with precomputed half-size copies.
///
/// The copies make shrinking cheap: drawing costs time proportional to the
/// painted area, however large the source is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBitmap {
    /// Full size first; each following level halves both sides.
    levels: Vec<Level>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Level {
    width: usize,
    height: usize,
    pixels: Vec<Rgba>,
}

impl ImageBitmap {
    /// Build from tightly packed straight-alpha RGBA8 rows. Returns `None` if
    /// the image is empty or the buffer length does not match the size.
    #[must_use]
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        let width = usize::try_from(width).ok()?;
        let height = usize::try_from(height).ok()?;
        let expected = width.checked_mul(height)?.checked_mul(4)?;
        if expected == 0 || rgba.len() != expected {
            return None;
        }
        let pixels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, a]| Rgba::new(r, g, b, a))
            .collect();
        let mut levels = vec![Level {
            width,
            height,
            pixels,
        }];
        while let Some(next) = levels.last().and_then(Level::halved) {
            levels.push(next);
        }
        Some(Self { levels })
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.levels[0].width as u32
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.levels[0].height as u32
    }

    /// Prepare to draw the whole image as `width` by `height` pixels.
    pub(crate) fn scaled(&self, width: usize, height: usize) -> ScaledImage<'_> {
        let level = self
            .levels
            .iter()
            .rev()
            .find(|level| level.width >= width && level.height >= height)
            .unwrap_or(&self.levels[0]);
        ScaledImage {
            level,
            width,
            height,
        }
    }
}

impl Level {
    /// Halve both sides by averaging blocks of pixels. The blocks overlap along
    /// a side of odd length; a side of one pixel stays.
    fn halved(&self) -> Option<Self> {
        if self.width == 1 && self.height == 1 {
            return None;
        }
        let width = (self.width / 2).max(1);
        let height = (self.height / 2).max(1);
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            let rows = source_span(y, height, self.height);
            for x in 0..width {
                let columns = source_span(x, width, self.width);
                let mut average = Average::default();
                for row in rows.clone() {
                    for column in columns.clone() {
                        average.add(self.pixels[row * self.width + column], 1.0);
                    }
                }
                pixels.push(average.color());
            }
        }
        Some(Self {
            width,
            height,
            pixels,
        })
    }
}

/// Source indices covered by index `target` when `source` shrinks to `count`.
fn source_span(target: usize, count: usize, source: usize) -> std::ops::Range<usize> {
    target * source / count..((target + 1) * source).div_ceil(count).min(source)
}

/// An image together with the pixel size it is drawn at.
pub(crate) struct ScaledImage<'a> {
    level: &'a Level,
    width: usize,
    height: usize,
}

impl ScaledImage<'_> {
    /// Bilinearly interpolated color of one target pixel. `x` and `y` must be
    /// within the target size.
    pub(crate) fn pixel(&self, x: usize, y: usize) -> Rgba {
        let (left, right, x_fraction) = interpolation(x, self.width, self.level.width);
        let (top, bottom, y_fraction) = interpolation(y, self.height, self.level.height);
        let mut average = Average::default();
        for (row, row_weight) in [(top, 1.0 - y_fraction), (bottom, y_fraction)] {
            for (column, column_weight) in [(left, 1.0 - x_fraction), (right, x_fraction)] {
                average.add(
                    self.level.pixels[row * self.level.width + column],
                    row_weight * column_weight,
                );
            }
        }
        average.color()
    }
}

/// The two source indices around the center of target pixel `target`, and the
/// weight of the second one.
fn interpolation(target: usize, count: usize, source: usize) -> (usize, usize, f32) {
    let center = (target as f64 + 0.5) * source as f64 / count as f64 - 0.5;
    let center = center.clamp(0.0, (source - 1) as f64);
    let first = center.floor() as usize;
    let second = (first + 1).min(source - 1);
    (first, second, (center - first as f64) as f32)
}

/// Weighted mean of colors. Transparent pixels do not contribute their color.
#[derive(Default)]
struct Average {
    red: f32,
    green: f32,
    blue: f32,
    alpha: f32,
    weight: f32,
}

impl Average {
    fn add(&mut self, color: Rgba, weight: f32) {
        let alpha = f32::from(color.a) * weight;
        self.red += f32::from(color.r) * alpha;
        self.green += f32::from(color.g) * alpha;
        self.blue += f32::from(color.b) * alpha;
        self.alpha += alpha;
        self.weight += weight;
    }

    fn color(&self) -> Rgba {
        if self.alpha <= 0.0 {
            return Rgba::TRANSPARENT;
        }
        // Float to integer casts saturate, so the result is always in range.
        Rgba::new(
            (self.red / self.alpha).round() as u8,
            (self.green / self.alpha).round() as u8,
            (self.blue / self.alpha).round() as u8,
            (self.alpha / self.weight).round() as u8,
        )
    }
}
