//! Shadows of boxes.

use aegis_css::{Color, ComponentValue, LengthContext, LengthPercentage, Token, parse_ident};

use crate::engine::resolve_color;
use crate::parse::{SpecifiedColor, parse_color_spec};

/// Most shadows of one element. Longer lists are invalid.
const MAX_SHADOWS: usize = 32;

/// One shadow, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    pub x: f32,
    pub y: f32,
    /// How wide the soft edge is.
    pub blur: f32,
    /// How much larger than the box the shadow is.
    pub spread: f32,
    pub color: Color,
    /// Whether the shadow falls into the box.
    pub inset: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpecifiedShadow {
    /// Horizontal and vertical offset, blur, and spread.
    lengths: [LengthPercentage; 4],
    color: SpecifiedColor,
    inset: bool,
}

impl SpecifiedShadow {
    pub(crate) fn compute(&self, context: &LengthContext, current: Color) -> BoxShadow {
        let lengths = self.lengths.each_ref();
        let [x, y, blur, spread] =
            lengths.map(|length| length.resolve(context, 0.0).unwrap_or(0.0));
        BoxShadow {
            x,
            y,
            blur: blur.max(0.0),
            spread,
            color: resolve_color(self.color, current),
            inset: self.inset,
        }
    }
}

/// The value of `box-shadow`, starting with the topmost shadow.
pub(crate) fn parse_box_shadow(values: &[ComponentValue]) -> Option<Vec<SpecifiedShadow>> {
    if parse_ident(values).is_some_and(|name| name.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }
    let parts: Vec<_> = values
        .split(|value| matches!(value.as_token(), Some(Token::Comma)))
        .collect();
    if parts.len() > MAX_SHADOWS {
        return None;
    }
    parts.into_iter().map(parse_shadow).collect()
}

fn parse_shadow(values: &[ComponentValue]) -> Option<SpecifiedShadow> {
    let mut lengths = Vec::new();
    let mut color = None;
    let mut inset = false;
    let mut has_ended = false;
    // White space is often left out after a function.
    for value in values.iter().filter(|value| !value.is_whitespace()) {
        let item = std::slice::from_ref(value);
        if let Some(length) = LengthPercentage::parse(item) {
            // All lengths stand together.
            if has_ended || lengths.len() == 4 || length.has_percentage() {
                return None;
            }
            lengths.push(length);
            continue;
        }
        has_ended = !lengths.is_empty();
        if parse_ident(item).is_some_and(|name| name.eq_ignore_ascii_case("inset")) {
            if inset {
                return None;
            }
            inset = true;
        } else if color.replace(parse_color_spec(item)?).is_some() {
            return None;
        }
    }
    let is_negative =
        matches!(lengths.get(2), Some(LengthPercentage::Length(blur)) if blur.value < 0.0);
    if lengths.len() < 2 || is_negative {
        return None;
    }
    lengths.resize(4, LengthPercentage::Length(ZERO));
    Some(SpecifiedShadow {
        lengths: lengths.try_into().ok()?,
        color: color.unwrap_or(SpecifiedColor::CurrentColor),
        inset,
    })
}

const ZERO: aegis_css::Length = aegis_css::Length::new(0.0, aegis_css::LengthUnit::Px);
