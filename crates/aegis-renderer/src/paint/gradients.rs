//! Gradients of a known size.

use aegis_compositor::{Gradient, GradientShape, Rgba};
use aegis_core::{Point, Size};
use aegis_style::{
    Gradient as StyleGradient, GradientShape as StyleShape, GradientSize, GradientStop,
    ImagePosition, MarginValue,
};

use super::images::resolve_position;
use super::to_rgba;

/// Shapes without a size only show their last color.
const MIN_LENGTH: f32 = 0.001;
/// Colors that stand in for the curve between two colors with a middle.
const CURVE_STEPS: u8 = 8;

/// The colors and places of a gradient in an area. `None` if they are too large
/// for numbers.
pub(super) fn place(gradient: &StyleGradient, area: Size) -> Option<Gradient> {
    let (shape, length) = match &gradient.shape {
        StyleShape::Linear(angle) => {
            let (x, y) = angle.to_radians().sin_cos();
            line(x, -y, area)
        }
        // Halfway, the line has the same color as the other two corners.
        &StyleShape::ToCorner { right, bottom } => {
            let diagonal = area.width.hypot(area.height).max(MIN_LENGTH);
            let x = area.height / diagonal;
            let y = area.width / diagonal;
            line(
                if right { x } else { -x },
                if bottom { y } else { -y },
                area,
            )
        }
        StyleShape::Radial {
            is_circle,
            size,
            center,
        } => {
            let center = center_in(center, area);
            let radius = radius(*is_circle, size, center, area);
            let shape = GradientShape::Radial { center, radius };
            (shape, radius.width)
        }
        StyleShape::Conic { from, center } => {
            let shape = GradientShape::Conic {
                center: center_in(center, area),
                turn: from / 360.0,
            };
            (shape, 1.0)
        }
    };
    let gradient = Gradient {
        shape,
        repeating: gradient.repeating,
        stops: stops(&gradient.stops, length),
    };
    let numbers = match shape {
        GradientShape::Linear { from, to } => [from.x, from.y, to.x, to.y],
        GradientShape::Radial { center, radius } => {
            [center.x, center.y, radius.width, radius.height]
        }
        GradientShape::Conic { center, turn } => [center.x, center.y, turn, 0.0],
    };
    let mut places = gradient.stops.iter().map(|(place, _)| place);
    (places.all(|place| place.is_finite()) && numbers.iter().all(|number| number.is_finite()))
        .then_some(gradient)
}

/// A line through the middle that starts and ends where the first and the last
/// color reach a corner. `x` and `y` are its direction.
fn line(x: f32, y: f32, area: Size) -> (GradientShape, f32) {
    let length = (area.width * x).abs() + (area.height * y).abs();
    let (middle_x, middle_y) = (area.width / 2.0, area.height / 2.0);
    let end = |half: f32| Point {
        x: middle_x + x * half,
        y: middle_y + y * half,
    };
    let shape = GradientShape::Linear {
        from: end(-length / 2.0),
        to: end(length / 2.0),
    };
    (shape, length.max(MIN_LENGTH))
}

fn center_in([x, y]: &[ImagePosition; 2], area: Size) -> Point {
    Point {
        x: resolve_position(x, area.width),
        y: resolve_position(y, area.height),
    }
}

fn radius(is_circle: bool, size: &GradientSize<MarginValue>, center: Point, area: Size) -> Size {
    let near = |place: f32, side: f32| place.abs().min((side - place).abs());
    let far = |place: f32, side: f32| place.abs().max((side - place).abs());
    let both = |distance: &dyn Fn(f32, f32) -> f32| {
        let x = distance(center.x, area.width);
        let y = distance(center.y, area.height);
        [x, y]
    };
    let [x, y] = match size {
        GradientSize::Radii([x, y]) => [
            resolve_length(x, area.width).max(0.0),
            resolve_length(y, area.height).max(0.0),
        ],
        GradientSize::ClosestSide => {
            let [x, y] = both(&near);
            if is_circle { [x.min(y); 2] } else { [x, y] }
        }
        GradientSize::FarthestSide => {
            let [x, y] = both(&far);
            if is_circle { [x.max(y); 2] } else { [x, y] }
        }
        GradientSize::ClosestCorner | GradientSize::FarthestCorner => {
            let is_near = matches!(size, GradientSize::ClosestCorner);
            let [x, y] = if is_near { both(&near) } else { both(&far) };
            if is_circle {
                [x.hypot(y); 2]
            } else {
                // The ellipse of the sides, just large enough for the corner.
                [x, y].map(|side| side * std::f32::consts::SQRT_2)
            }
        }
    };
    Size {
        width: x.max(MIN_LENGTH),
        height: y.max(MIN_LENGTH),
    }
}

fn resolve_length(length: &MarginValue, basis: f32) -> f32 {
    match length {
        MarginValue::Auto => 0.0,
        MarginValue::Px(value) => *value,
        MarginValue::Percent(percent) => basis * percent / 100.0,
        MarginValue::Calc(calc) => calc.resolve(basis),
    }
}

/// Colors with their places as parts of `length`, in ascending order.
fn stops(list: &[GradientStop<MarginValue, aegis_css::Color>], length: f32) -> Vec<(f32, Rgba)> {
    // The color is missing where only the middle between two others is given.
    let mut stops: Vec<(Option<f32>, Option<Rgba>)> = list
        .iter()
        .map(|stop| {
            let part = |place: &MarginValue| resolve_length(place, length) / length;
            match stop {
                GradientStop::Color(color, place) => {
                    (place.as_ref().map(part), Some(to_rgba(*color)))
                }
                GradientStop::Middle(place) => (Some(part(place)), None),
            }
        })
        .collect();
    if let Some((place, _)) = stops.first_mut() {
        place.get_or_insert(0.0);
    }
    if let Some((place, _)) = stops.last_mut() {
        place.get_or_insert(1.0);
    }
    // No place is before an earlier one.
    let mut highest = f32::NEG_INFINITY;
    for place in stops.iter_mut().filter_map(|(place, _)| place.as_mut()) {
        highest = highest.max(*place);
        *place = highest;
    }

    let mut result: Vec<(f32, Rgba)> = Vec::with_capacity(stops.len());
    let mut middle = None;
    let mut index = 0;
    while index < stops.len() {
        // Colors without a place are spread evenly.
        let open = stops[index..]
            .iter()
            .take_while(|(place, _)| place.is_none())
            .count();
        if open > 0 {
            let start = stops[index - 1].0.unwrap_or(0.0);
            let end = stops[index + open].0.unwrap_or(1.0);
            for step in 0..open {
                let part = (step + 1) as f32 / (open + 1) as f32;
                stops[index + step].0 = Some(start + (end - start) * part);
            }
        }
        for &(place, color) in &stops[index..index + open.max(1)] {
            let place = place.unwrap_or(0.0);
            let Some(color) = color else {
                middle = Some(place);
                continue;
            };
            if let (Some(middle), Some(&start)) = (middle.take(), result.last()) {
                add_curve(&mut result, start, middle, (place, color));
            }
            result.push((place, color));
        }
        index += open.max(1);
    }
    result
}

/// Add colors between `start` and `end` so that both are mixed equally in the
/// middle.
fn add_curve(stops: &mut Vec<(f32, Rgba)>, start: (f32, Rgba), middle: f32, end: (f32, Rgba)) {
    let length = end.0 - start.0;
    let middle = (middle - start.0) / length;
    if length <= 0.0 || (middle - 0.5).abs() < 0.001 {
        return;
    }
    if middle <= 0.0 {
        stops.push((start.0, end.1));
    } else if middle >= 1.0 {
        stops.push((end.0, start.1));
    } else {
        let exponent = 0.5_f32.ln() / middle.ln();
        for step in 1..CURVE_STEPS {
            let part = f32::from(step) / f32::from(CURVE_STEPS);
            let color = start.1.mixed_with(end.1, part.powf(exponent));
            stops.push((start.0 + length * part, color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: aegis_css::Color = aegis_css::Color::rgb(255, 0, 0);
    const BLUE: aegis_css::Color = aegis_css::Color::rgb(0, 0, 255);

    fn places(list: &[GradientStop<MarginValue, aegis_css::Color>]) -> Vec<i32> {
        let stops = stops(list, 200.0);
        let percents = stops
            .iter()
            .map(|(place, _)| (place * 100.0).round() as i32);
        percents.collect()
    }

    #[test]
    fn missing_places_are_spread_evenly() {
        let color = |place: Option<f32>| GradientStop::Color(RED, place.map(MarginValue::Px));
        assert_eq!(places(&[color(None), color(None)]), [0, 100]);
        assert_eq!(
            places(&[color(None), color(None), color(None), color(Some(180.0))]),
            [0, 30, 60, 90]
        );
        // Colors never go back.
        assert_eq!(
            places(&[
                color(Some(100.0)),
                color(Some(20.0)),
                color(None),
                color(None)
            ]),
            [50, 50, 75, 100]
        );
    }

    #[test]
    fn the_middle_of_two_colors_can_move() {
        let list = [
            GradientStop::Color(RED, None),
            GradientStop::Middle(MarginValue::Percent(25.0)),
            GradientStop::Color(BLUE, None),
        ];
        let stops = stops(&list, 200.0);
        let (_, color) = stops
            .iter()
            .find(|(place, _)| (place - 0.25).abs() < 0.001)
            .expect("color at the middle");
        assert!((126..=129).contains(&color.r), "{color:?}");
        let list = [
            GradientStop::Color(RED, None),
            GradientStop::Middle(MarginValue::Px(0.0)),
            GradientStop::Color(BLUE, None),
        ];
        assert_eq!(places(&list), [0, 0, 100]);
    }

    #[test]
    fn lines_reach_the_corners() {
        let area = Size {
            width: 100.0,
            height: 50.0,
        };
        let placed = |shape| {
            let gradient = StyleGradient {
                shape,
                repeating: false,
                stops: vec![
                    GradientStop::Color(RED, None),
                    GradientStop::Color(BLUE, None),
                ],
            };
            match place(&gradient, area).expect("gradient").shape {
                GradientShape::Linear { from, to } => {
                    [from.x, from.y, to.x, to.y].map(|number| number.round() as i32)
                }
                GradientShape::Radial { center, radius } => {
                    [center.x, center.y, radius.width, radius.height]
                        .map(|number| number.round() as i32)
                }
                GradientShape::Conic { .. } => [0; 4],
            }
        };
        assert_eq!(placed(StyleShape::Linear(180.0)), [50, 0, 50, 50]);
        assert_eq!(placed(StyleShape::Linear(90.0)), [0, 25, 100, 25]);
        // 45 degrees: 53.03 from the middle to both ends.
        assert_eq!(placed(StyleShape::Linear(45.0)), [13, 63, 88, -13]);
        let corner = StyleShape::ToCorner {
            right: true,
            bottom: true,
        };
        assert_eq!(placed(corner), [30, -15, 70, 65]);

        let center = |offset: f32| ImagePosition {
            from_end: false,
            offset: MarginValue::Percent(offset),
        };
        let radial = |is_circle, size| StyleShape::Radial {
            is_circle,
            size,
            center: [center(20.0), center(50.0)],
        };
        assert_eq!(
            placed(radial(true, GradientSize::ClosestSide)),
            [20, 25, 20, 20]
        );
        assert_eq!(
            placed(radial(false, GradientSize::FarthestSide)),
            [20, 25, 80, 25]
        );
        assert_eq!(
            placed(radial(true, GradientSize::FarthestCorner)),
            [20, 25, 84, 84]
        );
        assert_eq!(
            placed(radial(false, GradientSize::ClosestCorner)),
            [20, 25, 28, 35]
        );
    }
}
