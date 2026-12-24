//! Rectangles with rounded corners.

use aegis_core::{Point, Rect, Size};

use crate::Transform;

/// Radii below this do not show.
const MIN_RADIUS: f32 = 0.05;

/// A rectangle whose corners are quarters of ellipses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundRect {
    pub rect: Rect,
    /// Horizontal and vertical radius of the top left, top right, bottom right,
    /// and bottom left corner.
    pub radii: [Size; 4],
}

impl RoundRect {
    /// Radii that need more space than there is become smaller together.
    #[must_use]
    pub fn new(rect: Rect, radii: [Size; 4]) -> Self {
        let mut radii = radii.map(|radius| {
            let is_round = radius.width >= MIN_RADIUS
                && radius.height >= MIN_RADIUS
                && radius.width.is_finite()
                && radius.height.is_finite();
            if is_round { radius } else { Size::default() }
        });
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let factor = [
            (rect.width, top_left.width + top_right.width),
            (rect.width, bottom_left.width + bottom_right.width),
            (rect.height, top_left.height + bottom_left.height),
            (rect.height, top_right.height + bottom_right.height),
        ]
        .into_iter()
        .filter(|(space, needed)| needed > space)
        .map(|(space, needed)| (space / needed).max(0.0))
        .fold(1.0, f32::min);
        if factor < 1.0 {
            for radius in &mut radii {
                radius.width *= factor;
                radius.height *= factor;
            }
        }
        Self { rect, radii }
    }

    #[must_use]
    pub fn is_rounded(&self) -> bool {
        self.radii.iter().any(is_round)
    }

    /// Move the top, right, bottom, and left side inwards, with corners that run
    /// parallel to the old ones. Negative distances make the shape larger.
    #[must_use]
    pub fn inset(self, [top, right, bottom, left]: [f32; 4]) -> Self {
        let rect = Rect::new(
            self.rect.x + left,
            self.rect.y + top,
            (self.rect.width - left - right).max(0.0),
            (self.rect.height - top - bottom).max(0.0),
        );
        let sides = [(left, top), (right, top), (right, bottom), (left, bottom)];
        let mut radii = self.radii;
        for (radius, (x, y)) in radii.iter_mut().zip(sides) {
            if is_round(radius) {
                *radius = Size {
                    width: inset_radius(radius.width, x),
                    height: inset_radius(radius.height, y),
                };
            }
        }
        Self::new(rect, radii)
    }

    #[must_use]
    pub fn moved(mut self, x: f32, y: f32) -> Self {
        self.rect.x += x;
        self.rect.y += y;
        self
    }

    #[must_use]
    pub fn contains(&self, point: Point) -> bool {
        let Rect { x, y, .. } = self.rect;
        (x..self.rect.right()).contains(&point.x)
            && (y..self.rect.bottom()).contains(&point.y)
            && self
                .corner_at(point.x, point.y)
                .is_none_or(|(x, y, radius)| {
                    (x / radius.width).powi(2) + (y / radius.height).powi(2) <= 1.0
                })
    }

    #[must_use]
    pub fn transformed(self, transform: Transform) -> Self {
        let mut radii = self.radii.map(|radius| Size {
            width: radius.width * transform.scale_x.abs(),
            height: radius.height * transform.scale_y.abs(),
        });
        if transform.scale_x < 0.0 {
            radii.swap(0, 1);
            radii.swap(2, 3);
        }
        if transform.scale_y < 0.0 {
            radii.swap(0, 3);
            radii.swap(1, 2);
        }
        Self {
            rect: transform.apply_rect(self.rect),
            radii,
        }
    }

    /// How much of the pixel at a place belongs to the shape, from 0 to 1.
    pub(crate) fn coverage(&self, x: f32, y: f32) -> f32 {
        let across = self.rect.right().min(x + 1.0) - self.rect.x.max(x);
        let down = self.rect.bottom().min(y + 1.0) - self.rect.y.max(y);
        if across <= 0.0 || down <= 0.0 {
            return 0.0;
        }
        (across * down).min(self.corner_coverage(x, y))
    }

    /// Like [`Self::coverage`], but only corners cut something off.
    pub(crate) fn corner_coverage(&self, x: f32, y: f32) -> f32 {
        let Some((x, y, radius)) = self.corner_at(x + 0.5, y + 0.5) else {
            return 1.0;
        };
        let (across, down) = (x / radius.width, y / radius.height);
        // The distance to the edge, from how steeply the ellipse equation grows.
        let slope = 2.0 * (across / radius.width).hypot(down / radius.height);
        let distance = (across * across + down * down - 1.0) / slope;
        (0.5 - distance).clamp(0.0, 1.0)
    }

    /// The corner that a point belongs to: its radii, and the distances of the
    /// point from the middle of the ellipse towards the corner.
    fn corner_at(&self, x: f32, y: f32) -> Option<(f32, f32, Size)> {
        let from_left = x - self.rect.x;
        let from_right = self.rect.right() - x;
        let from_top = y - self.rect.y;
        let from_bottom = self.rect.bottom() - y;
        [
            (from_left, from_top),
            (from_right, from_top),
            (from_right, from_bottom),
            (from_left, from_bottom),
        ]
        .into_iter()
        .zip(self.radii)
        .find_map(|((across, down), radius)| {
            let (across, down) = (radius.width - across, radius.height - down);
            (is_round(&radius) && across > 0.0 && down > 0.0).then_some((across, down, radius))
        })
    }

    /// Left and right end of the pixels in a row that surely lie inside.
    pub(crate) fn solid_span(&self, y: f32) -> Option<(f32, f32)> {
        if y < self.rect.y || y + 1.0 > self.rect.bottom() {
            return None;
        }
        let [top_left, top_right, bottom_right, bottom_left] = self.radii;
        let from_top = y - self.rect.y;
        let from_bottom = self.rect.bottom() - y - 1.0;
        let reach = |top: Size, bottom: Size| {
            let top = if from_top < top.height {
                top.width
            } else {
                0.0
            };
            let is_low = from_bottom < bottom.height;
            top.max(if is_low { bottom.width } else { 0.0 })
        };
        let left = (self.rect.x + reach(top_left, bottom_left)).ceil();
        let right = (self.rect.right() - reach(top_right, bottom_right)).floor();
        (left < right).then_some((left, right))
    }

    /// Where the shape begins and ends at a height inside of it.
    pub(crate) fn extent(&self, y: f32) -> (f32, f32) {
        let [top_left, top_right, bottom_right, bottom_left] = self.radii;
        let from_top = y - self.rect.y;
        let from_bottom = self.rect.bottom() - y;
        let cut = |radius: Size, distance: f32| {
            if distance >= radius.height {
                return 0.0;
            }
            let part = ((radius.height - distance) / radius.height).min(1.0);
            radius.width * (1.0 - (1.0 - part * part).sqrt())
        };
        let left = cut(top_left, from_top).max(cut(bottom_left, from_bottom));
        let right = cut(top_right, from_top).max(cut(bottom_right, from_bottom));
        (self.rect.x + left, self.rect.right() - right)
    }
}

impl From<Rect> for RoundRect {
    fn from(rect: Rect) -> Self {
        Self {
            rect,
            radii: [Size::default(); 4],
        }
    }
}

fn is_round(radius: &Size) -> bool {
    radius.width > 0.0 && radius.height > 0.0
}

fn inset_radius(radius: f32, by: f32) -> f32 {
    let growth = -by;
    if growth > radius {
        // Nearly sharp corners stay nearly sharp.
        radius + growth * (1.0 + (radius / growth - 1.0).powi(3))
    } else {
        (radius + growth).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(side: f32, radius: f32) -> RoundRect {
        let radius = Size {
            width: radius,
            height: radius,
        };
        RoundRect::new(Rect::new(0.0, 0.0, side, side), [radius; 4])
    }

    #[test]
    fn radii_fit_into_the_box() {
        assert_eq!(round(20.0, 100.0).radii[0].width, 10.0);
        assert_eq!(round(20.0, 4.0).radii[2].height, 4.0);
        assert!(!round(20.0, 0.0).is_rounded());
        assert!(!round(20.0, f32::NAN).is_rounded());
        // One long corner takes all others with it.
        let mut radii = [Size::default(); 4];
        radii[0] = Size {
            width: 30.0,
            height: 10.0,
        };
        radii[2] = radii[0];
        let shape = RoundRect::new(Rect::new(0.0, 0.0, 15.0, 40.0), radii);
        assert_eq!((shape.radii[2].width, shape.radii[2].height), (15.0, 5.0));
    }

    #[test]
    fn insets_keep_corners_parallel() {
        let shape = round(40.0, 10.0);
        assert_eq!(shape.inset([4.0; 4]).radii[1].width, 6.0);
        assert!(!shape.inset([12.0; 4]).is_rounded());
        assert_eq!(shape.inset([-5.0; 4]).radii[1].width, 15.0);
        assert_eq!(shape.inset([-5.0; 4]).rect.width, 50.0);
        assert!(!round(40.0, 0.0).inset([-5.0; 4]).is_rounded());
        assert!(round(40.0, 1.0).inset([-10.0; 4]).radii[1].width < 4.0);
        assert!(shape.inset([30.0; 4]).rect.is_empty());
    }

    #[test]
    fn coverage_adds_up_to_the_area() {
        let circle = round(40.0, 20.0);
        let pixels = (0..1600).map(|index| {
            let (x, y) = ((index % 40) as f32, (index / 40) as f32);
            if let Some((left, right)) = circle.solid_span(y)
                && x >= left
                && x < right
            {
                assert_eq!(circle.coverage(x, y), 1.0);
            }
            circle.coverage(x, y)
        });
        let area: f32 = pixels.sum();
        assert!((area - 1256.6).abs() < 4.0, "{area}");
        assert_eq!(circle.coverage(0.0, 0.0), 0.0);
        assert!(circle.contains(Point { x: 20.0, y: 1.0 }));
        assert!(!circle.contains(Point { x: 1.0, y: 1.0 }));
        assert_eq!(circle.extent(20.0), (0.0, 40.0));
        let (left, right) = circle.extent(4.0);
        assert!((left - 8.0).abs() < 0.01 && (right - 32.0).abs() < 0.01);
    }
}
