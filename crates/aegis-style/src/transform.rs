//! `transform` and `translate`, of which only movements are supported.

use aegis_css::parser::trim_whitespace as trim;
use aegis_css::{
    ComponentValue, Length, LengthPercentage, LengthUnit, Token, parse_ident, parse_number,
};

use crate::parse::whitespace_parts;

/// Horizontal and vertical distances that are added up.
pub type SpecifiedTranslations = Vec<[LengthPercentage; 2]>;

fn is_none(values: &[ComponentValue]) -> bool {
    parse_ident(values).is_some_and(|name| name.eq_ignore_ascii_case("none"))
}

fn px(value: f32) -> LengthPercentage {
    LengthPercentage::Length(Length::new(value, LengthUnit::Px))
}

/// Parse `translate`. The inner `None` stands for `none`.
pub(crate) fn parse_translate(values: &[ComponentValue]) -> Option<Option<SpecifiedTranslations>> {
    if is_none(values) {
        return Some(None);
    }
    let lengths: Option<Vec<_>> = whitespace_parts(values)
        .into_iter()
        .map(LengthPercentage::parse)
        .collect();
    let mut lengths = lengths?.into_iter();
    let count = lengths.len();
    let x = lengths.next().filter(|_| count <= 3)?;
    let y = lengths.next().unwrap_or(px(0.0));
    Some(Some(vec![[x, y]]))
}

/// Parse `transform`. The inner `None` stands for `none`.
///
/// Rotations and changes in size have no effect. Movements after them would go
/// in another direction, so they are left out.
pub(crate) fn parse_transform(values: &[ComponentValue]) -> Option<Option<SpecifiedTranslations>> {
    if is_none(values) {
        return Some(None);
    }
    let mut translations = Vec::new();
    let mut is_moved_only = true;
    let mut is_empty = true;
    for value in trim(values).iter().filter(|value| !value.is_whitespace()) {
        let ComponentValue::Function { name, arguments } = value else {
            return None;
        };
        is_empty = false;
        let arguments: Vec<_> = arguments
            .split(|value| matches!(value.as_token(), Some(Token::Comma)))
            .collect();
        let length = |index: usize| arguments.get(index).map(|it| LengthPercentage::parse(it));
        let number = |index: usize| Some(px(parse_number(arguments.get(index)?)? as f32));
        let translation = match name.to_ascii_lowercase().as_str() {
            "translate" if arguments.len() <= 2 => {
                [length(0)??, length(1).unwrap_or(Some(px(0.0)))?]
            }
            "translate3d" if arguments.len() == 3 => [length(0)??, length(1)??],
            "translatex" if arguments.len() == 1 => [length(0)??, px(0.0)],
            "translatey" if arguments.len() == 1 => [px(0.0), length(0)??],
            "translatez" | "perspective" => continue,
            "matrix" if arguments.len() == 6 => {
                if is_moved_only {
                    translations.push([number(4)?, number(5)?]);
                }
                let is_translation = (0..4).all(|index| {
                    let identity = if index % 3 == 0 { 1.0 } else { 0.0 };
                    arguments
                        .get(index)
                        .is_some_and(|it| parse_number(it) == Some(identity))
                });
                is_moved_only &= is_translation;
                continue;
            }
            "matrix3d" | "rotate" | "rotatex" | "rotatey" | "rotatez" | "rotate3d" | "scale"
            | "scalex" | "scaley" | "scalez" | "scale3d" | "skew" | "skewx" | "skewy" => {
                is_moved_only = false;
                continue;
            }
            _ => return None,
        };
        if is_moved_only {
            translations.push(translation);
        }
    }
    (!is_empty).then_some(Some(translations))
}
