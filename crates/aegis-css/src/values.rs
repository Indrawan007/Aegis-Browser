//! Typed CSS value primitives: colors, lengths, percentages, and numbers.

use crate::calc::{Calc, MathValue, parse_math};
use crate::parser::{ComponentValue, trim_whitespace};
use crate::tokenizer::Token;

/// Parsed CSS color in 8-bit sRGB with alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(255, 255, 255);

    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parse a color from component values. Supports named colors, hex,
    /// `rgb()`/`rgba()`, `hsl()`/`hsla()`, and `light-dark()`.
    #[must_use]
    pub fn parse(values: &[ComponentValue]) -> Option<Self> {
        let values = trim_whitespace(values);
        if values.len() != 1 {
            return None;
        }
        match &values[0] {
            ComponentValue::Token(Token::Ident(name)) => named_color(name),
            ComponentValue::Token(Token::Hash { value, .. }) => parse_hex(value),
            ComponentValue::Function { name, arguments } => {
                if name.eq_ignore_ascii_case("rgb") || name.eq_ignore_ascii_case("rgba") {
                    parse_rgb_args(arguments)
                } else if name.eq_ignore_ascii_case("hsl") || name.eq_ignore_ascii_case("hsla") {
                    parse_hsl_args(arguments)
                } else if name.eq_ignore_ascii_case("light-dark") {
                    // Pages are always shown in the light scheme.
                    let comma = |value: &ComponentValue| {
                        matches!(value, ComponentValue::Token(Token::Comma))
                    };
                    let (light, dark) = arguments.split_at(arguments.iter().position(comma)?);
                    Self::parse(&dark[1..])?;
                    Self::parse(light)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

/// Returns true if `name` is a recognized CSS named color.
#[must_use]
pub fn is_color_ident(name: &str) -> bool {
    named_color(name).is_some()
}

/// Parse a hex color body (without leading `#`).
fn parse_hex(hex: &str) -> Option<Color> {
    let chars: Vec<char> = hex.chars().collect();
    let digit = |ch: char| ch.to_digit(16).map(|value| value as u8);
    match chars.len() {
        3 | 4 => {
            let r = digit(chars[0])?;
            let g = digit(chars[1])?;
            let b = digit(chars[2])?;
            let a = if chars.len() == 4 {
                digit(chars[3])? * 17
            } else {
                255
            };
            Some(Color::rgba(r * 17, g * 17, b * 17, a))
        }
        6 | 8 => {
            let byte = |hi: char, lo: char| -> Option<u8> { Some(digit(hi)? * 16 + digit(lo)?) };
            let r = byte(chars[0], chars[1])?;
            let g = byte(chars[2], chars[3])?;
            let b = byte(chars[4], chars[5])?;
            let a = if chars.len() == 8 {
                byte(chars[6], chars[7])?
            } else {
                255
            };
            Some(Color::rgba(r, g, b, a))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Channel {
    Number(f32),
    Percent(f32),
}

impl Channel {
    fn parse(value: &ComponentValue) -> Option<Self> {
        match value.as_token()? {
            Token::Number { value, .. } if value.is_finite() => Some(Self::Number(*value as f32)),
            Token::Percentage(value) if value.is_finite() => Some(Self::Percent(*value as f32)),
            _ => None,
        }
    }

    fn to_rgb_channel(self) -> u8 {
        let raw = match self {
            Self::Number(value) => value,
            Self::Percent(value) => value * 255.0 / 100.0,
        };
        clamp_round(raw, 0.0, 255.0)
    }

    fn to_alpha(self) -> u8 {
        let raw = match self {
            Self::Number(value) => value,
            Self::Percent(value) => value / 100.0,
        };
        clamp_round(raw * 255.0, 0.0, 255.0)
    }

    fn to_percent(self) -> f32 {
        match self {
            Self::Number(value) => value,
            Self::Percent(value) => value,
        }
    }
}

fn clamp_round(value: f32, min: f32, max: f32) -> u8 {
    if !value.is_finite() {
        return 0;
    }
    value.clamp(min, max).round() as u8
}

fn split_arguments(arguments: &[ComponentValue]) -> Option<Vec<Vec<&ComponentValue>>> {
    let has_comma = arguments
        .iter()
        .any(|value| matches!(value.as_token(), Some(Token::Comma)));
    if has_comma {
        let mut groups: Vec<Vec<&ComponentValue>> = vec![Vec::new()];
        for value in arguments {
            if matches!(value.as_token(), Some(Token::Comma)) {
                groups.push(Vec::new());
            } else if !value.is_whitespace() {
                groups.last_mut()?.push(value);
            }
        }
        if groups.iter().any(Vec::is_empty) {
            return None;
        }
        Some(groups)
    } else {
        let mut groups: Vec<Vec<&ComponentValue>> = Vec::new();
        let mut current = Vec::new();
        for value in arguments {
            if value.is_whitespace() || matches!(value.as_token(), Some(Token::Delim('/'))) {
                if !current.is_empty() {
                    groups.push(std::mem::take(&mut current));
                }
            } else {
                current.push(value);
            }
        }
        if !current.is_empty() {
            groups.push(current);
        }
        if groups.iter().any(Vec::is_empty) {
            return None;
        }
        Some(groups)
    }
}

fn parse_rgb_args(arguments: &[ComponentValue]) -> Option<Color> {
    let groups = split_arguments(arguments)?;
    if groups.len() != 3 && groups.len() != 4 {
        return None;
    }
    let channels: Vec<Channel> = groups
        .iter()
        .map(|group| {
            if group.len() != 1 {
                return None;
            }
            Channel::parse(group[0])
        })
        .collect::<Option<Vec<_>>>()?;
    let r = channels[0].to_rgb_channel();
    let g = channels[1].to_rgb_channel();
    let b = channels[2].to_rgb_channel();
    let a = channels.get(3).map_or(255, |channel| channel.to_alpha());
    Some(Color::rgba(r, g, b, a))
}

fn parse_hsl_args(arguments: &[ComponentValue]) -> Option<Color> {
    let groups = split_arguments(arguments)?;
    if groups.len() != 3 && groups.len() != 4 {
        return None;
    }
    let hue = parse_hue(groups[0].as_slice())?;
    let saturation = parse_percent_group(groups[1].as_slice())?;
    let lightness = parse_percent_group(groups[2].as_slice())?;
    let alpha = if let Some(group) = groups.get(3) {
        parse_alpha_group(group.as_slice())?
    } else {
        255
    };

    let h = ((hue % 360.0) + 360.0) % 360.0 / 360.0;
    let s = (saturation / 100.0).clamp(0.0, 1.0);
    let l = (lightness / 100.0).clamp(0.0, 1.0);
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        (
            hue_to_channel(p, q, h + 1.0 / 3.0),
            hue_to_channel(p, q, h),
            hue_to_channel(p, q, h - 1.0 / 3.0),
        )
    };
    Some(Color::rgba(
        clamp_round(r * 255.0, 0.0, 255.0),
        clamp_round(g * 255.0, 0.0, 255.0),
        clamp_round(b * 255.0, 0.0, 255.0),
        alpha,
    ))
}

fn hue_to_channel(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn parse_hue(group: &[&ComponentValue]) -> Option<f32> {
    if group.len() != 1 {
        return None;
    }
    match group[0].as_token()? {
        Token::Number { value, .. } if value.is_finite() => Some(*value as f32),
        Token::Dimension { value, unit, .. } if value.is_finite() => {
            let value = *value as f32;
            match unit.to_ascii_lowercase().as_str() {
                "deg" => Some(value),
                "rad" => Some(value.to_degrees()),
                "grad" => Some(value * 0.9),
                "turn" => Some(value * 360.0),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Parse a single angle, in degrees.
#[must_use]
pub fn parse_angle(values: &[ComponentValue]) -> Option<f32> {
    let [value] = trim_whitespace(values) else {
        return None;
    };
    // Only zero can be without a unit.
    let is_other_number =
        matches!(value.as_token(), Some(Token::Number { value, .. }) if *value != 0.0);
    parse_hue(&[value]).filter(|_| !is_other_number)
}

fn parse_percent_group(group: &[&ComponentValue]) -> Option<f32> {
    if group.len() != 1 {
        return None;
    }
    Channel::parse(group[0]).map(Channel::to_percent)
}

fn parse_alpha_group(group: &[&ComponentValue]) -> Option<u8> {
    if group.len() != 1 {
        return None;
    }
    Channel::parse(group[0]).map(Channel::to_alpha)
}

/// Length units supported by the M2 style engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthUnit {
    Px,
    Em,
    Rem,
    Ex,
    Ch,
    Vw,
    Vh,
    Vmin,
    Vmax,
    Pt,
    Pc,
    In,
    Cm,
    Mm,
    Q,
}

/// A length with its unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Length {
    pub value: f32,
    pub unit: LengthUnit,
}

impl Length {
    #[must_use]
    pub const fn new(value: f32, unit: LengthUnit) -> Self {
        Self { value, unit }
    }

    /// Parse a single dimension token or unitless zero.
    #[must_use]
    pub fn parse(values: &[ComponentValue]) -> Option<Self> {
        let values = trim_whitespace(values);
        if values.len() != 1 {
            return None;
        }
        match values[0].as_token()? {
            Token::Number { value, .. } if *value == 0.0 => Some(Self::new(0.0, LengthUnit::Px)),
            Token::Dimension { value, unit, .. } if value.is_finite() => {
                let unit = match unit.to_ascii_lowercase().as_str() {
                    "px" => LengthUnit::Px,
                    "em" => LengthUnit::Em,
                    "rem" => LengthUnit::Rem,
                    "ex" => LengthUnit::Ex,
                    "ch" => LengthUnit::Ch,
                    "vw" => LengthUnit::Vw,
                    "vh" => LengthUnit::Vh,
                    "vmin" => LengthUnit::Vmin,
                    "vmax" => LengthUnit::Vmax,
                    "pt" => LengthUnit::Pt,
                    "pc" => LengthUnit::Pc,
                    "in" => LengthUnit::In,
                    "cm" => LengthUnit::Cm,
                    "mm" => LengthUnit::Mm,
                    "q" => LengthUnit::Q,
                    _ => return None,
                };
                Some(Self::new(*value as f32, unit))
            }
            _ => None,
        }
    }

    /// Resolve this length to CSS pixels in `context`.
    #[must_use]
    pub fn to_px(self, context: &LengthContext) -> Option<f32> {
        if !self.value.is_finite() {
            return None;
        }
        let px = match self.unit {
            LengthUnit::Px => self.value,
            LengthUnit::Em => self.value * context.font_size,
            LengthUnit::Rem => self.value * context.root_font_size,
            LengthUnit::Ex => self.value * context.font_size * 0.5,
            LengthUnit::Ch => self.value * context.font_size * 0.5,
            LengthUnit::Vw => self.value * context.viewport_width / 100.0,
            LengthUnit::Vh => self.value * context.viewport_height / 100.0,
            LengthUnit::Vmin => {
                self.value * context.viewport_width.min(context.viewport_height) / 100.0
            }
            LengthUnit::Vmax => {
                self.value * context.viewport_width.max(context.viewport_height) / 100.0
            }
            LengthUnit::Pt => self.value * 96.0 / 72.0,
            LengthUnit::Pc => self.value * 16.0,
            LengthUnit::In => self.value * 96.0,
            LengthUnit::Cm => self.value * 96.0 / 2.54,
            LengthUnit::Mm => self.value * 96.0 / 25.4,
            LengthUnit::Q => self.value * 96.0 / 101.6,
        };
        px.is_finite().then_some(px)
    }
}

/// Context needed to resolve font- and viewport-relative lengths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LengthContext {
    pub font_size: f32,
    pub root_font_size: f32,
    pub viewport_width: f32,
    pub viewport_height: f32,
}

/// A length or percentage value.
#[derive(Clone, Debug, PartialEq)]
pub enum LengthPercentage {
    Length(Length),
    Percent(f32),
    Calc(Calc),
}

impl LengthPercentage {
    #[must_use]
    pub fn parse(values: &[ComponentValue]) -> Option<Self> {
        let values = trim_whitespace(values);
        if values.len() != 1 {
            return None;
        }
        if let Some(Token::Percentage(value)) = values[0].as_token() {
            if !value.is_finite() {
                return None;
            }
            return Some(Self::Percent(*value as f32));
        }
        if let Some(MathValue::Length(calc)) = parse_math(values) {
            return Some(Self::Calc(calc));
        }
        Length::parse(values).map(Self::Length)
    }

    /// Whether the value contains a percentage.
    #[must_use]
    pub fn has_percentage(&self) -> bool {
        match self {
            Self::Length(_) => false,
            Self::Percent(_) => true,
            Self::Calc(calc) => calc.has_percentage(),
        }
    }

    /// Convert to pixels, except for percentages.
    #[must_use]
    pub fn compute(&self, context: &LengthContext) -> Self {
        match self {
            Self::Length(length) => {
                let px = length.to_px(context).unwrap_or(0.0);
                Self::Length(Length::new(px, LengthUnit::Px))
            }
            Self::Percent(percent) => Self::Percent(*percent),
            Self::Calc(calc) => calc.compute(context),
        }
    }

    /// Resolve to pixels, resolving percentages against `percent_basis`.
    #[must_use]
    pub fn resolve(&self, context: &LengthContext, percent_basis: f32) -> Option<f32> {
        match self {
            Self::Calc(calc) => Some(calc.to_px(context, percent_basis)),
            Self::Length(length) => length.to_px(context),
            Self::Percent(value) => {
                let resolved = *value * percent_basis / 100.0;
                resolved.is_finite().then_some(resolved)
            }
        }
    }
}

/// Parse a single number, which can be the result of a math function.
#[must_use]
pub fn parse_number(values: &[ComponentValue]) -> Option<f64> {
    let values = trim_whitespace(values);
    if values.len() != 1 {
        return None;
    }
    if let Some(MathValue::Number(number)) = parse_math(values) {
        return Some(number);
    }
    match values[0].as_token()? {
        Token::Number { value, .. } if value.is_finite() => Some(*value),
        _ => None,
    }
}

/// Parse an integer. The result of a math function is rounded.
#[must_use]
pub fn parse_integer(values: &[ComponentValue]) -> Option<i32> {
    let values = trim_whitespace(values);
    if values.len() != 1 {
        return None;
    }
    if let Some(MathValue::Number(number)) = parse_math(values) {
        #[allow(clippy::cast_possible_truncation)]
        return Some((number + 0.5).floor() as i32);
    }
    match values[0].as_token()? {
        Token::Number {
            value,
            integer: true,
        } if *value >= f64::from(i32::MIN)
            && *value <= f64::from(i32::MAX)
            && value.fract() == 0.0 =>
        {
            #[allow(clippy::cast_possible_truncation)]
            Some(*value as i32)
        }
        _ => None,
    }
}

/// Parse a single percentage component value.
#[must_use]
pub fn parse_percentage(values: &[ComponentValue]) -> Option<f32> {
    let values = trim_whitespace(values);
    if values.len() != 1 {
        return None;
    }
    match values[0].as_token()? {
        Token::Percentage(value) if value.is_finite() => Some(*value as f32),
        _ => None,
    }
}

/// Parse a single identifier.
#[must_use]
pub fn parse_ident(values: &[ComponentValue]) -> Option<&str> {
    let values = trim_whitespace(values);
    if values.len() != 1 {
        return None;
    }
    values[0].as_ident()
}

fn named_color(name: &str) -> Option<Color> {
    let lower = name.to_ascii_lowercase();
    let hex = match lower.as_str() {
        "transparent" => return Some(Color::TRANSPARENT),
        "black" => 0x000000,
        "silver" => 0xc0c0c0,
        "gray" | "grey" => 0x808080,
        "white" => 0xffffff,
        "maroon" => 0x800000,
        "red" => 0xff0000,
        "purple" => 0x800080,
        "fuchsia" | "magenta" => 0xff00ff,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "olive" => 0x808000,
        "yellow" => 0xffff00,
        "navy" => 0x000080,
        "blue" => 0x0000ff,
        "teal" => 0x008080,
        "aqua" | "cyan" => 0x00ffff,
        "orange" => 0xffa500,
        "aliceblue" => 0xf0f8ff,
        "antiquewhite" => 0xfaebd7,
        "aquamarine" => 0x7fffd4,
        "azure" => 0xf0ffff,
        "beige" => 0xf5f5dc,
        "bisque" => 0xffe4c4,
        "blanchedalmond" => 0xffebcd,
        "blueviolet" => 0x8a2be2,
        "brown" => 0xa52a2a,
        "burlywood" => 0xdeb887,
        "cadetblue" => 0x5f9ea0,
        "chartreuse" => 0x7fff00,
        "chocolate" => 0xd2691e,
        "coral" => 0xff7f50,
        "cornflowerblue" => 0x6495ed,
        "cornsilk" => 0xfff8dc,
        "crimson" => 0xdc143c,
        "darkblue" => 0x00008b,
        "darkcyan" => 0x008b8b,
        "darkgoldenrod" => 0xb8860b,
        "darkgray" | "darkgrey" => 0xa9a9a9,
        "darkgreen" => 0x006400,
        "darkkhaki" => 0xbdb76b,
        "darkmagenta" => 0x8b008b,
        "darkolivegreen" => 0x556b2f,
        "darkorange" => 0xff8c00,
        "darkorchid" => 0x9932cc,
        "darkred" => 0x8b0000,
        "darksalmon" => 0xe9967a,
        "darkseagreen" => 0x8fbc8f,
        "darkslateblue" => 0x483d8b,
        "darkslategray" | "darkslategrey" => 0x2f4f4f,
        "darkturquoise" => 0x00ced1,
        "darkviolet" => 0x9400d3,
        "deeppink" => 0xff1493,
        "deepskyblue" => 0x00bfff,
        "dimgray" | "dimgrey" => 0x696969,
        "dodgerblue" => 0x1e90ff,
        "firebrick" => 0xb22222,
        "floralwhite" => 0xfffaf0,
        "forestgreen" => 0x228b22,
        "gainsboro" => 0xdcdcdc,
        "ghostwhite" => 0xf8f8ff,
        "gold" => 0xffd700,
        "goldenrod" => 0xdaa520,
        "greenyellow" => 0xadff2f,
        "honeydew" => 0xf0fff0,
        "hotpink" => 0xff69b4,
        "indianred" => 0xcd5c5c,
        "indigo" => 0x4b0082,
        "ivory" => 0xfffff0,
        "khaki" => 0xf0e68c,
        "lavender" => 0xe6e6fa,
        "lavenderblush" => 0xfff0f5,
        "lawngreen" => 0x7cfc00,
        "lemonchiffon" => 0xfffacd,
        "lightblue" => 0xadd8e6,
        "lightcoral" => 0xf08080,
        "lightcyan" => 0xe0ffff,
        "lightgray" | "lightgrey" => 0xd3d3d3,
        "lightgreen" => 0x90ee90,
        "lightpink" => 0xffb6c1,
        "lightsalmon" => 0xffa07a,
        "lightseagreen" => 0x20b2aa,
        "lightskyblue" => 0x87cefa,
        "lightslategray" | "lightslategrey" => 0x778899,
        "lightsteelblue" => 0xb0c4de,
        "lightyellow" => 0xffffe0,
        "limegreen" => 0x32cd32,
        "linen" => 0xfaf0e6,
        "mediumaquamarine" => 0x66cdaa,
        "mediumblue" => 0x0000cd,
        "mediumorchid" => 0xba55d3,
        "mediumpurple" => 0x9370db,
        "mediumseagreen" => 0x3cb371,
        "mediumslateblue" => 0x7b68ee,
        "mediumspringgreen" => 0x00fa9a,
        "mediumturquoise" => 0x48d1cc,
        "mediumvioletred" => 0xc71585,
        "midnightblue" => 0x191970,
        "mintcream" => 0xf5fffa,
        "mistyrose" => 0xffe4e1,
        "moccasin" => 0xffe4b5,
        "navajowhite" => 0xffdead,
        "oldlace" => 0xfdf5e6,
        "olivedrab" => 0x6b8e23,
        "orangered" => 0xff4500,
        "orchid" => 0xda70d6,
        "palegoldenrod" => 0xeee8aa,
        "palegreen" => 0x98fb98,
        "paleturquoise" => 0xafeeee,
        "palevioletred" => 0xdb7093,
        "papayawhip" => 0xffefd5,
        "peachpuff" => 0xffdab9,
        "peru" => 0xcd853f,
        "pink" => 0xffc0cb,
        "plum" => 0xdda0dd,
        "powderblue" => 0xb0e0e6,
        "rebeccapurple" => 0x663399,
        "rosybrown" => 0xbc8f8f,
        "royalblue" => 0x4169e1,
        "saddlebrown" => 0x8b4513,
        "salmon" => 0xfa8072,
        "sandybrown" => 0xf4a460,
        "seagreen" => 0x2e8b57,
        "seashell" => 0xfff5ee,
        "sienna" => 0xa0522d,
        "skyblue" => 0x87ceeb,
        "slateblue" => 0x6a5acd,
        "slategray" | "slategrey" => 0x708090,
        "snow" => 0xfffafa,
        "springgreen" => 0x00ff7f,
        "steelblue" => 0x4682b4,
        "tan" => 0xd2b48c,
        "thistle" => 0xd8bfd8,
        "tomato" => 0xff6347,
        "turquoise" => 0x40e0d0,
        "violet" => 0xee82ee,
        "wheat" => 0xf5deb3,
        "whitesmoke" => 0xf5f5f5,
        "yellowgreen" => 0x9acd32,
        _ => return None,
    };
    Some(Color::rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    ))
}
