//! Colors that change gradually.

use aegis_core::{Point, Size};

use crate::{CompositorError, Rgba};

/// Most colors of one gradient.
pub const MAX_GRADIENT_STOPS: usize = 1024;

/// Places are distances from the top left corner of the area that the gradient
/// fills.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientShape {
    /// From one point to another.
    Linear { from: Point, to: Point },
    /// From the center to the edge of an ellipse.
    Radial { center: Point, radius: Size },
    /// Once around the center, clockwise. `turn` is where it starts, in whole
    /// turns from the top.
    Conic { center: Point, turn: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub shape: GradientShape,
    /// Whether the colors start over before the first and after the last one.
    pub repeating: bool,
    /// Colors with their places in ascending order. The shape goes from 0 to 1.
    pub stops: Vec<(f32, Rgba)>,
}

impl Gradient {
    pub(crate) fn validate(&self) -> Result<(), CompositorError> {
        if self.stops.len() > MAX_GRADIENT_STOPS {
            return Err(CompositorError::LimitExceeded("gradient color count"));
        }
        let values = match self.shape {
            GradientShape::Linear { from, to } => [from.x, from.y, to.x, to.y],
            GradientShape::Radial { center, radius } => {
                [center.x, center.y, radius.width, radius.height]
            }
            GradientShape::Conic { center, turn } => [center.x, center.y, turn, 0.0],
        };
        let is_valid = !self.stops.is_empty()
            && self.stops.iter().all(|(place, _)| place.is_finite())
            && self.stops.is_sorted_by_key(|(place, _)| *place)
            && values.iter().all(|value| value.is_finite());
        if is_valid {
            Ok(())
        } else {
            Err(CompositorError::InvalidFrame(
                "gradients need finite places in ascending order",
            ))
        }
    }

    fn place(&self, point: Point) -> f32 {
        let place = match self.shape {
            GradientShape::Linear { from, to } => {
                let (x, y) = (to.x - from.x, to.y - from.y);
                ((point.x - from.x) * x + (point.y - from.y) * y) / (x * x + y * y)
            }
            GradientShape::Radial { center, radius } => {
                let x = (point.x - center.x) / radius.width;
                x.hypot((point.y - center.y) / radius.height)
            }
            GradientShape::Conic { center, turn } => {
                let angle = (point.x - center.x).atan2(center.y - point.y);
                (angle / std::f32::consts::TAU - turn).rem_euclid(1.0)
            }
        };
        // Shapes without a size only show their last color.
        if place.is_nan() { f32::INFINITY } else { place }
    }

    fn color_at(&self, mut place: f32) -> Rgba {
        let (Some(&first), Some(&last)) = (self.stops.first(), self.stops.last()) else {
            return Rgba::TRANSPARENT;
        };
        if self.repeating && place.is_finite() {
            let length = last.0 - first.0;
            if length <= 0.0 {
                return last.1;
            }
            place = first.0 + (place - first.0).rem_euclid(length);
        }
        let next = self.stops.partition_point(|(stop, _)| *stop <= place);
        if next == 0 {
            return first.1;
        }
        let Some(&(end, end_color)) = self.stops.get(next) else {
            return last.1;
        };
        let (start, start_color) = self.stops[next - 1];
        start_color.mixed_with(end_color, (place - start) / (end - start))
    }
}

/// Looks up colors. Neighboring pixels often have the same one.
pub(crate) struct GradientSampler<'a> {
    gradient: &'a Gradient,
    last: (f32, Rgba),
}

impl<'a> GradientSampler<'a> {
    pub(crate) fn new(gradient: &'a Gradient) -> Self {
        Self {
            gradient,
            last: (f32::NAN, Rgba::TRANSPARENT),
        }
    }

    pub(crate) fn color(&mut self, point: Point) -> Rgba {
        let place = self.gradient.place(point);
        if place != self.last.0 {
            self.last = (place, self.gradient.color_at(place));
        }
        self.last.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = Rgba::new(200, 0, 0, 255);
    const BLUE: Rgba = Rgba::new(0, 0, 200, 255);

    fn color(shape: GradientShape, repeating: bool, x: f32, y: f32) -> Rgba {
        let gradient = Gradient {
            shape,
            repeating,
            stops: vec![(0.0, RED), (0.5, BLUE), (0.5, RED), (1.0, RED)],
        };
        gradient.validate().expect("valid");
        GradientSampler::new(&gradient).color(Point { x, y })
    }

    #[test]
    fn colors_follow_the_shape() {
        let middle = Rgba::new(100, 0, 100, 255);
        let linear = GradientShape::Linear {
            from: Point { x: 0.0, y: 0.0 },
            to: Point { x: 100.0, y: 0.0 },
        };
        assert_eq!(color(linear, false, -9.0, 5.0), RED);
        assert_eq!(color(linear, false, 25.0, 70.0), middle);
        assert_eq!(color(linear, false, 60.0, 0.0), RED);
        assert_eq!(color(linear, true, 125.0, 0.0), middle);
        assert_eq!(color(linear, true, -75.0, 0.0), middle);

        let center = Point { x: 50.0, y: 50.0 };
        let radius = Size {
            width: 40.0,
            height: 20.0,
        };
        let radial = GradientShape::Radial { center, radius };
        assert_eq!(color(radial, false, 50.0, 50.0), RED);
        assert_eq!(color(radial, false, 60.0, 50.0), middle);
        assert_eq!(color(radial, false, 50.0, 45.0), middle);

        // A quarter of a turn, from the right.
        let conic = GradientShape::Conic { center, turn: 0.25 };
        assert_eq!(color(conic, false, 50.0, 90.0), middle);
    }

    #[test]
    fn transparent_colors_have_no_hue() {
        let faded = RED.mixed_with(Rgba::TRANSPARENT, 0.5);
        assert_eq!((faded.r, faded.g, faded.b), (200, 0, 0));
        assert_eq!(faded.a, 128);
        assert_eq!(Rgba::TRANSPARENT.mixed_with(Rgba::TRANSPARENT, 0.5).a, 0);
    }
}
