//! The soft edges of shadows.

use std::sync::LazyLock;

use crate::RoundRect;

/// How far a blurred edge reaches, in standard deviations.
pub(crate) const REACH: f32 = 3.0;
/// Shadows with less blur have sharp edges.
const MIN_BLUR: f32 = 0.1;
const TABLE_SIZE: usize = 512;

/// The share of a normal distribution below a value.
fn share_below(value: f32) -> f32 {
    static TABLE: LazyLock<Vec<f32>> = LazyLock::new(|| {
        let width = 2.0 * REACH / TABLE_SIZE as f32;
        let mut sum = 0.0;
        let mut sums = vec![0.0];
        for index in 0..TABLE_SIZE {
            let x = (index as f32 + 0.5) * width - REACH;
            sum += (-x * x / 2.0).exp();
            sums.push(sum);
        }
        sums.iter().map(|part| part / sum).collect()
    });
    let position = (value + REACH) / (2.0 * REACH) * TABLE_SIZE as f32;
    if position.is_nan() || position <= 0.0 {
        return 0.0;
    }
    let index = position as usize;
    if index >= TABLE_SIZE {
        return 1.0;
    }
    let (from, to) = (TABLE[index], TABLE[index + 1]);
    from + (to - from) * position.fract()
}

/// One row of pixels of a blurred shape.
pub(crate) struct BlurredRow<'a> {
    shape: &'a RoundRect,
    y: f32,
    blur: f32,
    /// Slices of the shape: how much they add to the row, and their left and
    /// right ends.
    slices: Vec<(f32, f32, f32)>,
    /// Between these places, every slice adds everything.
    solid: (f32, f32),
    total: f32,
}

impl<'a> BlurredRow<'a> {
    /// `blur` is the standard deviation.
    pub(crate) fn new(shape: &'a RoundRect, blur: f32, y: f32) -> Self {
        let mut row = Self {
            shape,
            y,
            blur,
            slices: Vec::new(),
            solid: (f32::NEG_INFINITY, f32::INFINITY),
            total: 0.0,
        };
        if blur < MIN_BLUR || shape.rect.is_empty() {
            return row;
        }
        let (top, bottom) = (shape.rect.y, shape.rect.bottom());
        let [top_left, top_right, bottom_right, bottom_left] = shape.radii;
        let upper = top + top_left.height.max(top_right.height);
        let lower = bottom - bottom_left.height.max(bottom_right.height);
        if upper <= lower {
            row.add_slices(top, upper);
            row.add_slice(upper, lower);
            row.add_slices(lower, bottom);
        } else {
            row.add_slices(top, bottom);
        }
        let reach = REACH * blur;
        row.solid.0 += reach;
        row.solid.1 -= reach;
        row
    }

    /// Cut a part with round corners into slices that are too thin to notice.
    fn add_slices(&mut self, top: f32, bottom: f32) {
        let height = bottom - top;
        if height <= 0.0 {
            return;
        }
        let count = (height / self.blur * 2.0).ceil().clamp(1.0, 48.0);
        for index in 0..count as u32 {
            let start = top + height * index as f32 / count;
            self.add_slice(start, start + height / count);
        }
    }

    fn add_slice(&mut self, top: f32, bottom: f32) {
        let middle = self.y + 0.5;
        let weight =
            share_below((bottom - middle) / self.blur) - share_below((top - middle) / self.blur);
        if weight <= 0.0 {
            return;
        }
        let (left, right) = self.shape.extent((top + bottom) / 2.0);
        self.slices.push((weight, left, right));
        self.solid.0 = self.solid.0.max(left);
        self.solid.1 = self.solid.1.min(right);
        self.total += weight;
    }

    /// How dark the shadow is at a pixel, from 0 to 1.
    pub(crate) fn coverage(&self, x: f32) -> f32 {
        if self.blur < MIN_BLUR {
            return self.shape.coverage(x, self.y);
        }
        let middle = x + 0.5;
        if middle >= self.solid.0 && middle <= self.solid.1 {
            return self.total;
        }
        let shares = self.slices.iter().map(|&(weight, left, right)| {
            let share = share_below((right - middle) / self.blur)
                - share_below((left - middle) / self.blur);
            weight * share.max(0.0)
        });
        shares.sum()
    }
}

#[cfg(test)]
mod tests {
    use aegis_core::{Rect, Size};

    use super::*;

    #[test]
    fn blurred_edges_are_half_as_dark() {
        let radius = Size {
            width: 20.0,
            height: 20.0,
        };
        let rect = Rect::new(0.0, 0.0, 200.0, 100.0);
        for shape in [RoundRect::from(rect), RoundRect::new(rect, [radius; 4])] {
            let at = |x: f32, y: f32| BlurredRow::new(&shape, 5.0, y).coverage(x);
            let close = |value: f32, wanted: f32| (value - wanted).abs() < 0.01;
            assert!(close(at(99.5, 49.5), 1.0));
            assert!(close(at(-0.5, 49.5), 0.5));
            assert!(close(at(99.5, -0.5), 0.5));
            assert!(close(at(99.5, 99.5), 0.5));
            assert_eq!(at(-20.0, 49.5), 0.0);
            assert_eq!(at(99.5, 120.0), 0.0);
            // Corners are lighter, round ones even more.
            let corner = at(-0.5, -0.5);
            if shape.is_rounded() {
                assert!(corner < 0.1, "{corner}");
            } else {
                assert!(close(corner, 0.25), "{corner}");
            }
        }
    }

    #[test]
    fn shadows_without_blur_are_sharp() {
        let shape = RoundRect::from(Rect::new(1.0, 1.0, 4.0, 4.0));
        let row = BlurredRow::new(&shape, 0.0, 2.0);
        assert_eq!(
            [0.0, 1.0, 4.0, 5.0].map(|x| row.coverage(x)),
            [0.0, 1.0, 1.0, 0.0]
        );
        assert_eq!(BlurredRow::new(&shape, 0.0, 0.0).coverage(2.0), 0.0);
    }
}
