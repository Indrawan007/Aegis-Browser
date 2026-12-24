//! Media query foundation: media types, width/height/orientation features,
//! and `prefers-color-scheme`.

use crate::parser::{BlockKind, ComponentValue, trim_whitespace};
use crate::tokenizer::Token;
use crate::values::{LengthContext, LengthPercentage};

/// A comma-separated list of media queries (logical OR).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQueryList {
    pub queries: Vec<MediaQuery>,
}

impl MediaQueryList {
    /// Parse a media query list from component values. Returns `None` if no
    /// valid query could be parsed.
    #[must_use]
    pub fn parse(values: &[ComponentValue]) -> Option<Self> {
        let trimmed = trim_whitespace(values);
        if trimmed.is_empty() {
            return None;
        }
        let mut queries = Vec::new();
        let mut start = 0;
        for index in 0..=trimmed.len() {
            let separator =
                index == trimmed.len() || matches!(trimmed[index].as_token(), Some(Token::Comma));
            if !separator {
                continue;
            }
            if let Some(query) = parse_query(trim_whitespace(&trimmed[start..index])) {
                queries.push(query);
            }
            start = index + 1;
        }
        if queries.is_empty() {
            None
        } else {
            Some(Self { queries })
        }
    }

    /// Convenience parser for media query strings.
    #[must_use]
    pub fn parse_str(input: &str) -> Option<Self> {
        Self::parse(&crate::parser::parse_component_values(input))
    }

    #[must_use]
    pub fn matches(&self, context: &MediaContext) -> bool {
        self.queries.iter().any(|query| query.matches(context))
    }
}

/// A single media query.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQuery {
    pub negated: bool,
    pub media_type: MediaType,
    pub conditions: Vec<MediaFeature>,
}

impl MediaQuery {
    #[must_use]
    pub fn matches(&self, context: &MediaContext) -> bool {
        let matches = self.media_type.matches(&context.media_type)
            && self
                .conditions
                .iter()
                .all(|feature| feature.matches(context));
        if self.negated { !matches } else { matches }
    }
}

/// Media type. Unknown types never match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaType {
    All,
    Screen,
    Print,
    Speech,
    Other(String),
}

impl MediaType {
    fn parse(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "all" => Self::All,
            "screen" => Self::Screen,
            "print" => Self::Print,
            "speech" => Self::Speech,
            other => Self::Other(other.to_owned()),
        }
    }

    #[must_use]
    pub fn matches(&self, context: &Self) -> bool {
        match self {
            Self::All => true,
            Self::Other(_) => false,
            other => other == context,
        }
    }
}

/// Viewport and user-preference context used to evaluate media queries.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaContext {
    pub width: f32,
    pub height: f32,
    pub media_type: MediaType,
    pub color_scheme: ColorScheme,
}

impl Default for MediaContext {
    fn default() -> Self {
        Self {
            width: 1024.0,
            height: 768.0,
            media_type: MediaType::Screen,
            color_scheme: ColorScheme::Light,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorScheme {
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Landscape,
    Portrait,
}

/// Comparison operator for range media features.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthComparison {
    Eq,
    Gte,
    Lte,
    Gt,
    Lt,
}

/// A supported media feature.
#[derive(Clone, Debug, PartialEq)]
pub enum MediaFeature {
    Width(LengthComparison, f32),
    Height(LengthComparison, f32),
    Orientation(Orientation),
    PrefersColorScheme(ColorScheme),
    Not(Box<MediaFeature>),
    Unsupported,
}

impl MediaFeature {
    #[must_use]
    pub fn matches(&self, context: &MediaContext) -> bool {
        match self {
            Self::Width(comparison, value) => compare(context.width, *comparison, *value),
            Self::Height(comparison, value) => compare(context.height, *comparison, *value),
            Self::Orientation(orientation) => {
                let actual = if context.width >= context.height {
                    Orientation::Landscape
                } else {
                    Orientation::Portrait
                };
                actual == *orientation
            }
            Self::PrefersColorScheme(scheme) => context.color_scheme == *scheme,
            Self::Not(feature) => !feature.matches(context),
            Self::Unsupported => false,
        }
    }
}

fn compare(actual: f32, comparison: LengthComparison, expected: f32) -> bool {
    match comparison {
        LengthComparison::Eq => (actual - expected).abs() <= 0.01,
        LengthComparison::Gte => actual >= expected,
        LengthComparison::Lte => actual <= expected,
        LengthComparison::Gt => actual > expected,
        LengthComparison::Lt => actual < expected,
    }
}

fn parse_query(values: &[ComponentValue]) -> Option<MediaQuery> {
    let values = trim_whitespace(values);
    if values.is_empty() {
        return None;
    }
    let mut index = 0;
    let mut negated = false;
    let mut media_type = MediaType::All;
    let mut conditions = Vec::new();

    skip_ws(values, &mut index);
    if let Some(ComponentValue::Token(Token::Ident(word))) = values.get(index) {
        if word.eq_ignore_ascii_case("not") {
            negated = true;
            index += 1;
            skip_ws(values, &mut index);
        } else if word.eq_ignore_ascii_case("only") {
            index += 1;
            skip_ws(values, &mut index);
        }
    }

    if let Some(ComponentValue::Token(Token::Ident(word))) = values.get(index) {
        let lower = word.to_ascii_lowercase();
        if lower != "and" && lower != "or" && lower != "not" {
            media_type = MediaType::parse(word);
            index += 1;
            skip_ws(values, &mut index);
        }
    }

    while index < values.len() {
        if let Some(ComponentValue::Token(Token::Ident(word))) = values.get(index) {
            if word.eq_ignore_ascii_case("and") {
                index += 1;
                skip_ws(values, &mut index);
            } else if word.eq_ignore_ascii_case("not") {
                index += 1;
                skip_ws(values, &mut index);
                let ComponentValue::Block {
                    kind: BlockKind::Paren,
                    values: body,
                } = values.get(index)?
                else {
                    return None;
                };
                index += 1;
                let feature = parse_feature(body)?;
                conditions.push(MediaFeature::Not(Box::new(feature)));
                skip_ws(values, &mut index);
                continue;
            } else {
                return None;
            }
        }
        let ComponentValue::Block {
            kind: BlockKind::Paren,
            values: body,
        } = values.get(index)?
        else {
            return None;
        };
        index += 1;
        conditions.push(parse_feature(body)?);
        skip_ws(values, &mut index);
    }

    Some(MediaQuery {
        negated,
        media_type,
        conditions,
    })
}

fn skip_ws(values: &[ComponentValue], index: &mut usize) {
    while *index < values.len() && values[*index].is_whitespace() {
        *index += 1;
    }
}

fn parse_feature(values: &[ComponentValue]) -> Option<MediaFeature> {
    let values = trim_whitespace(values);
    if values.is_empty() {
        return None;
    }
    let ComponentValue::Token(Token::Ident(name)) = &values[0] else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    let mut index = 1;
    skip_ws(values, &mut index);
    if index >= values.len() {
        // Boolean feature form: `(width)` / `(height)`.
        return match name.as_str() {
            "width" => Some(MediaFeature::Width(LengthComparison::Gt, 0.0)),
            "height" => Some(MediaFeature::Height(LengthComparison::Gt, 0.0)),
            _ => Some(MediaFeature::Unsupported),
        };
    }
    if matches!(values[index].as_token(), Some(Token::Colon)) {
        index += 1;
        let value = trim_whitespace(&values[index..]);
        return Some(parse_colon_feature(&name, value));
    }
    // Range syntax: width >= 600px, 600px <= width? (only left form supported)
    let (comparison, consumed) = parse_comparison(&values[index..])?;
    let value = trim_whitespace(&values[index + consumed..]);
    let Some(px) = parse_media_length(value) else {
        return Some(MediaFeature::Unsupported);
    };
    match name.as_str() {
        "width" => Some(MediaFeature::Width(comparison, px)),
        "height" => Some(MediaFeature::Height(comparison, px)),
        _ => Some(MediaFeature::Unsupported),
    }
}

fn parse_colon_feature(name: &str, value: &[ComponentValue]) -> MediaFeature {
    let value = trim_whitespace(value);
    match name {
        "min-width" | "max-width" | "width" => {
            let Some(px) = parse_media_length(value) else {
                return MediaFeature::Unsupported;
            };
            let comparison = match name {
                "min-width" => LengthComparison::Gte,
                "max-width" => LengthComparison::Lte,
                _ => LengthComparison::Eq,
            };
            MediaFeature::Width(comparison, px)
        }
        "min-height" | "max-height" | "height" => {
            let Some(px) = parse_media_length(value) else {
                return MediaFeature::Unsupported;
            };
            let comparison = match name {
                "min-height" => LengthComparison::Gte,
                "max-height" => LengthComparison::Lte,
                _ => LengthComparison::Eq,
            };
            MediaFeature::Height(comparison, px)
        }
        "orientation" => match value {
            [ComponentValue::Token(Token::Ident(word))] => {
                if word.eq_ignore_ascii_case("landscape") {
                    MediaFeature::Orientation(Orientation::Landscape)
                } else if word.eq_ignore_ascii_case("portrait") {
                    MediaFeature::Orientation(Orientation::Portrait)
                } else {
                    MediaFeature::Unsupported
                }
            }
            _ => MediaFeature::Unsupported,
        },
        "prefers-color-scheme" => match value {
            [ComponentValue::Token(Token::Ident(word))] => {
                if word.eq_ignore_ascii_case("dark") {
                    MediaFeature::PrefersColorScheme(ColorScheme::Dark)
                } else if word.eq_ignore_ascii_case("light") {
                    MediaFeature::PrefersColorScheme(ColorScheme::Light)
                } else {
                    MediaFeature::Unsupported
                }
            }
            _ => MediaFeature::Unsupported,
        },
        _ => MediaFeature::Unsupported,
    }
}

fn parse_comparison(values: &[ComponentValue]) -> Option<(LengthComparison, usize)> {
    let mut index = 0;
    skip_ws(values, &mut index);
    let first = values.get(index)?.as_token()?;
    match first {
        Token::Delim('>') => {
            index += 1;
            skip_ws(values, &mut index);
            if matches!(
                values.get(index).and_then(ComponentValue::as_token),
                Some(Token::Delim('='))
            ) {
                Some((LengthComparison::Gte, index + 1))
            } else {
                Some((LengthComparison::Gt, index))
            }
        }
        Token::Delim('<') => {
            index += 1;
            skip_ws(values, &mut index);
            if matches!(
                values.get(index).and_then(ComponentValue::as_token),
                Some(Token::Delim('='))
            ) {
                Some((LengthComparison::Lte, index + 1))
            } else {
                Some((LengthComparison::Lt, index))
            }
        }
        Token::Delim('=') => Some((LengthComparison::Eq, index + 1)),
        _ => None,
    }
}

fn parse_media_length(values: &[ComponentValue]) -> Option<f32> {
    let length = LengthPercentage::parse(values).filter(|length| !length.has_percentage())?;
    let context = LengthContext {
        font_size: 16.0,
        root_font_size: 16.0,
        viewport_width: 16.0,
        viewport_height: 16.0,
    };
    length.resolve(&context, 0.0)
}
