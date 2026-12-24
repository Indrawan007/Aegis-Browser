//! Gradients as images.

use aegis_css::{
    Color, ComponentValue, LengthContext, LengthPercentage, Token, parse_angle, parse_ident,
    parse_percentage, parser::trim_whitespace as trim,
};

use crate::computed::MarginValue;
use crate::engine::{resolve_color, resolve_distance};
use crate::layers::{ImagePosition, SpecifiedPosition, parse_position_parts};
use crate::parse::{SpecifiedColor, parse_color_spec, parse_non_negative_length_percentage};

/// Most parts of one gradient. Longer lists are invalid.
const MAX_STOPS: usize = 100;

/// A gradient with computed lengths `L`, colors `C`, and positions `P`.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient<L = MarginValue, C = Color, P = ImagePosition> {
    pub shape: GradientShape<L, P>,
    pub repeating: bool,
    /// At least two of them are colors, among them the first and the last one.
    pub stops: Vec<GradientStop<L, C>>,
}

pub type SpecifiedGradient = Gradient<LengthPercentage, SpecifiedColor, SpecifiedPosition>;

#[derive(Clone, Debug, PartialEq)]
pub enum GradientShape<L, P> {
    /// Along a line in this direction, in degrees from the top.
    Linear(f32),
    /// Along a line towards a corner.
    ToCorner {
        right: bool,
        bottom: bool,
    },
    Radial {
        is_circle: bool,
        size: GradientSize<L>,
        center: [P; 2],
    },
    /// Around a point, from this angle in degrees.
    Conic {
        from: f32,
        center: [P; 2],
    },
}

/// How far a radial gradient reaches.
#[derive(Clone, Debug, PartialEq)]
pub enum GradientSize<L> {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    /// Horizontal and vertical radius.
    Radii([L; 2]),
}

#[derive(Clone, Debug, PartialEq)]
pub enum GradientStop<L, C> {
    /// A color, and where it is on the way. Conic gradients have percentages of
    /// a whole turn.
    Color(C, Option<L>),
    /// Where the color between two others is.
    Middle(L),
}

type Items<'a> = &'a [&'a [ComponentValue]];
type SpecifiedShape = GradientShape<LengthPercentage, SpecifiedPosition>;

impl SpecifiedGradient {
    /// Parse a function that ends with `gradient`. `None` for invalid ones.
    pub(crate) fn parse(name: &str, arguments: &[ComponentValue]) -> Option<Self> {
        let old_name = name.strip_prefix("-webkit-");
        let name = old_name.unwrap_or(name);
        let plain_name = name.strip_prefix("repeating-");
        let repeating = plain_name.is_some();
        let name = plain_name.unwrap_or(name);

        // White space is often left out after a function.
        let parts: Vec<Vec<&[ComponentValue]>> = arguments
            .split(|value| matches!(value.as_token(), Some(Token::Comma)))
            .map(|part| {
                let items = part.iter().filter(|value| !value.is_whitespace());
                items.map(std::slice::from_ref).collect()
            })
            .collect();
        if parts.len() > MAX_STOPS {
            return None;
        }
        let first = parts.first()?;
        let (words, has_space) = without_color_space(first);
        let (shape, default) = match (name, old_name.is_some()) {
            ("linear-gradient", false) => (parse_line(&words), GradientShape::Linear(180.0)),
            ("linear-gradient", true) => (parse_old_line(&words), GradientShape::Linear(180.0)),
            ("radial-gradient", false) => {
                let default = GradientShape::Radial {
                    is_circle: false,
                    size: GradientSize::FarthestCorner,
                    center: SpecifiedPosition::centers(),
                };
                (parse_radial(&words), default)
            }
            ("conic-gradient", false) => {
                let default = GradientShape::Conic {
                    from: 0.0,
                    center: SpecifiedPosition::centers(),
                };
                (parse_conic(&words), default)
            }
            _ => return None,
        };
        let is_shape = shape.is_some() || has_space && words.is_empty();
        let shape = shape.unwrap_or(default);
        let is_conic = matches!(shape, GradientShape::Conic { .. });

        let mut stops = Vec::new();
        for part in &parts[usize::from(is_shape)..] {
            add_stops(part, is_conic, &mut stops)?;
        }
        let is_middle = |stop: &GradientStop<_, _>| matches!(stop, GradientStop::Middle(_));
        let is_valid = stops.iter().filter(|stop| !is_middle(stop)).count() >= 2
            && !stops.first().is_some_and(is_middle)
            && !stops.last().is_some_and(is_middle)
            && !stops.windows(2).any(|pair| pair.iter().all(is_middle));
        is_valid.then_some(Self {
            shape,
            repeating,
            stops,
        })
    }

    pub(crate) fn compute(&self, context: &LengthContext, current: Color) -> Gradient {
        let length = |length: &LengthPercentage| resolve_distance(length, context);
        let place = |center: &[SpecifiedPosition; 2]| {
            center
                .each_ref()
                .map(|position| position.compute(context))
        };
        let shape = match &self.shape {
            GradientShape::Linear(angle) => GradientShape::Linear(*angle),
            &GradientShape::ToCorner { right, bottom } => {
                GradientShape::ToCorner { right, bottom }
            }
            GradientShape::Radial {
                is_circle,
                size,
                center,
            } => GradientShape::Radial {
                is_circle: *is_circle,
                size: match size {
                    GradientSize::ClosestSide => GradientSize::ClosestSide,
                    GradientSize::FarthestSide => GradientSize::FarthestSide,
                    GradientSize::ClosestCorner => GradientSize::ClosestCorner,
                    GradientSize::FarthestCorner => GradientSize::FarthestCorner,
                    GradientSize::Radii(radii) => GradientSize::Radii(radii.each_ref().map(length)),
                },
                center: place(center),
            },
            GradientShape::Conic { from, center } => GradientShape::Conic {
                from: *from,
                center: place(center),
            },
        };
        let stops = self.stops.iter().map(|stop| match stop {
            GradientStop::Color(color, place) => {
                GradientStop::Color(resolve_color(*color, current), place.as_ref().map(length))
            }
            GradientStop::Middle(place) => GradientStop::Middle(length(place)),
        });
        Gradient {
            shape,
            repeating: self.repeating,
            stops: stops.collect(),
        }
    }
}

fn keyword(item: &[ComponentValue]) -> Option<String> {
    parse_ident(item).map(str::to_ascii_lowercase)
}

/// Leave out `in` and the name of a color space, which is not supported. Colors
/// are always mixed in sRGB.
fn without_color_space<'a>(items: &[&'a [ComponentValue]]) -> (Vec<&'a [ComponentValue]>, bool) {
    let is = |item: &[ComponentValue], names: &[&str]| {
        keyword(item).is_some_and(|name| names.contains(&name.as_str()))
    };
    let Some(start) = items.iter().position(|item| is(item, &["in"])) else {
        return (items.to_vec(), false);
    };
    let (before, space) = items.split_at(start);
    let rest = space.get(2..).unwrap_or_default();
    let rest = match rest {
        [way, hue, rest @ ..]
            if is(way, &["shorter", "longer", "increasing", "decreasing"])
                && is(hue, &["hue"]) =>
        {
            rest
        }
        _ => rest,
    };
    ([before, rest].concat(), true)
}

/// Whether `right` and `bottom` are among the names of sides. `None` for an axis
/// that is not named.
fn parse_sides(items: Items<'_>) -> Option<[Option<bool>; 2]> {
    let mut sides = [None; 2];
    for item in items {
        let (axis, is_end) = match keyword(item)?.as_str() {
            "left" => (0, false),
            "right" => (0, true),
            "top" => (1, false),
            "bottom" => (1, true),
            _ => return None,
        };
        if sides[axis].replace(is_end).is_some() {
            return None;
        }
    }
    Some(sides)
}

fn towards(sides: [Option<bool>; 2]) -> Option<SpecifiedShape> {
    Some(match sides {
        [None, None] => return None,
        [Some(right), None] => GradientShape::Linear(if right { 90.0 } else { 270.0 }),
        [None, Some(bottom)] => GradientShape::Linear(if bottom { 180.0 } else { 0.0 }),
        [Some(right), Some(bottom)] => GradientShape::ToCorner { right, bottom },
    })
}

fn parse_line(items: Items<'_>) -> Option<SpecifiedShape> {
    match items {
        [to, sides @ ..] if keyword(to).as_deref() == Some("to") => towards(parse_sides(sides)?),
        [angle] => parse_angle(angle).map(GradientShape::Linear),
        _ => None,
    }
}

/// The line of a gradient with a prefix: it names the side where the gradient
/// starts, and angles start at the right and go the other way.
fn parse_old_line(items: Items<'_>) -> Option<SpecifiedShape> {
    if let [angle] = items
        && let Some(angle) = parse_angle(angle)
    {
        return Some(GradientShape::Linear(90.0 - angle));
    }
    towards(parse_sides(items)?.map(|side| side.map(|is_end| !is_end)))
}

/// Split at `at` and parse the position after it.
fn parse_center(items: Items<'_>) -> Option<(Items<'_>, [SpecifiedPosition; 2])> {
    let at = items
        .iter()
        .position(|item| keyword(item).as_deref() == Some("at"));
    match at {
        Some(at) => Some((&items[..at], parse_position_parts(&items[at + 1..])?)),
        None => Some((items, SpecifiedPosition::centers())),
    }
}

fn parse_radial(items: Items<'_>) -> Option<SpecifiedShape> {
    if items.is_empty() {
        return None;
    }
    let (words, center) = parse_center(items)?;
    let mut shape = None;
    let mut size = None;
    let mut radii = Vec::new();
    for word in words {
        let Some(name) = keyword(word) else {
            radii.push(parse_non_negative_length_percentage(word)?);
            continue;
        };
        let new_size = match name.as_str() {
            "circle" | "ellipse" => {
                if shape.replace(name == "circle").is_some() {
                    return None;
                }
                continue;
            }
            "closest-side" => GradientSize::ClosestSide,
            "farthest-side" => GradientSize::FarthestSide,
            "closest-corner" => GradientSize::ClosestCorner,
            "farthest-corner" => GradientSize::FarthestCorner,
            _ => return None,
        };
        if size.replace(new_size).is_some() {
            return None;
        }
    }
    let (is_circle, size) = match (radii.as_slice(), size) {
        ([], size) => (
            shape.unwrap_or(false),
            size.unwrap_or(GradientSize::FarthestCorner),
        ),
        ([radius], None) if shape != Some(false) && !radius.has_percentage() => (
            true,
            GradientSize::Radii([radius.clone(), radius.clone()]),
        ),
        ([x, y], None) if shape != Some(true) => {
            (false, GradientSize::Radii([x.clone(), y.clone()]))
        }
        _ => return None,
    };
    Some(GradientShape::Radial {
        is_circle,
        size,
        center,
    })
}

fn parse_conic(items: Items<'_>) -> Option<SpecifiedShape> {
    if items.is_empty() {
        return None;
    }
    let (words, center) = parse_center(items)?;
    let from = match words {
        [] => 0.0,
        [from, angle] if keyword(from).as_deref() == Some("from") => parse_angle(angle)?,
        _ => return None,
    };
    Some(GradientShape::Conic { from, center })
}

/// Parse a color with up to two places, or a place.
fn add_stops(
    items: Items<'_>,
    is_conic: bool,
    stops: &mut Vec<GradientStop<LengthPercentage, SpecifiedColor>>,
) -> Option<()> {
    let place = |item: &[ComponentValue]| {
        if !is_conic {
            return LengthPercentage::parse(item);
        }
        let percent = parse_percentage(item);
        let percent = percent.or_else(|| Some(parse_angle(trim(item))? / 3.6))?;
        Some(LengthPercentage::Percent(percent))
    };
    if let [item] = items
        && let Some(place) = place(item)
    {
        stops.push(GradientStop::Middle(place));
        return Some(());
    }
    let (color, places) = match (items.split_first()?, items.split_last()?) {
        ((first, rest), _) if parse_color_spec(first).is_some() => (first, rest),
        (_, (last, rest)) => (last, rest),
    };
    let color = parse_color_spec(color)?;
    match places {
        [] => stops.push(GradientStop::Color(color, None)),
        [_] | [_, _] => {
            for item in places {
                stops.push(GradientStop::Color(color, Some(place(item)?)));
            }
        }
        _ => return None,
    }
    Some(())
}
