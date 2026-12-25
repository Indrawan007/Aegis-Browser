//! Specified CSS values and declaration/shorthand parsing for the style layer.

use aegis_css::parser::trim_whitespace as trim;
use aegis_css::{
    Color, ComponentValue, LengthPercentage, Token, parse_ident, parse_integer, parse_number,
    parse_percentage,
};

use crate::computed::{
    AlignItems, AlignSelf, AspectRatio, BorderCollapse, BorderStyle, BoxSizing, Clear, ContentPart,
    ContentSize, Direction, Display, FlexDirection, FlexWrap, Float, FontStyle, GridAutoFlow,
    JustifyContent, ListStyleType, ObjectFit, Overflow, Position, TextAlign, TextDecorationLine,
    UnicodeBidi, VerticalAlign, WhiteSpace,
};
use crate::layers::{
    LayerField, LayerKind, SpecifiedLayers, SpecifiedPosition, parse_layer_positions,
    parse_layer_shorthand, parse_layers, parse_object_position, position_entries,
};
use crate::shadow::{SpecifiedShadow, parse_box_shadow};
use crate::transform::{SpecifiedTranslations, parse_transform, parse_translate};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Longhand {
    Color,
    BackgroundColor,
    Background(LayerField),
    Mask(LayerField),
    Opacity,
    Visibility,
    PointerEvents,
    Appearance,
    Outline,
    ZIndex,
    Transform,
    Translate,
    Display,
    Position,
    Float,
    Clear,
    Top,
    Right,
    Bottom,
    Left,
    Width,
    Height,
    MinWidth,
    MaxWidth,
    MinHeight,
    MaxHeight,
    AspectRatio,
    ObjectFit,
    ObjectPosition,
    BoxSizing,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftWidth,
    BorderTopStyle,
    BorderRightStyle,
    BorderBottomStyle,
    BorderLeftStyle,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderLeftColor,
    BorderTopLeftRadius,
    BorderTopRightRadius,
    BorderBottomRightRadius,
    BorderBottomLeftRadius,
    BoxShadow,
    Content,
    FontFamily,
    FontSize,
    FontWeight,
    FontStyle,
    LineHeight,
    TextAlign,
    WhiteSpace,
    Direction,
    UnicodeBidi,
    VerticalAlign,
    BorderCollapse,
    BorderSpacing,
    ListStyleType,
    TextDecorationLine,
    OverflowX,
    OverflowY,
    FlexDirection,
    FlexWrap,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    JustifyContent,
    AlignItems,
    AlignSelf,
    Order,
    GridTemplateColumns,
    GridTemplateRows,
    GridAutoFlow,
    RowGap,
    ColumnGap,
}

pub const ALL_LONGHANDS: &[Longhand] = &[
    Longhand::Color,
    Longhand::BackgroundColor,
    Longhand::Background(LayerField::Image),
    Longhand::Background(LayerField::PositionX),
    Longhand::Background(LayerField::PositionY),
    Longhand::Background(LayerField::Size),
    Longhand::Background(LayerField::Repeat),
    Longhand::Background(LayerField::Origin),
    Longhand::Background(LayerField::Clip),
    Longhand::Mask(LayerField::Image),
    Longhand::Mask(LayerField::PositionX),
    Longhand::Mask(LayerField::PositionY),
    Longhand::Mask(LayerField::Size),
    Longhand::Mask(LayerField::Repeat),
    Longhand::Mask(LayerField::Origin),
    Longhand::Mask(LayerField::Clip),
    Longhand::Opacity,
    Longhand::Visibility,
    Longhand::PointerEvents,
    Longhand::Appearance,
    Longhand::Outline,
    Longhand::ZIndex,
    Longhand::Transform,
    Longhand::Translate,
    Longhand::Display,
    Longhand::Position,
    Longhand::Float,
    Longhand::Clear,
    Longhand::Top,
    Longhand::Right,
    Longhand::Bottom,
    Longhand::Left,
    Longhand::Width,
    Longhand::Height,
    Longhand::MinWidth,
    Longhand::MaxWidth,
    Longhand::MinHeight,
    Longhand::MaxHeight,
    Longhand::AspectRatio,
    Longhand::ObjectFit,
    Longhand::ObjectPosition,
    Longhand::BoxSizing,
    Longhand::MarginTop,
    Longhand::MarginRight,
    Longhand::MarginBottom,
    Longhand::MarginLeft,
    Longhand::PaddingTop,
    Longhand::PaddingRight,
    Longhand::PaddingBottom,
    Longhand::PaddingLeft,
    Longhand::BorderTopWidth,
    Longhand::BorderRightWidth,
    Longhand::BorderBottomWidth,
    Longhand::BorderLeftWidth,
    Longhand::BorderTopStyle,
    Longhand::BorderRightStyle,
    Longhand::BorderBottomStyle,
    Longhand::BorderLeftStyle,
    Longhand::BorderTopColor,
    Longhand::BorderRightColor,
    Longhand::BorderBottomColor,
    Longhand::BorderLeftColor,
    Longhand::BorderTopLeftRadius,
    Longhand::BorderTopRightRadius,
    Longhand::BorderBottomRightRadius,
    Longhand::BorderBottomLeftRadius,
    Longhand::BoxShadow,
    Longhand::Content,
    Longhand::FontFamily,
    Longhand::FontSize,
    Longhand::FontWeight,
    Longhand::FontStyle,
    Longhand::LineHeight,
    Longhand::TextAlign,
    Longhand::WhiteSpace,
    Longhand::Direction,
    Longhand::UnicodeBidi,
    Longhand::VerticalAlign,
    Longhand::BorderCollapse,
    Longhand::BorderSpacing,
    Longhand::ListStyleType,
    Longhand::TextDecorationLine,
    Longhand::OverflowX,
    Longhand::OverflowY,
    Longhand::FlexDirection,
    Longhand::FlexWrap,
    Longhand::FlexGrow,
    Longhand::FlexShrink,
    Longhand::FlexBasis,
    Longhand::JustifyContent,
    Longhand::AlignItems,
    Longhand::AlignSelf,
    Longhand::Order,
    Longhand::GridTemplateColumns,
    Longhand::GridTemplateRows,
    Longhand::GridAutoFlow,
    Longhand::RowGap,
    Longhand::ColumnGap,
];

impl Longhand {
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "color" => Self::Color,
            "background-color" => Self::BackgroundColor,
            "display" => Self::Display,
            "position" => Self::Position,
            "float" => Self::Float,
            "clear" => Self::Clear,
            "top" => Self::Top,
            "right" => Self::Right,
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "width" => Self::Width,
            "height" => Self::Height,
            "opacity" => Self::Opacity,
            "min-width" => Self::MinWidth,
            "max-width" => Self::MaxWidth,
            "min-height" => Self::MinHeight,
            "max-height" => Self::MaxHeight,
            "aspect-ratio" => Self::AspectRatio,
            "object-fit" => Self::ObjectFit,
            "object-position" => Self::ObjectPosition,
            "box-sizing" | "-webkit-box-sizing" | "-moz-box-sizing" => Self::BoxSizing,
            "margin-top" => Self::MarginTop,
            "margin-right" => Self::MarginRight,
            "margin-bottom" => Self::MarginBottom,
            "margin-left" => Self::MarginLeft,
            "padding-top" => Self::PaddingTop,
            "padding-right" => Self::PaddingRight,
            "padding-bottom" => Self::PaddingBottom,
            "padding-left" => Self::PaddingLeft,
            "border-top-width" => Self::BorderTopWidth,
            "border-right-width" => Self::BorderRightWidth,
            "border-bottom-width" => Self::BorderBottomWidth,
            "border-left-width" => Self::BorderLeftWidth,
            "border-top-style" => Self::BorderTopStyle,
            "border-right-style" => Self::BorderRightStyle,
            "border-bottom-style" => Self::BorderBottomStyle,
            "border-left-style" => Self::BorderLeftStyle,
            "border-top-color" => Self::BorderTopColor,
            "border-right-color" => Self::BorderRightColor,
            "border-bottom-color" => Self::BorderBottomColor,
            "border-left-color" => Self::BorderLeftColor,
            "border-top-left-radius" | "-webkit-border-top-left-radius" => {
                Self::BorderTopLeftRadius
            }
            "border-top-right-radius" | "-webkit-border-top-right-radius" => {
                Self::BorderTopRightRadius
            }
            "border-bottom-right-radius" | "-webkit-border-bottom-right-radius" => {
                Self::BorderBottomRightRadius
            }
            "border-bottom-left-radius" | "-webkit-border-bottom-left-radius" => {
                Self::BorderBottomLeftRadius
            }
            "box-shadow" | "-webkit-box-shadow" => Self::BoxShadow,
            "font-family" => Self::FontFamily,
            "font-size" => Self::FontSize,
            "font-weight" => Self::FontWeight,
            "font-style" => Self::FontStyle,
            "line-height" => Self::LineHeight,
            "text-align" => Self::TextAlign,
            "white-space" => Self::WhiteSpace,
            "direction" => Self::Direction,
            "unicode-bidi" => Self::UnicodeBidi,
            "vertical-align" => Self::VerticalAlign,
            "border-collapse" => Self::BorderCollapse,
            "border-spacing" => Self::BorderSpacing,
            "list-style-type" => Self::ListStyleType,
            "text-decoration-line" => Self::TextDecorationLine,
            "overflow-x" => Self::OverflowX,
            "overflow-y" => Self::OverflowY,
            "flex-direction" => Self::FlexDirection,
            "flex-wrap" => Self::FlexWrap,
            "flex-grow" => Self::FlexGrow,
            "flex-shrink" => Self::FlexShrink,
            "flex-basis" => Self::FlexBasis,
            "justify-content" => Self::JustifyContent,
            "align-items" => Self::AlignItems,
            "align-self" => Self::AlignSelf,
            "order" => Self::Order,
            "grid-template-columns" => Self::GridTemplateColumns,
            "grid-template-rows" => Self::GridTemplateRows,
            "grid-auto-flow" => Self::GridAutoFlow,
            "row-gap" => Self::RowGap,
            "column-gap" => Self::ColumnGap,
            "visibility" => Self::Visibility,
            "content" => Self::Content,
            "pointer-events" => Self::PointerEvents,
            "appearance" | "-webkit-appearance" | "-moz-appearance" => Self::Appearance,
            "outline" | "outline-style" | "outline-width" => Self::Outline,
            "z-index" => Self::ZIndex,
            "transform" | "-webkit-transform" => Self::Transform,
            "translate" => Self::Translate,
            _ => {
                let name = name.strip_prefix("-webkit-").unwrap_or(name);
                return if let Some(field) = name.strip_prefix("background-") {
                    LayerField::from_name(field).map(Self::Background)
                } else {
                    LayerField::from_name(name.strip_prefix("mask-")?).map(Self::Mask)
                };
            }
        })
    }

    #[must_use]
    pub const fn is_inherited(self) -> bool {
        matches!(
            self,
            Self::Color
                | Self::Visibility
                | Self::PointerEvents
                | Self::FontFamily
                | Self::FontSize
                | Self::FontWeight
                | Self::FontStyle
                | Self::LineHeight
                | Self::TextAlign
                | Self::WhiteSpace
                | Self::Direction
                | Self::BorderCollapse
                | Self::BorderSpacing
                | Self::ListStyleType
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CssWideKeyword {
    Inherit,
    Initial,
    Unset,
    Revert,
}

impl CssWideKeyword {
    #[must_use]
    pub fn parse(values: &[ComponentValue]) -> Option<Self> {
        let ident = parse_ident(values)?;
        Some(match ident.to_ascii_lowercase().as_str() {
            "inherit" => Self::Inherit,
            "initial" => Self::Initial,
            "unset" => Self::Unset,
            "revert" => Self::Revert,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpecifiedColor {
    Color(Color),
    CurrentColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSizeKeyword {
    XxSmall,
    XSmall,
    Small,
    Medium,
    Large,
    XLarge,
    XxLarge,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedFontSize {
    Keyword(FontSizeKeyword),
    Length(LengthPercentage),
    Smaller,
    Larger,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpecifiedFontWeight {
    Number(f32),
    Bolder,
    Lighter,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedLineHeight {
    Normal,
    Number(f32),
    Length(LengthPercentage),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedSize {
    Auto,
    Length(LengthPercentage),
    Content(ContentSize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedMargin {
    Auto,
    Length(LengthPercentage),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedBorderWidth {
    Thin,
    Medium,
    Thick,
    /// Without a percentage.
    Length(LengthPercentage),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedFlexBasis {
    Auto,
    Content,
    Length(LengthPercentage),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedTrackSize {
    Length(LengthPercentage),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedGridTemplate {
    None,
    Tracks(Vec<SpecifiedTrackSize>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedValue {
    CssWide(CssWideKeyword),
    Color(SpecifiedColor),
    Layers(SpecifiedLayers),
    /// From 0 to 1.
    Opacity(f32),
    /// Whether the element shows.
    Visibility(bool),
    /// Whether the mouse pointer finds the element.
    PointerEvents(bool),
    /// Whether a form control is drawn by the browser.
    Appearance(bool),
    /// Whether an element that has the focus gets a frame.
    Outline(bool),
    /// `None` stands for `auto`.
    ZIndex(Option<i32>),
    Transform(Option<SpecifiedTranslations>),
    Display(Display),
    Position(Position),
    Float(Float),
    Clear(Clear),
    Size(SpecifiedSize),
    AspectRatio(AspectRatio),
    ObjectFit(ObjectFit),
    ObjectPosition([SpecifiedPosition; 2]),
    BoxSizing(BoxSizing),
    Margin(SpecifiedMargin),
    Padding(LengthPercentage),
    BorderWidth(SpecifiedBorderWidth),
    BorderStyle(BorderStyle),
    /// Horizontal and vertical radius of a corner.
    Radius([LengthPercentage; 2]),
    BoxShadow(Vec<SpecifiedShadow>),
    /// `None` stands for `none` and `normal`.
    Content(Option<Vec<ContentPart>>),
    FontFamily(Vec<String>),
    FontSize(SpecifiedFontSize),
    FontWeight(SpecifiedFontWeight),
    FontStyle(FontStyle),
    LineHeight(SpecifiedLineHeight),
    TextAlign(TextAlign),
    WhiteSpace(WhiteSpace),
    Direction(Direction),
    UnicodeBidi(UnicodeBidi),
    VerticalAlign(VerticalAlign),
    BorderCollapse(BorderCollapse),
    BorderSpacing {
        horizontal: LengthPercentage,
        vertical: LengthPercentage,
    },
    ListStyleType(ListStyleType),
    TextDecorationLine(TextDecorationLine),
    Overflow(Overflow),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    FlexGrow(f32),
    FlexShrink(f32),
    FlexBasis(SpecifiedFlexBasis),
    JustifyContent(JustifyContent),
    AlignItems(AlignItems),
    AlignSelf(AlignSelf),
    Order(i32),
    GridTemplate(SpecifiedGridTemplate),
    GridAutoFlow(GridAutoFlow),
    Gap(LengthPercentage),
}

/// A number or percentage, clamped to what makes sense.
fn parse_opacity(values: &[ComponentValue]) -> Option<f32> {
    let value = match parse_number(values) {
        Some(value) => value,
        None => f64::from(parse_percentage(values)?) / 100.0,
    };
    Some(value.clamp(0.0, 1.0) as f32)
}

/// The number of parts of a `content` value that are kept.
const MAX_CONTENT_PARTS: usize = 64;

/// A `content` value: `none` and `normal` generate no box, everything else is
/// a row of strings, attributes, images, counters, and quotes. The outer
/// `None` means the value is not valid.
fn parse_content(values: &[ComponentValue]) -> Option<Option<Vec<ContentPart>>> {
    let mut parts: Vec<ContentPart> = Vec::new();
    for value in values {
        match value.as_token() {
            Some(Token::Whitespace) => {}
            Some(Token::String(text)) => {
                push_content_part(&mut parts, ContentPart::Text(text.clone()))
            }
            Some(Token::Url(url)) => push_content_part(&mut parts, ContentPart::Url(url.clone())),
            Some(Token::Ident(name)) => {
                if !push_content_keyword(&mut parts, name) {
                    return None;
                }
            }
            Some(_) => return None,
            None => match value {
                ComponentValue::Function { name, arguments } => {
                    let name = name.to_ascii_lowercase();
                    let arguments: Vec<&ComponentValue> = arguments
                        .iter()
                        .filter(|value| value.as_token() != Some(&Token::Whitespace))
                        .collect();
                    match name.as_str() {
                        "attr" => {
                            let name = arguments.first()?.as_ident()?.to_owned();
                            let fallback = arguments.iter().find_map(|value| match value {
                                ComponentValue::Token(Token::String(text)) => Some(text.clone()),
                                _ => None,
                            });
                            push_content_part(
                                &mut parts,
                                ContentPart::Attr {
                                    name,
                                    fallback: fallback.unwrap_or_default(),
                                },
                            );
                        }
                        "url" => {
                            let url = arguments.first().and_then(|value| match value {
                                ComponentValue::Token(Token::Url(url)) => Some(url.clone()),
                                ComponentValue::Token(Token::String(text)) => Some(text.clone()),
                                _ => value.as_ident().map(str::to_owned),
                            })?;
                            push_content_part(&mut parts, ContentPart::Url(url));
                        }
                        "counter" | "counters" => {
                            let name = arguments.first()?.as_ident()?.to_owned();
                            push_content_part(&mut parts, ContentPart::Counter(name));
                        }
                        // A part that is not understood still makes the box appear.
                        _ => push_content_part(&mut parts, ContentPart::Text(String::new())),
                    }
                }
                _ => return None,
            },
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(Some(parts))
}

/// One keyword of a `content` value. `none` and `normal` must stand alone;
/// the quote keywords each add a part. `false` means the value is not valid.
fn push_content_keyword(parts: &mut Vec<ContentPart>, name: &str) -> bool {
    if name.eq_ignore_ascii_case("none") || name.eq_ignore_ascii_case("normal") {
        return parts.is_empty();
    }
    let part = if name.eq_ignore_ascii_case("open-quote") {
        ContentPart::OpenQuote
    } else if name.eq_ignore_ascii_case("close-quote") {
        ContentPart::CloseQuote
    } else if name.eq_ignore_ascii_case("no-open-quote") {
        ContentPart::NoOpenQuote
    } else if name.eq_ignore_ascii_case("no-close-quote") {
        ContentPart::NoCloseQuote
    } else {
        return false;
    };
    push_content_part(parts, part);
    true
}

/// Add one part to a `content` value, up to [`MAX_CONTENT_PARTS`].
fn push_content_part(parts: &mut Vec<ContentPart>, part: ContentPart) {
    if parts.len() < MAX_CONTENT_PARTS {
        parts.push(part);
    }
}

/// `auto`, a ratio like `16 / 9`, or both in any order.
fn parse_aspect_ratio(values: &[ComponentValue]) -> Option<AspectRatio> {
    let is_auto = |value: &ComponentValue| {
        value
            .as_ident()
            .is_some_and(|name| name.eq_ignore_ascii_case("auto"))
    };
    let (auto, ratio) = match values {
        [first, rest @ ..] if is_auto(first) => (true, trim(rest)),
        [rest @ .., last] if is_auto(last) => (true, trim(rest)),
        _ => (false, values),
    };
    if auto && ratio.is_empty() {
        return Some(AspectRatio::AUTO);
    }
    let number = |values: &[ComponentValue]| {
        let number = parse_number(values)? as f32;
        (number.is_finite() && number >= 0.0).then_some(number)
    };
    let mut parts = ratio.split(|value| matches!(value.as_token(), Some(Token::Delim('/'))));
    let width = number(trim(parts.next()?))?;
    let height = parts.next().map_or(Some(1.0), |part| number(trim(part)))?;
    parts.next().is_none().then_some(AspectRatio {
        auto,
        ratio: Some([width, height]),
    })
}

fn parse_text_align(values: &[ComponentValue]) -> Option<TextAlign> {
    let ident = parse_ident(values)?;
    Some(match ident.to_ascii_lowercase().as_str() {
        "left" => TextAlign::Left,
        "right" => TextAlign::Right,
        "center" => TextAlign::Center,
        "justify" => TextAlign::Justify,
        "start" => TextAlign::Start,
        "end" => TextAlign::End,
        "-webkit-left" | "-moz-left" => TextAlign::LegacyLeft,
        "-webkit-right" | "-moz-right" => TextAlign::LegacyRight,
        "-webkit-center" | "-moz-center" => TextAlign::LegacyCenter,
        _ => return None,
    })
}

fn parse_direction(values: &[ComponentValue]) -> Option<Direction> {
    Some(match parse_ident(values)?.to_ascii_lowercase().as_str() {
        "ltr" => Direction::Ltr,
        "rtl" => Direction::Rtl,
        _ => return None,
    })
}

fn parse_unicode_bidi(values: &[ComponentValue]) -> Option<UnicodeBidi> {
    Some(match parse_ident(values)?.to_ascii_lowercase().as_str() {
        "normal" => UnicodeBidi::Normal,
        "embed" => UnicodeBidi::Embed,
        "isolate" => UnicodeBidi::Isolate,
        "bidi-override" => UnicodeBidi::BidiOverride,
        "isolate-override" => UnicodeBidi::IsolateOverride,
        "plaintext" => UnicodeBidi::Plaintext,
        _ => return None,
    })
}

fn parse_vertical_align(values: &[ComponentValue]) -> Option<VerticalAlign> {
    let Some(ident) = parse_ident(values) else {
        // Raising text by a length is not supported.
        return LengthPercentage::parse(values).map(|_| VerticalAlign::Baseline);
    };
    Some(match ident.to_ascii_lowercase().as_str() {
        "top" => VerticalAlign::Top,
        "middle" => VerticalAlign::Middle,
        "bottom" => VerticalAlign::Bottom,
        "baseline" | "sub" | "super" | "text-top" | "text-bottom" => VerticalAlign::Baseline,
        _ => return None,
    })
}

fn parse_border_collapse(values: &[ComponentValue]) -> Option<BorderCollapse> {
    Some(match parse_ident(values)?.to_ascii_lowercase().as_str() {
        "separate" => BorderCollapse::Separate,
        "collapse" => BorderCollapse::Collapse,
        _ => return None,
    })
}

fn parse_border_spacing(values: &[ComponentValue]) -> Option<SpecifiedValue> {
    let (horizontal, vertical) = match whitespace_parts(values).as_slice() {
        [both] => (
            parse_non_negative_length(both)?,
            parse_non_negative_length(both)?,
        ),
        [horizontal, vertical] => (
            parse_non_negative_length(horizontal)?,
            parse_non_negative_length(vertical)?,
        ),
        _ => return None,
    };
    Some(SpecifiedValue::BorderSpacing {
        horizontal,
        vertical,
    })
}

/// `list-style`. The marker position and image are recognized but not used.
fn parse_list_style_shorthand(
    values: &[ComponentValue],
) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let mut list_type = None;
    let mut none = false;
    for part in whitespace_parts(values) {
        if let [ComponentValue::Token(Token::Url(_)) | ComponentValue::Function { .. }] = part {
            continue;
        }
        let ident = parse_ident(part)?;
        if ident.eq_ignore_ascii_case("none") {
            none = true;
        } else if !ident.eq_ignore_ascii_case("inside") && !ident.eq_ignore_ascii_case("outside") {
            if list_type.is_some() {
                return None;
            }
            list_type = Some(ListStyleType::parse(ident));
        }
    }
    let default = if none {
        ListStyleType::None
    } else {
        ListStyleType::Disc
    };
    Some(vec![(
        Longhand::ListStyleType,
        SpecifiedValue::ListStyleType(list_type.unwrap_or(default)),
    )])
}

pub(crate) fn whitespace_parts(values: &[ComponentValue]) -> Vec<&[ComponentValue]> {
    let mut parts = Vec::new();
    let mut start = None;
    for (index, value) in values.iter().enumerate() {
        if value.is_whitespace() {
            if let Some(begin) = start.take() {
                parts.push(&values[begin..index]);
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(begin) = start {
        parts.push(&values[begin..]);
    }
    parts
}

fn parse_non_negative_length(values: &[ComponentValue]) -> Option<LengthPercentage> {
    parse_non_negative_length_percentage(values).filter(|value| !value.has_percentage())
}

/// Calculated values are limited when they are used.
pub(crate) fn parse_non_negative_length_percentage(
    values: &[ComponentValue],
) -> Option<LengthPercentage> {
    let value = LengthPercentage::parse(values)?;
    match value {
        LengthPercentage::Length(length) if length.value < 0.0 => None,
        LengthPercentage::Percent(percent) if percent < 0.0 => None,
        other => Some(other),
    }
}

pub(crate) fn parse_color_spec(values: &[ComponentValue]) -> Option<SpecifiedColor> {
    let trimmed = trim(values);
    if trimmed.len() == 1 {
        if let Some(ComponentValue::Token(Token::Ident(name))) = trimmed.first() {
            if name.eq_ignore_ascii_case("currentcolor") {
                return Some(SpecifiedColor::CurrentColor);
            }
        }
    }
    Color::parse(trimmed).map(SpecifiedColor::Color)
}

fn parse_size_spec(values: &[ComponentValue]) -> Option<SpecifiedSize> {
    if parse_ident(values).is_some_and(|name| name.eq_ignore_ascii_case("auto")) {
        return Some(SpecifiedSize::Auto);
    }
    parse_non_negative_length_percentage(values).map(SpecifiedSize::Length)
}

fn parse_content_size(values: &[ComponentValue]) -> Option<SpecifiedSize> {
    ContentSize::parse(parse_ident(values)?).map(SpecifiedSize::Content)
}

/// `max-width` and `max-height`: `none` is represented as `Auto`.
fn parse_max_size_spec(values: &[ComponentValue]) -> Option<SpecifiedSize> {
    if parse_ident(values).is_some_and(|name| name.eq_ignore_ascii_case("none")) {
        return Some(SpecifiedSize::Auto);
    }
    parse_non_negative_length_percentage(values).map(SpecifiedSize::Length)
}

fn parse_text_decoration_line(values: &[ComponentValue]) -> Option<TextDecorationLine> {
    let parts = whitespace_parts(values);
    let mut line = TextDecorationLine::default();
    for part in &parts {
        match parse_ident(part)?.to_ascii_lowercase().as_str() {
            "none" if parts.len() == 1 => {}
            "underline" => line.underline = true,
            "line-through" => line.line_through = true,
            // Valid, but not painted.
            "overline" | "blink" => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then_some(line)
}

/// `text-decoration`. Only the line is kept: style, color, and thickness are
/// accepted but the line is always painted solid in the text color.
fn parse_text_decoration_shorthand(
    values: &[ComponentValue],
) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let parts = whitespace_parts(values);
    if parts.is_empty() {
        return None;
    }
    let mut line = TextDecorationLine::default();
    for part in parts {
        if let Some(parsed) = parse_text_decoration_line(part) {
            line.underline |= parsed.underline;
            line.line_through |= parsed.line_through;
            continue;
        }
        let keyword = parse_ident(part).map(str::to_ascii_lowercase);
        let ignored = matches!(
            keyword.as_deref(),
            Some("solid" | "double" | "dotted" | "dashed" | "wavy" | "auto" | "from-font")
        ) || parse_color_spec(part).is_some()
            || LengthPercentage::parse(part).is_some();
        if !ignored {
            return None;
        }
    }
    Some(vec![(
        Longhand::TextDecorationLine,
        SpecifiedValue::TextDecorationLine(line),
    )])
}

fn parse_margin_spec(values: &[ComponentValue]) -> Option<SpecifiedMargin> {
    if parse_ident(values).is_some_and(|name| name.eq_ignore_ascii_case("auto")) {
        return Some(SpecifiedMargin::Auto);
    }
    LengthPercentage::parse(values).map(SpecifiedMargin::Length)
}

fn parse_border_width_spec(values: &[ComponentValue]) -> Option<SpecifiedBorderWidth> {
    if let Some(ident) = parse_ident(values) {
        match ident.to_ascii_lowercase().as_str() {
            "thin" => return Some(SpecifiedBorderWidth::Thin),
            "medium" => return Some(SpecifiedBorderWidth::Medium),
            "thick" => return Some(SpecifiedBorderWidth::Thick),
            _ => {}
        }
    }
    parse_non_negative_length(values).map(SpecifiedBorderWidth::Length)
}

fn parse_font_family(values: &[ComponentValue]) -> Option<Vec<String>> {
    let values = trim(values);
    if values.is_empty() {
        return None;
    }
    let mut families = Vec::new();
    let mut start = 0;
    for index in 0..=values.len() {
        let separator =
            index == values.len() || matches!(values[index].as_token(), Some(Token::Comma));
        if !separator {
            continue;
        }
        let segment = trim(&values[start..index]);
        if segment.is_empty() {
            return None;
        }
        if segment.len() == 1 {
            if let Some(ComponentValue::Token(Token::String(name))) = segment.first() {
                if name.is_empty() {
                    return None;
                }
                families.push(name.clone());
                start = index + 1;
                continue;
            }
        }
        let mut words = Vec::new();
        for value in segment {
            match value {
                ComponentValue::Token(Token::Ident(word)) => words.push(word.clone()),
                ComponentValue::Token(Token::Whitespace) => {}
                _ => return None,
            }
        }
        if words.is_empty() {
            return None;
        }
        families.push(words.join(" "));
        start = index + 1;
    }
    if families.is_empty() {
        None
    } else {
        Some(families)
    }
}

fn parse_font_size_spec(values: &[ComponentValue]) -> Option<SpecifiedFontSize> {
    if let Some(ident) = parse_ident(values) {
        match ident.to_ascii_lowercase().as_str() {
            "xx-small" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::XxSmall)),
            "x-small" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::XSmall)),
            "small" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::Small)),
            "medium" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::Medium)),
            "large" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::Large)),
            "x-large" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::XLarge)),
            "xx-large" => return Some(SpecifiedFontSize::Keyword(FontSizeKeyword::XxLarge)),
            "smaller" => return Some(SpecifiedFontSize::Smaller),
            "larger" => return Some(SpecifiedFontSize::Larger),
            _ => return None,
        }
    }
    parse_non_negative_length_percentage(values).map(SpecifiedFontSize::Length)
}

fn parse_font_weight_spec(values: &[ComponentValue]) -> Option<SpecifiedFontWeight> {
    if let Some(ident) = parse_ident(values) {
        return Some(match ident.to_ascii_lowercase().as_str() {
            "normal" => SpecifiedFontWeight::Number(400.0),
            "bold" => SpecifiedFontWeight::Number(700.0),
            "bolder" => SpecifiedFontWeight::Bolder,
            "lighter" => SpecifiedFontWeight::Lighter,
            _ => return None,
        });
    }
    let value = parse_number(values)?;
    if !(1.0..=1000.0).contains(&value) {
        return None;
    }
    Some(SpecifiedFontWeight::Number(value as f32))
}

fn parse_line_height_spec(values: &[ComponentValue]) -> Option<SpecifiedLineHeight> {
    if parse_ident(values).is_some_and(|ident| ident.eq_ignore_ascii_case("normal")) {
        return Some(SpecifiedLineHeight::Normal);
    }
    if let Some(number) = parse_number(values) {
        if number < 0.0 {
            return None;
        }
        return Some(SpecifiedLineHeight::Number(number as f32));
    }
    parse_non_negative_length_percentage(values).map(SpecifiedLineHeight::Length)
}

fn parse_flex_basis_spec(values: &[ComponentValue]) -> Option<SpecifiedFlexBasis> {
    if let Some(ident) = parse_ident(values) {
        match ident.to_ascii_lowercase().as_str() {
            "auto" => return Some(SpecifiedFlexBasis::Auto),
            "content" => return Some(SpecifiedFlexBasis::Content),
            _ => {}
        }
    }
    parse_non_negative_length_percentage(values).map(SpecifiedFlexBasis::Length)
}

fn parse_grid_template_spec(values: &[ComponentValue]) -> Option<SpecifiedGridTemplate> {
    let trimmed = trim(values);
    if trimmed.len() == 1
        && parse_ident(trimmed).is_some_and(|ident| ident.eq_ignore_ascii_case("none"))
    {
        return Some(SpecifiedGridTemplate::None);
    }
    let parts = whitespace_parts(trimmed);
    if parts.is_empty() {
        return None;
    }
    let mut tracks = Vec::new();
    for part in parts {
        if part.len() != 1 {
            return None;
        }
        match &part[0] {
            ComponentValue::Token(Token::Dimension { value, unit, .. })
                if unit.eq_ignore_ascii_case("fr") =>
            {
                if *value < 0.0 || !value.is_finite() {
                    return None;
                }
                tracks.push(SpecifiedTrackSize::Fr(*value as f32));
            }
            _ => {
                if let Some(ident) = parse_ident(part) {
                    match ident.to_ascii_lowercase().as_str() {
                        "auto" => {
                            tracks.push(SpecifiedTrackSize::Auto);
                            continue;
                        }
                        "min-content" => {
                            tracks.push(SpecifiedTrackSize::MinContent);
                            continue;
                        }
                        "max-content" => {
                            tracks.push(SpecifiedTrackSize::MaxContent);
                            continue;
                        }
                        _ => return None,
                    }
                }
                let length = parse_non_negative_length_percentage(part)?;
                tracks.push(SpecifiedTrackSize::Length(length));
            }
        }
    }
    Some(SpecifiedGridTemplate::Tracks(tracks))
}

fn parse_grid_auto_flow(values: &[ComponentValue]) -> Option<GridAutoFlow> {
    let parts = whitespace_parts(trim(values));
    if parts.is_empty() {
        return None;
    }
    let mut axis = None;
    let mut dense = false;
    for part in parts {
        let ident = parse_ident(part)?.to_ascii_lowercase();
        match ident.as_str() {
            "row" => {
                if axis.replace(AutoFlowAxis::Row).is_some() {
                    return None;
                }
            }
            "column" => {
                if axis.replace(AutoFlowAxis::Column).is_some() {
                    return None;
                }
            }
            "dense" => dense = true,
            _ => return None,
        }
    }
    let axis = axis.unwrap_or(AutoFlowAxis::Row);
    Some(match (axis, dense) {
        (AutoFlowAxis::Row, false) => GridAutoFlow::Row,
        (AutoFlowAxis::Row, true) => GridAutoFlow::RowDense,
        (AutoFlowAxis::Column, false) => GridAutoFlow::Column,
        (AutoFlowAxis::Column, true) => GridAutoFlow::ColumnDense,
    })
}

enum AutoFlowAxis {
    Row,
    Column,
}

fn parse_longhand(longhand: Longhand, values: &[ComponentValue]) -> Option<SpecifiedValue> {
    let values = trim(values);
    Some(match longhand {
        Longhand::Color | Longhand::BackgroundColor => {
            return parse_color_spec(values).map(SpecifiedValue::Color);
        }
        Longhand::Background(field) => {
            SpecifiedValue::Layers(parse_layers(field, values, LayerKind::Background)?)
        }
        Longhand::Mask(field) => {
            SpecifiedValue::Layers(parse_layers(field, values, LayerKind::Mask)?)
        }
        Longhand::Opacity => SpecifiedValue::Opacity(parse_opacity(values)?),
        Longhand::Visibility => {
            SpecifiedValue::Visibility(match parse_ident(values)?.to_ascii_lowercase().as_str() {
                "visible" => true,
                "hidden" | "collapse" => false,
                _ => return None,
            })
        }
        Longhand::PointerEvents => {
            let value = parse_ident(values)?;
            SpecifiedValue::PointerEvents(!value.eq_ignore_ascii_case("none"))
        }
        Longhand::Appearance => {
            SpecifiedValue::Appearance(!parse_ident(values)?.eq_ignore_ascii_case("none"))
        }
        Longhand::Outline => {
            let is_nothing = |value: &ComponentValue| match value.as_ident() {
                Some(name) => {
                    name.eq_ignore_ascii_case("none") || name.eq_ignore_ascii_case("transparent")
                }
                None => matches!(
                    value,
                    ComponentValue::Token(
                        Token::Number { value: 0.0, .. } | Token::Dimension { value: 0.0, .. }
                    )
                ),
            };
            SpecifiedValue::Outline(!values.iter().any(is_nothing))
        }
        Longhand::ZIndex => {
            let is_auto = parse_ident(values).is_some_and(|it| it.eq_ignore_ascii_case("auto"));
            SpecifiedValue::ZIndex(if is_auto {
                None
            } else {
                Some(parse_integer(values)?)
            })
        }
        Longhand::Transform => SpecifiedValue::Transform(parse_transform(values)?),
        Longhand::Translate => SpecifiedValue::Transform(parse_translate(values)?),
        Longhand::Display => SpecifiedValue::Display(Display::parse(parse_ident(values)?)?),
        Longhand::Position => SpecifiedValue::Position(Position::parse(parse_ident(values)?)?),
        Longhand::Float => SpecifiedValue::Float(Float::parse(parse_ident(values)?)?),
        Longhand::Clear => SpecifiedValue::Clear(Clear::parse(parse_ident(values)?)?),
        Longhand::Top | Longhand::Right | Longhand::Bottom | Longhand::Left => {
            SpecifiedValue::Margin(parse_margin_spec(values)?)
        }
        Longhand::Width | Longhand::MinWidth => {
            SpecifiedValue::Size(parse_content_size(values).or_else(|| parse_size_spec(values))?)
        }
        Longhand::MaxWidth => SpecifiedValue::Size(
            parse_content_size(values).or_else(|| parse_max_size_spec(values))?,
        ),
        Longhand::Height | Longhand::MinHeight | Longhand::MaxHeight
            if parse_content_size(values).is_some() =>
        {
            // Heights depend on the content anyway.
            SpecifiedValue::Size(SpecifiedSize::Auto)
        }
        Longhand::Height | Longhand::MinHeight => SpecifiedValue::Size(parse_size_spec(values)?),
        Longhand::MaxHeight => SpecifiedValue::Size(parse_max_size_spec(values)?),
        Longhand::AspectRatio => SpecifiedValue::AspectRatio(parse_aspect_ratio(values)?),
        Longhand::ObjectFit => SpecifiedValue::ObjectFit(ObjectFit::parse(parse_ident(values)?)?),
        Longhand::ObjectPosition => SpecifiedValue::ObjectPosition(parse_object_position(values)?),
        Longhand::BoxSizing => SpecifiedValue::BoxSizing(BoxSizing::parse(parse_ident(values)?)?),
        Longhand::MarginTop
        | Longhand::MarginRight
        | Longhand::MarginBottom
        | Longhand::MarginLeft => SpecifiedValue::Margin(parse_margin_spec(values)?),
        Longhand::PaddingTop
        | Longhand::PaddingRight
        | Longhand::PaddingBottom
        | Longhand::PaddingLeft => {
            SpecifiedValue::Padding(parse_non_negative_length_percentage(values)?)
        }
        Longhand::BorderTopWidth
        | Longhand::BorderRightWidth
        | Longhand::BorderBottomWidth
        | Longhand::BorderLeftWidth => {
            SpecifiedValue::BorderWidth(parse_border_width_spec(values)?)
        }
        Longhand::BorderTopStyle
        | Longhand::BorderRightStyle
        | Longhand::BorderBottomStyle
        | Longhand::BorderLeftStyle => {
            SpecifiedValue::BorderStyle(BorderStyle::parse(parse_ident(values)?)?)
        }
        Longhand::BorderTopColor
        | Longhand::BorderRightColor
        | Longhand::BorderBottomColor
        | Longhand::BorderLeftColor => {
            return parse_color_spec(values).map(SpecifiedValue::Color);
        }
        Longhand::BorderTopLeftRadius
        | Longhand::BorderTopRightRadius
        | Longhand::BorderBottomRightRadius
        | Longhand::BorderBottomLeftRadius => {
            let parts = whitespace_parts(values);
            let ([x] | [x, _]) = parts.as_slice() else {
                return None;
            };
            let y = parts.get(1).unwrap_or(x);
            SpecifiedValue::Radius([
                parse_non_negative_length_percentage(x)?,
                parse_non_negative_length_percentage(y)?,
            ])
        }
        Longhand::BoxShadow => SpecifiedValue::BoxShadow(parse_box_shadow(values)?),
        Longhand::Content => SpecifiedValue::Content(parse_content(values)?),
        Longhand::FontFamily => SpecifiedValue::FontFamily(parse_font_family(values)?),
        Longhand::FontSize => SpecifiedValue::FontSize(parse_font_size_spec(values)?),
        Longhand::FontWeight => SpecifiedValue::FontWeight(parse_font_weight_spec(values)?),
        Longhand::FontStyle => {
            let ident = parse_ident(values)?.to_ascii_lowercase();
            let style = match ident.as_str() {
                "normal" => FontStyle::Normal,
                "italic" => FontStyle::Italic,
                "oblique" => FontStyle::Oblique,
                _ => return None,
            };
            SpecifiedValue::FontStyle(style)
        }
        Longhand::LineHeight => SpecifiedValue::LineHeight(parse_line_height_spec(values)?),
        Longhand::TextAlign => SpecifiedValue::TextAlign(parse_text_align(values)?),
        Longhand::WhiteSpace => {
            SpecifiedValue::WhiteSpace(WhiteSpace::parse(parse_ident(values)?)?)
        }
        Longhand::Direction => SpecifiedValue::Direction(parse_direction(values)?),
        Longhand::UnicodeBidi => SpecifiedValue::UnicodeBidi(parse_unicode_bidi(values)?),
        Longhand::VerticalAlign => SpecifiedValue::VerticalAlign(parse_vertical_align(values)?),
        Longhand::BorderCollapse => SpecifiedValue::BorderCollapse(parse_border_collapse(values)?),
        Longhand::BorderSpacing => return parse_border_spacing(values),
        Longhand::ListStyleType => {
            SpecifiedValue::ListStyleType(ListStyleType::parse(parse_ident(values)?))
        }
        Longhand::TextDecorationLine => {
            SpecifiedValue::TextDecorationLine(parse_text_decoration_line(values)?)
        }
        Longhand::OverflowX | Longhand::OverflowY => {
            SpecifiedValue::Overflow(Overflow::parse(parse_ident(values)?)?)
        }
        Longhand::FlexDirection => {
            SpecifiedValue::FlexDirection(FlexDirection::parse(parse_ident(values)?)?)
        }
        Longhand::FlexWrap => SpecifiedValue::FlexWrap(FlexWrap::parse(parse_ident(values)?)?),
        Longhand::FlexGrow | Longhand::FlexShrink => {
            let number = parse_number(values)?;
            if number < 0.0 {
                return None;
            }
            if longhand == Longhand::FlexGrow {
                SpecifiedValue::FlexGrow(number as f32)
            } else {
                SpecifiedValue::FlexShrink(number as f32)
            }
        }
        Longhand::FlexBasis => SpecifiedValue::FlexBasis(parse_flex_basis_spec(values)?),
        Longhand::JustifyContent => {
            SpecifiedValue::JustifyContent(JustifyContent::parse(parse_ident(values)?)?)
        }
        Longhand::AlignItems => {
            SpecifiedValue::AlignItems(AlignItems::parse(parse_ident(values)?)?)
        }
        Longhand::AlignSelf => SpecifiedValue::AlignSelf(AlignSelf::parse(parse_ident(values)?)?),
        Longhand::Order => SpecifiedValue::Order(parse_integer(values)?),
        Longhand::GridTemplateColumns | Longhand::GridTemplateRows => {
            SpecifiedValue::GridTemplate(parse_grid_template_spec(values)?)
        }
        Longhand::GridAutoFlow => SpecifiedValue::GridAutoFlow(parse_grid_auto_flow(values)?),
        Longhand::RowGap | Longhand::ColumnGap => {
            SpecifiedValue::Gap(parse_non_negative_length_percentage(values)?)
        }
    })
}

const TEXT_DECORATION_LONGHANDS: &[Longhand] = &[Longhand::TextDecorationLine];
const LIST_STYLE_LONGHANDS: &[Longhand] = &[Longhand::ListStyleType];
const MARGIN_LONGHANDS: &[Longhand] = &[
    Longhand::MarginTop,
    Longhand::MarginRight,
    Longhand::MarginBottom,
    Longhand::MarginLeft,
];
const INSET_LONGHANDS: &[Longhand] = &[
    Longhand::Top,
    Longhand::Right,
    Longhand::Bottom,
    Longhand::Left,
];
const PADDING_LONGHANDS: &[Longhand] = &[
    Longhand::PaddingTop,
    Longhand::PaddingRight,
    Longhand::PaddingBottom,
    Longhand::PaddingLeft,
];
const BORDER_WIDTH_LONGHANDS: &[Longhand] = &[
    Longhand::BorderTopWidth,
    Longhand::BorderRightWidth,
    Longhand::BorderBottomWidth,
    Longhand::BorderLeftWidth,
];
const BORDER_STYLE_LONGHANDS: &[Longhand] = &[
    Longhand::BorderTopStyle,
    Longhand::BorderRightStyle,
    Longhand::BorderBottomStyle,
    Longhand::BorderLeftStyle,
];
const BORDER_COLOR_LONGHANDS: &[Longhand] = &[
    Longhand::BorderTopColor,
    Longhand::BorderRightColor,
    Longhand::BorderBottomColor,
    Longhand::BorderLeftColor,
];
const BORDER_RADIUS_LONGHANDS: &[Longhand] = &[
    Longhand::BorderTopLeftRadius,
    Longhand::BorderTopRightRadius,
    Longhand::BorderBottomRightRadius,
    Longhand::BorderBottomLeftRadius,
];
const BORDER_ALL_LONGHANDS: &[Longhand] = &[
    Longhand::BorderTopWidth,
    Longhand::BorderRightWidth,
    Longhand::BorderBottomWidth,
    Longhand::BorderLeftWidth,
    Longhand::BorderTopStyle,
    Longhand::BorderRightStyle,
    Longhand::BorderBottomStyle,
    Longhand::BorderLeftStyle,
    Longhand::BorderTopColor,
    Longhand::BorderRightColor,
    Longhand::BorderBottomColor,
    Longhand::BorderLeftColor,
];
const BORDER_TOP_LONGHANDS: &[Longhand] = &[
    Longhand::BorderTopWidth,
    Longhand::BorderTopStyle,
    Longhand::BorderTopColor,
];
const BORDER_RIGHT_LONGHANDS: &[Longhand] = &[
    Longhand::BorderRightWidth,
    Longhand::BorderRightStyle,
    Longhand::BorderRightColor,
];
const BORDER_BOTTOM_LONGHANDS: &[Longhand] = &[
    Longhand::BorderBottomWidth,
    Longhand::BorderBottomStyle,
    Longhand::BorderBottomColor,
];
const BORDER_LEFT_LONGHANDS: &[Longhand] = &[
    Longhand::BorderLeftWidth,
    Longhand::BorderLeftStyle,
    Longhand::BorderLeftColor,
];
const BACKGROUND_LONGHANDS: &[Longhand] = &[
    Longhand::BackgroundColor,
    Longhand::Background(LayerField::Image),
    Longhand::Background(LayerField::PositionX),
    Longhand::Background(LayerField::PositionY),
    Longhand::Background(LayerField::Size),
    Longhand::Background(LayerField::Repeat),
    Longhand::Background(LayerField::Origin),
    Longhand::Background(LayerField::Clip),
];
const BACKGROUND_POSITION_LONGHANDS: &[Longhand] = &[
    Longhand::Background(LayerField::PositionX),
    Longhand::Background(LayerField::PositionY),
];
const MASK_LONGHANDS: &[Longhand] = &[
    Longhand::Mask(LayerField::Image),
    Longhand::Mask(LayerField::PositionX),
    Longhand::Mask(LayerField::PositionY),
    Longhand::Mask(LayerField::Size),
    Longhand::Mask(LayerField::Repeat),
    Longhand::Mask(LayerField::Origin),
    Longhand::Mask(LayerField::Clip),
];
const MASK_POSITION_LONGHANDS: &[Longhand] = &[
    Longhand::Mask(LayerField::PositionX),
    Longhand::Mask(LayerField::PositionY),
];
const OVERFLOW_LONGHANDS: &[Longhand] = &[Longhand::OverflowX, Longhand::OverflowY];
const FLEX_LONGHANDS: &[Longhand] = &[
    Longhand::FlexGrow,
    Longhand::FlexShrink,
    Longhand::FlexBasis,
];
const FLEX_FLOW_LONGHANDS: &[Longhand] = &[Longhand::FlexDirection, Longhand::FlexWrap];
const FONT_LONGHANDS: &[Longhand] = &[
    Longhand::FontStyle,
    Longhand::FontWeight,
    Longhand::FontSize,
    Longhand::LineHeight,
    Longhand::FontFamily,
];
const GAP_LONGHANDS: &[Longhand] = &[Longhand::RowGap, Longhand::ColumnGap];

fn shorthand_longhands(name: &str) -> Option<&'static [Longhand]> {
    Some(match name {
        "margin" => MARGIN_LONGHANDS,
        "inset" => INSET_LONGHANDS,
        "padding" => PADDING_LONGHANDS,
        "border" => BORDER_ALL_LONGHANDS,
        "border-top" => BORDER_TOP_LONGHANDS,
        "border-right" => BORDER_RIGHT_LONGHANDS,
        "border-bottom" => BORDER_BOTTOM_LONGHANDS,
        "border-left" => BORDER_LEFT_LONGHANDS,
        "border-width" => BORDER_WIDTH_LONGHANDS,
        "border-style" => BORDER_STYLE_LONGHANDS,
        "border-color" => BORDER_COLOR_LONGHANDS,
        "border-radius" | "-webkit-border-radius" => BORDER_RADIUS_LONGHANDS,
        "background" => BACKGROUND_LONGHANDS,
        "background-position" => BACKGROUND_POSITION_LONGHANDS,
        "mask" | "-webkit-mask" => MASK_LONGHANDS,
        "mask-position" | "-webkit-mask-position" => MASK_POSITION_LONGHANDS,
        "overflow" => OVERFLOW_LONGHANDS,
        "flex" => FLEX_LONGHANDS,
        "flex-flow" => FLEX_FLOW_LONGHANDS,
        "font" => FONT_LONGHANDS,
        "gap" | "grid-gap" => GAP_LONGHANDS,
        "text-decoration" => TEXT_DECORATION_LONGHANDS,
        "list-style" => LIST_STYLE_LONGHANDS,
        _ => return None,
    })
}

fn expand_four<T: Clone>(values: Vec<T>) -> Option<[T; 4]> {
    match values.as_slice() {
        [a] => Some([a.clone(), a.clone(), a.clone(), a.clone()]),
        [a, b] => Some([a.clone(), b.clone(), a.clone(), b.clone()]),
        [a, b, c] => Some([a.clone(), b.clone(), c.clone(), b.clone()]),
        [a, b, c, d] => Some([a.clone(), b.clone(), c.clone(), d.clone()]),
        _ => None,
    }
}

fn four_values(values: &[ComponentValue]) -> Option<Vec<&[ComponentValue]>> {
    let parts = whitespace_parts(trim(values));
    if (1..=4).contains(&parts.len()) {
        Some(parts)
    } else {
        None
    }
}

fn parse_margin_or_padding(
    values: &[ComponentValue],
    longhands: &'static [Longhand],
    margin: bool,
) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let parts = four_values(values)?;
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        if margin {
            parsed.push(SpecifiedValue::Margin(parse_margin_spec(part)?));
        } else {
            parsed.push(SpecifiedValue::Padding(
                parse_non_negative_length_percentage(part)?,
            ));
        }
    }
    let expanded = expand_four(parsed)?;
    Some(longhands.iter().copied().zip(expanded).collect::<Vec<_>>())
}

struct BorderParts {
    width: SpecifiedBorderWidth,
    style: BorderStyle,
    color: SpecifiedColor,
}

fn parse_border_parts(values: &[ComponentValue]) -> Option<BorderParts> {
    let parts = whitespace_parts(trim(values));
    if parts.is_empty() {
        return None;
    }
    let mut width = None;
    let mut style = None;
    let mut color = None;
    for part in parts {
        if width.is_none() {
            if let Some(parsed) = parse_border_width_spec(part) {
                width = Some(parsed);
                continue;
            }
        }
        if style.is_none() {
            if let Some(ident) = parse_ident(part) {
                if let Some(parsed) = BorderStyle::parse(ident) {
                    style = Some(parsed);
                    continue;
                }
            }
        }
        if color.is_none() {
            if let Some(parsed) = parse_color_spec(part) {
                color = Some(parsed);
                continue;
            }
        }
        return None;
    }
    Some(BorderParts {
        width: width.unwrap_or(SpecifiedBorderWidth::Medium),
        style: style.unwrap_or(BorderStyle::None),
        color: color.unwrap_or(SpecifiedColor::CurrentColor),
    })
}

fn border_entries(
    longhands: &'static [Longhand],
    parts: &BorderParts,
) -> Vec<(Longhand, SpecifiedValue)> {
    let mut entries = Vec::new();
    for &longhand in longhands {
        let value = match longhand {
            Longhand::BorderTopWidth
            | Longhand::BorderRightWidth
            | Longhand::BorderBottomWidth
            | Longhand::BorderLeftWidth => SpecifiedValue::BorderWidth(parts.width.clone()),
            Longhand::BorderTopStyle
            | Longhand::BorderRightStyle
            | Longhand::BorderBottomStyle
            | Longhand::BorderLeftStyle => SpecifiedValue::BorderStyle(parts.style),
            _ => SpecifiedValue::Color(parts.color),
        };
        entries.push((longhand, value));
    }
    entries
}

fn parse_border_shorthand(
    name: &str,
    values: &[ComponentValue],
) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    match name {
        "border" => {
            let parts = parse_border_parts(values)?;
            Some(border_entries(BORDER_ALL_LONGHANDS, &parts))
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let parts = parse_border_parts(values)?;
            let longhands = match name {
                "border-top" => BORDER_TOP_LONGHANDS,
                "border-right" => BORDER_RIGHT_LONGHANDS,
                "border-bottom" => BORDER_BOTTOM_LONGHANDS,
                _ => BORDER_LEFT_LONGHANDS,
            };
            Some(border_entries(longhands, &parts))
        }
        "border-width" => {
            let parts = four_values(values)?;
            let mut values = Vec::with_capacity(parts.len());
            for part in parts {
                values.push(SpecifiedValue::BorderWidth(parse_border_width_spec(part)?));
            }
            let expanded = expand_four(values)?;
            Some(
                BORDER_WIDTH_LONGHANDS
                    .iter()
                    .copied()
                    .zip(expanded)
                    .collect(),
            )
        }
        "border-style" => {
            let parts = four_values(values)?;
            let mut values = Vec::with_capacity(parts.len());
            for part in parts {
                values.push(SpecifiedValue::BorderStyle(BorderStyle::parse(
                    parse_ident(part)?,
                )?));
            }
            let expanded = expand_four(values)?;
            Some(
                BORDER_STYLE_LONGHANDS
                    .iter()
                    .copied()
                    .zip(expanded)
                    .collect(),
            )
        }
        "border-color" => {
            let parts = four_values(values)?;
            let mut values = Vec::with_capacity(parts.len());
            for part in parts {
                values.push(SpecifiedValue::Color(parse_color_spec(part)?));
            }
            let expanded = expand_four(values)?;
            Some(
                BORDER_COLOR_LONGHANDS
                    .iter()
                    .copied()
                    .zip(expanded)
                    .collect(),
            )
        }
        _ => None,
    }
}

/// `border-radius`: up to four horizontal radii, and vertical ones after a slash.
fn parse_radius_shorthand(values: &[ComponentValue]) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let radii = |values: &[ComponentValue]| {
        let parts = four_values(values)?.into_iter();
        let radii: Option<Vec<_>> = parts.map(parse_non_negative_length_percentage).collect();
        expand_four(radii?)
    };
    let mut axes = values.splitn(2, |it| matches!(it.as_token(), Some(Token::Delim('/'))));
    let horizontal = radii(axes.next()?)?;
    let vertical = match axes.next() {
        Some(vertical) => radii(vertical)?,
        None => horizontal.clone(),
    };
    let pairs = horizontal.into_iter().zip(vertical);
    let pairs = pairs.map(|(x, y)| SpecifiedValue::Radius([x, y]));
    Some(BORDER_RADIUS_LONGHANDS.iter().copied().zip(pairs).collect())
}

fn parse_overflow_shorthand(values: &[ComponentValue]) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let parts = whitespace_parts(trim(values));
    if !(1..=2).contains(&parts.len()) {
        return None;
    }
    let x = Overflow::parse(parse_ident(parts[0])?)?;
    let y = if parts.len() == 2 {
        Overflow::parse(parse_ident(parts[1])?)?
    } else {
        x
    };
    Some(
        OVERFLOW_LONGHANDS
            .iter()
            .copied()
            .zip([SpecifiedValue::Overflow(x), SpecifiedValue::Overflow(y)])
            .collect(),
    )
}

fn parse_flex_flow_shorthand(values: &[ComponentValue]) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let parts = whitespace_parts(trim(values));
    if !(1..=2).contains(&parts.len()) {
        return None;
    }
    let mut direction = None;
    let mut wrap = None;
    for part in parts {
        let ident = parse_ident(part)?;
        if let Some(parsed) = FlexDirection::parse(ident) {
            if direction.replace(parsed).is_some() {
                return None;
            }
        } else {
            let parsed = FlexWrap::parse(ident)?;
            if wrap.replace(parsed).is_some() {
                return None;
            }
        }
    }
    Some(
        FLEX_FLOW_LONGHANDS
            .iter()
            .copied()
            .zip([
                SpecifiedValue::FlexDirection(direction.unwrap_or(FlexDirection::Row)),
                SpecifiedValue::FlexWrap(wrap.unwrap_or(FlexWrap::NoWrap)),
            ])
            .collect(),
    )
}

fn parse_flex_shorthand(values: &[ComponentValue]) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let trimmed = trim(values);
    let parts = whitespace_parts(trimmed);
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        if let Some(ident) = parse_ident(parts[0]) {
            if ident.eq_ignore_ascii_case("none") {
                return Some(flex_entries(
                    SpecifiedValue::FlexGrow(0.0),
                    SpecifiedValue::FlexShrink(0.0),
                    SpecifiedValue::FlexBasis(SpecifiedFlexBasis::Auto),
                ));
            }
            if ident.eq_ignore_ascii_case("auto") {
                return Some(flex_entries(
                    SpecifiedValue::FlexGrow(1.0),
                    SpecifiedValue::FlexShrink(1.0),
                    SpecifiedValue::FlexBasis(SpecifiedFlexBasis::Auto),
                ));
            }
        }
    }
    let zero_basis =
        SpecifiedValue::FlexBasis(SpecifiedFlexBasis::Length(LengthPercentage::Percent(0.0)));
    let number_at = |part: &[ComponentValue]| -> Option<f32> {
        let number = parse_number(part)?;
        if number < 0.0 || !number.is_finite() {
            return None;
        }
        Some(number as f32)
    };
    match parts.as_slice() {
        [first] => {
            if let Some(grow) = number_at(first) {
                return Some(flex_entries(
                    SpecifiedValue::FlexGrow(grow),
                    SpecifiedValue::FlexShrink(1.0),
                    zero_basis,
                ));
            }
            let basis = parse_flex_basis_spec(first)?;
            Some(flex_entries(
                SpecifiedValue::FlexGrow(1.0),
                SpecifiedValue::FlexShrink(1.0),
                SpecifiedValue::FlexBasis(basis),
            ))
        }
        [first, second] => {
            let grow = number_at(first)?;
            if let Some(shrink) = number_at(second) {
                return Some(flex_entries(
                    SpecifiedValue::FlexGrow(grow),
                    SpecifiedValue::FlexShrink(shrink),
                    zero_basis,
                ));
            }
            let basis = parse_flex_basis_spec(second)?;
            Some(flex_entries(
                SpecifiedValue::FlexGrow(grow),
                SpecifiedValue::FlexShrink(1.0),
                SpecifiedValue::FlexBasis(basis),
            ))
        }
        [first, second, third] => {
            let grow = number_at(first)?;
            let shrink = number_at(second)?;
            let basis = parse_flex_basis_spec(third)?;
            Some(flex_entries(
                SpecifiedValue::FlexGrow(grow),
                SpecifiedValue::FlexShrink(shrink),
                SpecifiedValue::FlexBasis(basis),
            ))
        }
        _ => None,
    }
}

fn flex_entries(
    grow: SpecifiedValue,
    shrink: SpecifiedValue,
    basis: SpecifiedValue,
) -> Vec<(Longhand, SpecifiedValue)> {
    FLEX_LONGHANDS
        .iter()
        .copied()
        .zip([grow, shrink, basis])
        .collect()
}

fn parse_background_shorthand(
    values: &[ComponentValue],
) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let mut shorthand = parse_layer_shorthand(values, LayerKind::Background)?;
    let color = shorthand.color.take();
    let color = color.unwrap_or(SpecifiedColor::Color(Color::TRANSPARENT));
    let mut entries = shorthand.into_entries(Longhand::Background);
    entries.push((Longhand::BackgroundColor, SpecifiedValue::Color(color)));
    Some(entries)
}

fn parse_font_shorthand(values: &[ComponentValue]) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let values = trim(values);
    if values.is_empty() {
        return None;
    }
    let mut size_index = None;
    for (index, value) in values.iter().enumerate() {
        if value.is_whitespace() {
            continue;
        }
        if let Some(size) = parse_font_size_spec(std::slice::from_ref(value)) {
            size_index = Some((index, size));
            break;
        }
    }
    let (size_index, font_size) = size_index?;

    let mut font_style = FontStyle::Normal;
    let mut font_weight = SpecifiedFontWeight::Number(400.0);
    for part in whitespace_parts(&values[..size_index]) {
        if let Some(ident) = parse_ident(part) {
            match ident.to_ascii_lowercase().as_str() {
                "normal" => {}
                "italic" => font_style = FontStyle::Italic,
                "oblique" => font_style = FontStyle::Oblique,
                "bold" => font_weight = SpecifiedFontWeight::Number(700.0),
                "bolder" => font_weight = SpecifiedFontWeight::Bolder,
                "lighter" => font_weight = SpecifiedFontWeight::Lighter,
                _ => return None,
            }
        } else {
            let number = parse_number(part)?;
            if !(1.0..=1000.0).contains(&number) {
                return None;
            }
            font_weight = SpecifiedFontWeight::Number(number as f32);
        }
    }

    let mut cursor = size_index + 1;
    let mut line_height = SpecifiedLineHeight::Normal;
    while cursor < values.len() && values[cursor].is_whitespace() {
        cursor += 1;
    }
    if cursor < values.len() && matches!(values[cursor].as_token(), Some(Token::Delim('/'))) {
        cursor += 1;
        while cursor < values.len() && values[cursor].is_whitespace() {
            cursor += 1;
        }
        let component = values.get(cursor)?;
        line_height = parse_line_height_spec(std::slice::from_ref(component))?;
        cursor += 1;
        if cursor < values.len() && !values[cursor].is_whitespace() {
            return None;
        }
    }
    let family = parse_font_family(&values[cursor..])?;
    Some(vec![
        (Longhand::FontStyle, SpecifiedValue::FontStyle(font_style)),
        (
            Longhand::FontWeight,
            SpecifiedValue::FontWeight(font_weight),
        ),
        (Longhand::FontSize, SpecifiedValue::FontSize(font_size)),
        (
            Longhand::LineHeight,
            SpecifiedValue::LineHeight(line_height),
        ),
        (Longhand::FontFamily, SpecifiedValue::FontFamily(family)),
    ])
}

fn parse_gap_shorthand(values: &[ComponentValue]) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    let parts = whitespace_parts(trim(values));
    if !(1..=2).contains(&parts.len()) {
        return None;
    }
    let row = SpecifiedValue::Gap(parse_non_negative_length_percentage(parts[0])?);
    let column = if parts.len() == 2 {
        SpecifiedValue::Gap(parse_non_negative_length_percentage(parts[1])?)
    } else {
        row.clone()
    };
    Some(GAP_LONGHANDS.iter().copied().zip([row, column]).collect())
}

/// Parse a declaration into longhand specified values.
///
/// Returns `None` for unsupported or invalid declarations, and for custom
/// properties (which are handled by the cascade separately).
#[must_use]
pub fn parse_declaration_value(
    name: &str,
    values: &[ComponentValue],
) -> Option<Vec<(Longhand, SpecifiedValue)>> {
    if name.starts_with("--") {
        return None;
    }
    let values = trim(values);
    if let Some(keyword) = CssWideKeyword::parse(values) {
        if let Some(longhand) = Longhand::from_name(name) {
            return Some(vec![(longhand, SpecifiedValue::CssWide(keyword))]);
        }
        if let Some(longhands) = shorthand_longhands(name) {
            return Some(
                longhands
                    .iter()
                    .map(|&longhand| (longhand, SpecifiedValue::CssWide(keyword)))
                    .collect(),
            );
        }
        return None;
    }
    if let Some(longhand) = Longhand::from_name(name) {
        return parse_longhand(longhand, values).map(|value| vec![(longhand, value)]);
    }
    match name {
        "margin" => parse_margin_or_padding(values, MARGIN_LONGHANDS, true),
        "inset" => parse_margin_or_padding(values, INSET_LONGHANDS, true),
        "padding" => parse_margin_or_padding(values, PADDING_LONGHANDS, false),
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
        | "border-width" | "border-style" | "border-color" => parse_border_shorthand(name, values),
        "border-radius" | "-webkit-border-radius" => parse_radius_shorthand(values),
        "overflow" => parse_overflow_shorthand(values),
        "flex" => parse_flex_shorthand(values),
        "flex-flow" => parse_flex_flow_shorthand(values),
        "background" => parse_background_shorthand(values),
        "background-position" => {
            let positions = parse_layer_positions(values)?;
            Some(position_entries(Longhand::Background, positions))
        }
        "mask" | "-webkit-mask" => {
            let shorthand = parse_layer_shorthand(values, LayerKind::Mask)?;
            Some(shorthand.into_entries(Longhand::Mask))
        }
        "mask-position" | "-webkit-mask-position" => {
            let positions = parse_layer_positions(values)?;
            Some(position_entries(Longhand::Mask, positions))
        }
        "font" => parse_font_shorthand(values),
        "gap" | "grid-gap" => parse_gap_shorthand(values),
        "text-decoration" => parse_text_decoration_shorthand(values),
        "list-style" => parse_list_style_shorthand(values),
        _ => None,
    }
}

/// Longhands affected by a shorthand, for CSS-wide and invalid-at-computed-time
/// handling.
#[must_use]
pub fn shorthand_longhands_for(name: &str) -> Option<&'static [Longhand]> {
    shorthand_longhands(name)
}
