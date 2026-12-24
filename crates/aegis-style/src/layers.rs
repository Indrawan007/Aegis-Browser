//! Images behind an element (`background-*`) and images that cut it out
//! (`mask-*`). Both are lists of layers with the same properties.

use std::sync::{Arc, LazyLock};

use aegis_css::{Color, ComponentValue, LengthContext, LengthPercentage, Token};
use aegis_css::{parse_ident, parser::trim_whitespace as trim};

use crate::computed::{MarginValue, Size};
use crate::engine::{resolve_distance, resolve_size};
use crate::gradient::{Gradient, SpecifiedGradient};
use crate::parse::{
    Longhand, SpecifiedColor, SpecifiedSize, SpecifiedValue, parse_color_spec,
    parse_non_negative_length_percentage, whitespace_parts,
};

/// Most layers of one element. Longer lists are invalid.
const MAX_LAYERS: usize = 64;

/// The address of an image as it is written in a stylesheet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageUrl {
    pub url: Arc<str>,
    /// Address of the stylesheet that `url` refers to. `None` stands for the
    /// document.
    pub base: Option<Arc<str>>,
}

/// The image of a layer.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerImage<G = Gradient> {
    Url(ImageUrl),
    Gradient(Arc<G>),
}

impl<G> LayerImage<G> {
    /// The address of an image that has to be loaded.
    #[must_use]
    pub fn url(&self) -> Option<&ImageUrl> {
        match self {
            Self::Url(url) => Some(url),
            Self::Gradient(_) => None,
        }
    }
}

/// Where an image is in the area that it is positioned in, along one axis.
/// Percentages refer to the space that the image leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct ImagePosition {
    /// Whether the offset is measured from the right or bottom edge.
    pub from_end: bool,
    pub offset: MarginValue,
}

impl ImagePosition {
    pub(crate) const CENTER: Self = Self {
        from_end: false,
        offset: MarginValue::Percent(50.0),
    };
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImageSize {
    Cover,
    Contain,
    /// Width and height.
    Explicit(Size, Size),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRepeat {
    Repeat,
    NoRepeat,
    /// Change the size so that a whole number of images fits.
    Round,
    /// Leave gaps so that whole images reach the edges.
    Space,
}

/// A part of the box of an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxArea {
    Border,
    Padding,
    Content,
}

/// One image with everything that applies to it.
#[derive(Clone, Copy, Debug)]
pub struct ImageLayer<'a> {
    pub image: Option<&'a LayerImage>,
    /// Horizontal and vertical.
    pub position: [&'a ImagePosition; 2],
    pub size: &'a ImageSize,
    pub repeat: [ImageRepeat; 2],
    /// The area that the position and size refer to.
    pub origin: BoxArea,
    /// The area in which the image shows.
    pub clip: BoxArea,
}

/// Computed values of all `background-*` or `mask-*` properties. No list is
/// empty; a list that is shorter than `images` starts over.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageLayers {
    images: Vec<Option<LayerImage>>,
    positions: [Vec<ImagePosition>; 2],
    sizes: Vec<ImageSize>,
    repeats: Vec<[ImageRepeat; 2]>,
    origins: Vec<BoxArea>,
    clips: Vec<BoxArea>,
}

impl ImageLayers {
    /// The initial values, which are shared by all elements.
    pub(crate) fn initial(kind: LayerKind) -> Arc<Self> {
        static BACKGROUND: LazyLock<Arc<ImageLayers>> =
            LazyLock::new(|| Arc::new(ImageLayers::new(BoxArea::Padding)));
        static MASK: LazyLock<Arc<ImageLayers>> =
            LazyLock::new(|| Arc::new(ImageLayers::new(BoxArea::Border)));
        Arc::clone(match kind {
            LayerKind::Background => &BACKGROUND,
            LayerKind::Mask => &MASK,
        })
    }

    fn new(origin: BoxArea) -> Self {
        let start = || {
            vec![ImagePosition {
                from_end: false,
                offset: MarginValue::Percent(0.0),
            }]
        };
        Self {
            images: vec![None],
            positions: [start(), start()],
            sizes: vec![ImageSize::Explicit(Size::Auto, Size::Auto)],
            repeats: vec![[ImageRepeat::Repeat; 2]],
            origins: vec![origin],
            clips: vec![BoxArea::Border],
        }
    }

    /// Whether any layer has an image.
    #[must_use]
    pub fn has_images(&self) -> bool {
        self.images.iter().any(Option::is_some)
    }

    /// The layers, starting with the top one.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = ImageLayer<'_>> + ExactSizeIterator {
        self.images
            .iter()
            .enumerate()
            .map(|(index, image)| ImageLayer {
                image: image.as_ref(),
                position: self.positions.each_ref().map(|list| cycle(list, index)),
                size: cycle(&self.sizes, index),
                repeat: *cycle(&self.repeats, index),
                origin: *cycle(&self.origins, index),
                clip: *cycle(&self.clips, index),
            })
    }

    /// The part of the box behind which the background color shows.
    #[must_use]
    pub fn color_clip(&self) -> BoxArea {
        *cycle(&self.clips, self.images.len() - 1)
    }

    pub(crate) fn set(
        &mut self,
        field: LayerField,
        value: &SpecifiedLayers,
        context: &LengthContext,
        current: Color,
    ) {
        match (field, value) {
            (LayerField::Image, SpecifiedLayers::Images(images)) => {
                let images = images.iter().map(|image| {
                    Some(match image.as_ref()? {
                        LayerImage::Url(url) => LayerImage::Url(url.clone()),
                        LayerImage::Gradient(gradient) => {
                            LayerImage::Gradient(Arc::new(gradient.compute(context, current)))
                        }
                    })
                });
                self.images = images.collect();
            }
            (LayerField::PositionX | LayerField::PositionY, SpecifiedLayers::Positions(list)) => {
                let positions = list.iter().map(|position| position.compute(context));
                let axis = usize::from(field == LayerField::PositionY);
                self.positions[axis] = positions.collect();
            }
            (LayerField::Size, SpecifiedLayers::Sizes(sizes)) => {
                let sizes = sizes.iter().map(|size| match size {
                    SpecifiedImageSize::Cover => ImageSize::Cover,
                    SpecifiedImageSize::Contain => ImageSize::Contain,
                    SpecifiedImageSize::Explicit(width, height) => ImageSize::Explicit(
                        resolve_size(width, context),
                        resolve_size(height, context),
                    ),
                });
                self.sizes = sizes.collect();
            }
            (LayerField::Repeat, SpecifiedLayers::Repeats(list)) => self.repeats.clone_from(list),
            (LayerField::Origin, SpecifiedLayers::Areas(list)) => self.origins.clone_from(list),
            (LayerField::Clip, SpecifiedLayers::Areas(list)) => self.clips.clone_from(list),
            _ => {}
        }
    }

    pub(crate) fn copy_field(&mut self, source: &Self, field: LayerField) {
        match field {
            LayerField::Image => self.images.clone_from(&source.images),
            LayerField::PositionX => self.positions[0].clone_from(&source.positions[0]),
            LayerField::PositionY => self.positions[1].clone_from(&source.positions[1]),
            LayerField::Size => self.sizes.clone_from(&source.sizes),
            LayerField::Repeat => self.repeats.clone_from(&source.repeats),
            LayerField::Origin => self.origins.clone_from(&source.origins),
            LayerField::Clip => self.clips.clone_from(&source.clips),
        }
    }
}

fn cycle<T>(list: &[T], index: usize) -> &T {
    &list[index % list.len()]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    Background,
    Mask,
}

/// The property of a layer that a longhand sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LayerField {
    Image,
    PositionX,
    PositionY,
    Size,
    Repeat,
    Origin,
    Clip,
}

impl LayerField {
    /// Parse the part of a property name after `background-` or `mask-`.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "image" => Self::Image,
            "position-x" => Self::PositionX,
            "position-y" => Self::PositionY,
            "size" => Self::Size,
            "repeat" => Self::Repeat,
            "origin" => Self::Origin,
            "clip" => Self::Clip,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpecifiedPosition {
    from_end: bool,
    offset: LengthPercentage,
}

impl SpecifiedPosition {
    const fn percent(percent: f32) -> Self {
        Self {
            from_end: false,
            offset: LengthPercentage::Percent(percent),
        }
    }

    /// The middle of both axes.
    pub(crate) const fn centers() -> [Self; 2] {
        [Self::percent(50.0), Self::percent(50.0)]
    }

    pub(crate) fn compute(&self, context: &LengthContext) -> ImagePosition {
        ImagePosition {
            from_end: self.from_end,
            offset: resolve_distance(&self.offset, context),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedImageSize {
    Cover,
    Contain,
    Explicit(SpecifiedSize, SpecifiedSize),
}

pub type SpecifiedImage = LayerImage<SpecifiedGradient>;

/// The value of one property for all layers. No list is empty.
#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedLayers {
    Images(Vec<Option<SpecifiedImage>>),
    Positions(Vec<SpecifiedPosition>),
    Sizes(Vec<SpecifiedImageSize>),
    Repeats(Vec<[ImageRepeat; 2]>),
    Areas(Vec<BoxArea>),
}

impl SpecifiedLayers {
    /// Make relative addresses refer to the stylesheet at `base`.
    pub(crate) fn set_base(&mut self, base: &Arc<str>) {
        if let Self::Images(images) = self {
            for image in images.iter_mut().flatten() {
                if let LayerImage::Url(image) = image {
                    image.base = Some(Arc::clone(base));
                }
            }
        }
    }
}

/// The longhands of a shorthand with one entry per layer.
#[derive(Debug, Default)]
pub(crate) struct LayerShorthand {
    pub color: Option<SpecifiedColor>,
    images: Vec<Option<SpecifiedImage>>,
    positions: [Vec<SpecifiedPosition>; 2],
    sizes: Vec<SpecifiedImageSize>,
    repeats: Vec<[ImageRepeat; 2]>,
    origins: Vec<BoxArea>,
    clips: Vec<BoxArea>,
}

impl LayerShorthand {
    pub(crate) fn into_entries(
        self,
        longhand: fn(LayerField) -> Longhand,
    ) -> Vec<(Longhand, SpecifiedValue)> {
        let mut entries = position_entries(longhand, self.positions);
        entries.extend(
            [
                (LayerField::Image, SpecifiedLayers::Images(self.images)),
                (LayerField::Size, SpecifiedLayers::Sizes(self.sizes)),
                (LayerField::Repeat, SpecifiedLayers::Repeats(self.repeats)),
                (LayerField::Origin, SpecifiedLayers::Areas(self.origins)),
                (LayerField::Clip, SpecifiedLayers::Areas(self.clips)),
            ]
            .map(|(field, layers)| (longhand(field), SpecifiedValue::Layers(layers))),
        );
        entries
    }
}

/// Longhand values for `background-position` or `mask-position`.
pub(crate) fn position_entries(
    longhand: fn(LayerField) -> Longhand,
    [x, y]: [Vec<SpecifiedPosition>; 2],
) -> Vec<(Longhand, SpecifiedValue)> {
    [(LayerField::PositionX, x), (LayerField::PositionY, y)]
        .map(|(field, positions)| {
            let layers = SpecifiedLayers::Positions(positions);
            (longhand(field), SpecifiedValue::Layers(layers))
        })
        .into()
}

/// The parts of a list that is separated by commas. `None` if there are too many.
fn layer_parts(values: &[ComponentValue]) -> Option<Vec<&[ComponentValue]>> {
    let parts: Vec<_> = values
        .split(|value| matches!(value.as_token(), Some(Token::Comma)))
        .map(trim)
        .collect();
    (parts.len() <= MAX_LAYERS).then_some(parts)
}

fn keyword(values: &[ComponentValue]) -> Option<String> {
    parse_ident(values).map(str::to_ascii_lowercase)
}

pub(crate) fn parse_layers(
    field: LayerField,
    values: &[ComponentValue],
    kind: LayerKind,
) -> Option<SpecifiedLayers> {
    let parts = layer_parts(values)?;
    let parts = parts.iter();
    Some(match field {
        LayerField::Image => {
            let images: Option<Vec<_>> = parts.map(|part| ImageValue::parse(part)).collect();
            SpecifiedLayers::Images(supported_images(images?, kind, false)?)
        }
        LayerField::PositionX | LayerField::PositionY => {
            let axis = usize::from(field == LayerField::PositionY);
            let positions = parts.map(|part| {
                let items: Option<Vec<_>> = whitespace_parts(part)
                    .into_iter()
                    .map(PositionItem::parse)
                    .collect();
                match items?.as_slice() {
                    [item] => item.on_axis(axis),
                    [edge, PositionItem::Offset(offset)] => edge.with_offset(axis, offset),
                    _ => None,
                }
            });
            SpecifiedLayers::Positions(positions.collect::<Option<_>>()?)
        }
        LayerField::Size => {
            let sizes = parts.map(|part| parse_size(&whitespace_parts(part)));
            SpecifiedLayers::Sizes(sizes.collect::<Option<_>>()?)
        }
        LayerField::Repeat => {
            let repeats = parts.map(|part| parse_repeat(&whitespace_parts(part)));
            SpecifiedLayers::Repeats(repeats.collect::<Option<_>>()?)
        }
        LayerField::Origin | LayerField::Clip => {
            let areas = parts.map(|part| parse_area(part, kind));
            SpecifiedLayers::Areas(areas.collect::<Option<_>>()?)
        }
    })
}

/// Horizontal and vertical positions from `background-position`.
pub(crate) fn parse_layer_positions(
    values: &[ComponentValue],
) -> Option<[Vec<SpecifiedPosition>; 2]> {
    let mut positions = [Vec::new(), Vec::new()];
    for part in layer_parts(values)? {
        let items: Option<Vec<_>> = whitespace_parts(part)
            .into_iter()
            .map(PositionItem::parse)
            .collect();
        let [x, y] = parse_position(&items?)?;
        positions[0].push(x);
        positions[1].push(y);
    }
    Some(positions)
}

/// The value of `object-position`.
pub(crate) fn parse_object_position(values: &[ComponentValue]) -> Option<[SpecifiedPosition; 2]> {
    parse_position_parts(&whitespace_parts(values))
}

/// A position whose parts are separate already.
pub(crate) fn parse_position_parts(parts: &[&[ComponentValue]]) -> Option<[SpecifiedPosition; 2]> {
    let items: Option<Vec<_>> = parts.iter().map(|part| PositionItem::parse(part)).collect();
    parse_position(&items?)
}

enum ImageValue {
    None,
    Image(SpecifiedImage),
    /// A valid value for an image that cannot be shown.
    Unsupported,
}

impl ImageValue {
    fn parse(values: &[ComponentValue]) -> Option<Self> {
        let [value] = trim(values) else {
            return None;
        };
        let url = match value {
            ComponentValue::Token(Token::Url(url)) => url,
            ComponentValue::Token(Token::Ident(name)) => {
                return name.eq_ignore_ascii_case("none").then_some(Self::None);
            }
            ComponentValue::Function { name, arguments } => {
                let name = name.to_ascii_lowercase();
                if name.ends_with("gradient") {
                    if let Some(gradient) = SpecifiedGradient::parse(&name, arguments) {
                        return Some(Self::Image(LayerImage::Gradient(Arc::new(gradient))));
                    }
                    // Other old forms are not worth the effort.
                    let is_old = matches!(
                        name.as_str(),
                        "-webkit-gradient"
                            | "-webkit-radial-gradient"
                            | "-webkit-repeating-radial-gradient"
                    );
                    return is_old.then_some(Self::Unsupported);
                }
                if name != "url" {
                    let is_image = matches!(
                        name.trim_start_matches("-webkit-"),
                        "image-set" | "image" | "cross-fade" | "element" | "paint"
                    );
                    return is_image.then_some(Self::Unsupported);
                }
                match trim(arguments) {
                    [ComponentValue::Token(Token::String(url)), ..] => url,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let url = url.trim();
        if url.is_empty() {
            return Some(Self::None);
        }
        if url.starts_with('#') {
            // Refers to an element of the page.
            return Some(Self::Unsupported);
        }
        Some(Self::Image(LayerImage::Url(ImageUrl {
            url: url.into(),
            base: None,
        })))
    }
}

/// Leave out images that cannot be shown. If nothing else remains, the value
/// counts as invalid, so that an earlier declaration for old browsers applies.
/// An incomplete mask would hide too much, so it is always invalid.
fn supported_images(
    images: Vec<ImageValue>,
    kind: LayerKind,
    has_color: bool,
) -> Option<Vec<Option<SpecifiedImage>>> {
    let has = |wanted: fn(&ImageValue) -> bool| images.iter().any(wanted);
    if has(|image| matches!(image, ImageValue::Unsupported))
        && (kind == LayerKind::Mask
            || !has_color && !has(|image| matches!(image, ImageValue::Image(_))))
    {
        return None;
    }
    let images = images.into_iter().map(|image| match image {
        ImageValue::Image(image) => Some(image),
        ImageValue::None | ImageValue::Unsupported => None,
    });
    Some(images.collect())
}

#[derive(Clone, Debug)]
enum PositionItem {
    /// The first or second edge of an axis: 0 is horizontal, 1 is vertical.
    Edge {
        axis: usize,
        is_end: bool,
    },
    Center,
    Offset(LengthPercentage),
}

impl PositionItem {
    fn parse(values: &[ComponentValue]) -> Option<Self> {
        let edge = |axis, is_end| Self::Edge { axis, is_end };
        Some(match keyword(values).as_deref() {
            Some("left") => edge(0, false),
            Some("right") => edge(0, true),
            Some("top") => edge(1, false),
            Some("bottom") => edge(1, true),
            Some("center") => Self::Center,
            Some(_) => return None,
            None => Self::Offset(LengthPercentage::parse(values)?),
        })
    }

    fn is_edge_of(&self, wanted: usize) -> bool {
        matches!(self, Self::Edge { axis, .. } if *axis == wanted)
    }

    /// The position if this is the only item for an axis.
    fn on_axis(&self, axis: usize) -> Option<SpecifiedPosition> {
        match self {
            Self::Center => Some(SpecifiedPosition::percent(50.0)),
            Self::Offset(offset) => Some(SpecifiedPosition {
                from_end: false,
                offset: offset.clone(),
            }),
            Self::Edge { is_end, .. } => self
                .is_edge_of(axis)
                .then(|| SpecifiedPosition::percent(if *is_end { 100.0 } else { 0.0 })),
        }
    }

    /// The position at a distance from this edge.
    fn with_offset(&self, axis: usize, offset: &LengthPercentage) -> Option<SpecifiedPosition> {
        match self {
            Self::Edge { is_end, .. } if self.is_edge_of(axis) => Some(SpecifiedPosition {
                from_end: *is_end,
                offset: offset.clone(),
            }),
            _ => None,
        }
    }
}

fn parse_position(items: &[PositionItem]) -> Option<[SpecifiedPosition; 2]> {
    let center = || SpecifiedPosition::percent(50.0);
    match items {
        [item] if item.is_edge_of(1) => Some([center(), item.on_axis(1)?]),
        [item] => Some([item.on_axis(0)?, center()]),
        [y, x] if y.is_edge_of(1) || x.is_edge_of(0) => {
            // Only keywords can be swapped.
            let is_offset = |item| matches!(item, &PositionItem::Offset(_));
            if is_offset(x) || is_offset(y) {
                return None;
            }
            Some([x.on_axis(0)?, y.on_axis(1)?])
        }
        [x, y] => Some([x.on_axis(0)?, y.on_axis(1)?]),
        [_, _, _] | [_, _, _, _] => {
            let mut positions = [None, None];
            let mut centers = 0;
            let mut rest = items;
            while let [item, tail @ ..] = rest {
                rest = tail;
                let PositionItem::Edge { axis, .. } = *item else {
                    if !matches!(item, PositionItem::Center) {
                        return None;
                    }
                    centers += 1;
                    continue;
                };
                let position = if let [PositionItem::Offset(offset), tail @ ..] = rest {
                    rest = tail;
                    item.with_offset(axis, offset)
                } else {
                    item.on_axis(axis)
                };
                if positions[axis].is_some() {
                    return None;
                }
                positions[axis] = position;
            }
            let missing = positions.iter().filter(|it| it.is_none()).count();
            if missing != centers || missing == 2 {
                return None;
            }
            Some(positions.map(|position| position.unwrap_or_else(center)))
        }
        _ => None,
    }
}

fn parse_size(parts: &[&[ComponentValue]]) -> Option<SpecifiedImageSize> {
    let length = |part: &[ComponentValue]| {
        if keyword(part).as_deref() == Some("auto") {
            return Some(SpecifiedSize::Auto);
        }
        parse_non_negative_length_percentage(part).map(SpecifiedSize::Length)
    };
    match parts {
        [part] => match keyword(part).as_deref() {
            Some("cover") => Some(SpecifiedImageSize::Cover),
            Some("contain") => Some(SpecifiedImageSize::Contain),
            _ => Some(SpecifiedImageSize::Explicit(
                length(part)?,
                SpecifiedSize::Auto,
            )),
        },
        [width, height] => Some(SpecifiedImageSize::Explicit(
            length(width)?,
            length(height)?,
        )),
        _ => None,
    }
}

fn parse_repeat(parts: &[&[ComponentValue]]) -> Option<[ImageRepeat; 2]> {
    let axis = |part: &[ComponentValue]| {
        Some(match keyword(part)?.as_str() {
            "repeat" => ImageRepeat::Repeat,
            "no-repeat" => ImageRepeat::NoRepeat,
            "round" => ImageRepeat::Round,
            "space" => ImageRepeat::Space,
            _ => return None,
        })
    };
    match parts {
        [part] => match keyword(part)?.as_str() {
            "repeat-x" => Some([ImageRepeat::Repeat, ImageRepeat::NoRepeat]),
            "repeat-y" => Some([ImageRepeat::NoRepeat, ImageRepeat::Repeat]),
            _ => Some([axis(part)?; 2]),
        },
        [x, y] => Some([axis(x)?, axis(y)?]),
        _ => None,
    }
}

fn parse_area(values: &[ComponentValue], kind: LayerKind) -> Option<BoxArea> {
    Some(match (keyword(values)?.as_str(), kind) {
        ("border-box", _) => BoxArea::Border,
        ("padding-box", _) => BoxArea::Padding,
        ("content-box", _) => BoxArea::Content,
        // For HTML elements these are the same.
        ("fill-box", LayerKind::Mask) => BoxArea::Content,
        ("stroke-box" | "view-box" | "no-clip", LayerKind::Mask) => BoxArea::Border,
        _ => return None,
    })
}

/// Parse `background` or `mask`.
pub(crate) fn parse_layer_shorthand(
    values: &[ComponentValue],
    kind: LayerKind,
) -> Option<LayerShorthand> {
    let parts = layer_parts(values)?;
    let mut shorthand = LayerShorthand::default();
    let mut images = Vec::new();
    let count = parts.len();
    for (index, part) in parts.into_iter().enumerate() {
        let color = parse_layer(part, kind, &mut shorthand, &mut images)?;
        // Only the last layer can have a color.
        if color.is_some() && index + 1 < count {
            return None;
        }
        shorthand.color = color;
    }
    shorthand.images = supported_images(images, kind, shorthand.color.is_some())?;
    Some(shorthand)
}

/// Parse one layer of a shorthand and return its color.
fn parse_layer(
    values: &[ComponentValue],
    kind: LayerKind,
    shorthand: &mut LayerShorthand,
    images: &mut Vec<ImageValue>,
) -> Option<Option<SpecifiedColor>> {
    // White space is often left out after a function.
    let items: Vec<&[ComponentValue]> = values
        .iter()
        .filter(|value| !value.is_whitespace())
        .map(std::slice::from_ref)
        .collect();
    if items.is_empty() {
        return None;
    }
    let mut color = None;
    let mut image = None;
    let mut position = None;
    let mut size = None;
    let mut repeat = None;
    let mut areas = Vec::new();
    let mut rest = items.as_slice();
    while let [item, tail @ ..] = rest {
        if image.is_none()
            && let Some(value) = ImageValue::parse(item)
        {
            image = Some(value);
            rest = tail;
        } else if repeat.is_none()
            && let Some(value) = parse_repeat(&rest[..1])
        {
            let pair = rest.get(..2).and_then(parse_repeat);
            rest = &rest[if pair.is_some() { 2 } else { 1 }..];
            repeat = pair.or(Some(value));
        } else if position.is_none() && PositionItem::parse(item).is_some() {
            let items: Vec<_> = rest
                .iter()
                .map_while(|item| PositionItem::parse(item))
                .collect();
            position = Some(parse_position(&items)?);
            rest = &rest[items.len()..];
            if let [slash, tail @ ..] = rest
                && matches!(slash[0].as_token(), Some(Token::Delim('/')))
            {
                let pair = tail.get(..2).and_then(parse_size);
                rest = &tail[if pair.is_some() { 2 } else { 1 }.min(tail.len())..];
                size = Some(match pair {
                    Some(pair) => pair,
                    None => parse_size(tail.get(..1)?)?,
                });
            }
        } else if areas.len() < 2
            && let Some(area) = parse_area(item, kind)
        {
            areas.push(area);
            rest = tail;
        } else if color.is_none()
            && kind == LayerKind::Background
            && let Some(value) = parse_color_spec(item)
        {
            color = Some(value);
            rest = tail;
        } else {
            let keyword = keyword(item)?;
            let is_ignored = match kind {
                LayerKind::Background => matches!(keyword.as_str(), "scroll" | "fixed" | "local"),
                LayerKind::Mask => matches!(
                    keyword.as_str(),
                    "alpha" | "match-source" | "add" | "source-over"
                ),
            };
            if !is_ignored {
                return None;
            }
            rest = tail;
        }
    }

    images.push(image.unwrap_or(ImageValue::None));
    let start = || SpecifiedPosition::percent(0.0);
    let [x, y] = position.unwrap_or_else(|| [start(), start()]);
    shorthand.positions[0].push(x);
    shorthand.positions[1].push(y);
    shorthand
        .sizes
        .push(size.unwrap_or(SpecifiedImageSize::Explicit(
            SpecifiedSize::Auto,
            SpecifiedSize::Auto,
        )));
    shorthand
        .repeats
        .push(repeat.unwrap_or([ImageRepeat::Repeat; 2]));
    let default_origin = match kind {
        LayerKind::Background => BoxArea::Padding,
        LayerKind::Mask => BoxArea::Border,
    };
    shorthand
        .origins
        .push(areas.first().copied().unwrap_or(default_origin));
    shorthand
        .clips
        .push(areas.last().copied().unwrap_or(BoxArea::Border));
    Some(color)
}
