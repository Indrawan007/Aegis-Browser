use std::sync::Arc;

use aegis_core::{Point, Rect, Size};

use crate::display_list::{
    DisplayItem, DisplayList, ImagePattern, PaintBorder, PaintShadow, PatternSource, TextPaint,
    Transform,
};
use crate::{
    BorderStyle, CompositorError, Gradient, GradientShape, MAX_DISPLAY_ITEMS, MAX_GRADIENT_STOPS,
    MAX_MASK_LAYERS, Rgba, RoundRect,
};

pub const MAX_FRAME_LAYERS: usize = 4096;
pub const MAX_DAMAGE_RECTS: usize = 100_000;
const MAX_FRAME_DIMENSION: f32 = 16_384.0;
const MAX_ENCODED_BYTES: usize = 64 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 1 << 20;
const MAGIC: &[u8; 8] = b"AEGISFR1";

pub type FrameError = CompositorError;
pub type DamageRect = Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub u32);

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: LayerId,
    /// Clipping bounds for the layer in frame coordinates.
    pub bounds: Rect,
    /// Translation applied to the layer's display list when compositing.
    pub offset: Point,
    pub display_list: DisplayList,
}

impl Layer {
    #[must_use]
    pub fn new(id: LayerId, bounds: Rect, display_list: DisplayList) -> Self {
        Self {
            id,
            bounds,
            offset: Point::default(),
            display_list,
        }
    }

    #[must_use]
    pub fn with_offset(mut self, offset: Point) -> Self {
        self.offset = offset;
        self
    }
}

/// A compositor-ready frame. Layers are painted in vector order; the root
/// layer is normally first. `damage` is advisory and may contain the whole
/// viewport for the first M3 implementation.
#[derive(Clone, Debug, PartialEq)]
pub struct CompositorFrame {
    pub size: Size,
    pub background: Rgba,
    pub layers: Vec<Layer>,
    pub damage: Vec<DamageRect>,
}

impl CompositorFrame {
    #[must_use]
    pub fn new(size: Size) -> Self {
        Self {
            size,
            background: Rgba::WHITE,
            layers: Vec::new(),
            damage: vec![Rect::new(0.0, 0.0, size.width, size.height)],
        }
    }

    pub fn add_layer(&mut self, layer: Layer) {
        self.layers.push(layer);
    }

    pub fn set_damage(&mut self, damage: Vec<DamageRect>) {
        self.damage = damage;
    }

    pub fn validate(&self) -> Result<(), FrameError> {
        if !self.size.width.is_finite()
            || !self.size.height.is_finite()
            || self.size.width <= 0.0
            || self.size.height <= 0.0
        {
            return Err(CompositorError::InvalidFrame(
                "frame size must be finite and positive",
            ));
        }
        if self.size.width > MAX_FRAME_DIMENSION || self.size.height > MAX_FRAME_DIMENSION {
            return Err(CompositorError::LimitExceeded("frame dimensions"));
        }
        if self.layers.len() > MAX_FRAME_LAYERS {
            return Err(CompositorError::LimitExceeded("frame layer count"));
        }
        if self.damage.len() > MAX_DAMAGE_RECTS {
            return Err(CompositorError::LimitExceeded("damage rectangle count"));
        }
        let mut total_items = 0_usize;
        for layer in &self.layers {
            validate_rect(layer.bounds)?;
            if !layer.offset.x.is_finite() || !layer.offset.y.is_finite() {
                return Err(CompositorError::InvalidFrame("layer offset must be finite"));
            }
            layer.display_list.validate()?;
            total_items = total_items.saturating_add(layer.display_list.len());
            if total_items > MAX_DISPLAY_ITEMS {
                return Err(CompositorError::LimitExceeded(
                    "total display list item count",
                ));
            }
        }
        for rect in &self.damage {
            validate_rect(*rect)?;
        }
        Ok(())
    }

    /// Encode to the deterministic AEGISFR1 little-endian wire format.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        self.validate()?;
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        push_f32(&mut out, self.size.width);
        push_f32(&mut out, self.size.height);
        push_color(&mut out, self.background);
        push_u32(&mut out, self.layers.len() as u32);
        push_u32(&mut out, self.damage.len() as u32);
        for layer in &self.layers {
            push_u32(&mut out, layer.id.0);
            push_rect(&mut out, layer.bounds);
            push_f32(&mut out, layer.offset.x);
            push_f32(&mut out, layer.offset.y);
            push_u32(&mut out, layer.display_list.len() as u32);
            for item in layer.display_list.items() {
                encode_item(&mut out, item);
            }
        }
        for rect in &self.damage {
            push_rect(&mut out, *rect);
        }
        if out.len() > MAX_ENCODED_BYTES {
            return Err(CompositorError::LimitExceeded("encoded frame size"));
        }
        Ok(out)
    }
}

pub fn encode_frame(frame: &CompositorFrame) -> Result<Vec<u8>, FrameError> {
    frame.encode()
}

pub fn decode_frame(bytes: &[u8]) -> Result<CompositorFrame, FrameError> {
    if bytes.len() > MAX_ENCODED_BYTES {
        return Err(CompositorError::LimitExceeded("encoded frame size"));
    }
    let mut cursor = Cursor::new(bytes);
    if cursor.take(8)? != MAGIC {
        return Err(CompositorError::InvalidFrame("bad frame magic"));
    }
    let width = cursor.f32()?;
    let height = cursor.f32()?;
    let background = cursor.color()?;
    let layer_count = cursor.u32()? as usize;
    let damage_count = cursor.u32()? as usize;
    if layer_count > MAX_FRAME_LAYERS {
        return Err(CompositorError::LimitExceeded("frame layer count"));
    }
    if damage_count > MAX_DAMAGE_RECTS {
        return Err(CompositorError::LimitExceeded("damage rectangle count"));
    }
    let mut layers = Vec::with_capacity(layer_count);
    for _ in 0..layer_count {
        let id = LayerId(cursor.u32()?);
        let bounds = cursor.rect()?;
        let offset = Point {
            x: cursor.f32()?,
            y: cursor.f32()?,
        };
        let item_count = cursor.u32()? as usize;
        if item_count > MAX_DISPLAY_ITEMS {
            return Err(CompositorError::LimitExceeded("display list item count"));
        }
        let mut display_list = DisplayList::new();
        for _ in 0..item_count {
            decode_item(&mut cursor, &mut display_list)?;
        }
        layers.push(Layer {
            id,
            bounds,
            offset,
            display_list,
        });
    }
    let mut damage = Vec::with_capacity(damage_count);
    for _ in 0..damage_count {
        damage.push(cursor.rect()?);
    }
    if !cursor.is_empty() {
        return Err(CompositorError::InvalidFrame("trailing frame bytes"));
    }
    let frame = CompositorFrame {
        size: Size { width, height },
        background,
        layers,
        damage,
    };
    frame.validate()?;
    Ok(frame)
}

fn validate_rect(rect: Rect) -> Result<(), FrameError> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width < 0.0
        || rect.height < 0.0
    {
        return Err(CompositorError::InvalidFrame(
            "rectangle values must be finite and non-negative",
        ));
    }
    Ok(())
}

fn encode_item(out: &mut Vec<u8>, item: &DisplayItem) {
    match item {
        DisplayItem::FillRect { rect, color } => {
            out.push(0);
            push_rect(out, *rect);
            push_color(out, *color);
        }
        DisplayItem::Border(border) => {
            out.push(1);
            push_rect(out, border.rect);
            push_radii(out, border.radii);
            for width in border.widths {
                push_f32(out, width);
            }
            for color in border.colors {
                push_color(out, color);
            }
            for style in border.styles {
                out.push(border_style_tag(style));
            }
        }
        DisplayItem::Text(text) => {
            out.push(2);
            push_f32(out, text.origin.x);
            push_f32(out, text.origin.y);
            push_string(out, &text.text);
            out.push(u8::from(text.rtl));
            push_string(out, &text.font_family);
            push_f32(out, text.font_size);
            push_u32(out, u32::from(text.font_weight));
            out.push(u8::from(text.italic));
            push_color(out, text.color);
        }
        DisplayItem::Image {
            rect,
            image_id,
            color,
        } => {
            out.push(3);
            push_rect(out, *rect);
            push_u64(out, *image_id);
            push_color(out, *color);
        }
        DisplayItem::PushClip { rect } => {
            out.push(4);
            push_rect(out, *rect);
        }
        DisplayItem::PopClip => out.push(5),
        DisplayItem::PushTransform { transform } => {
            out.push(6);
            push_f32(out, transform.translate_x);
            push_f32(out, transform.translate_y);
            push_f32(out, transform.scale_x);
            push_f32(out, transform.scale_y);
        }
        DisplayItem::PopTransform => out.push(7),
        DisplayItem::PushOpacity { opacity } => {
            out.push(8);
            push_f32(out, *opacity);
        }
        DisplayItem::PopOpacity => out.push(9),
        DisplayItem::Pattern(pattern) => {
            out.push(10);
            push_pattern(out, pattern);
        }
        DisplayItem::PushMask { layers } => {
            out.push(11);
            push_u32(out, u32::try_from(layers.len()).unwrap_or(u32::MAX));
            for layer in layers {
                push_pattern(out, layer);
            }
        }
        DisplayItem::PopMask => out.push(12),
        DisplayItem::FillRound { shape, color } => {
            out.push(13);
            push_shape(out, shape);
            push_color(out, *color);
        }
        DisplayItem::Shadow(shadow) => {
            out.push(14);
            push_shape(out, &shadow.outline);
            push_shape(out, &shadow.shape);
            push_f32(out, shadow.blur);
            push_color(out, shadow.color);
            out.push(u8::from(shadow.inset));
        }
        DisplayItem::PushRoundClip { shape } => {
            out.push(15);
            push_shape(out, shape);
        }
    }
}

fn decode_item(cursor: &mut Cursor<'_>, out: &mut DisplayList) -> Result<(), FrameError> {
    match cursor.u8()? {
        0 => {
            let rect = cursor.rect()?;
            let color = cursor.color()?;
            out.fill_rect(rect, color);
        }
        1 => {
            let rect = cursor.rect()?;
            let radii = cursor.radii()?;
            let mut widths = [0.0_f32; 4];
            for width in &mut widths {
                *width = cursor.f32()?;
            }
            let mut colors = [Rgba::TRANSPARENT; 4];
            for color in &mut colors {
                *color = cursor.color()?;
            }
            let mut styles = [BorderStyle::None; 4];
            for style in &mut styles {
                *style = decode_border_style(cursor.u8()?)?;
            }
            out.border(PaintBorder {
                rect,
                radii,
                widths,
                colors,
                styles,
            });
        }
        2 => {
            let origin = Point {
                x: cursor.f32()?,
                y: cursor.f32()?,
            };
            let text = cursor.string()?;
            let rtl = cursor.flag("invalid text direction flag")?;
            let font_family = cursor.string()?;
            let font_size = cursor.f32()?;
            let font_weight = cursor.u32()?;
            let font_weight = u16::try_from(font_weight).unwrap_or(u16::MAX);
            let italic = cursor.flag("invalid text italic flag")?;
            let color = cursor.color()?;
            out.text(TextPaint {
                origin,
                text,
                rtl,
                font_family,
                font_size,
                font_weight,
                italic,
                color,
            });
        }
        3 => {
            let rect = cursor.rect()?;
            let image_id = cursor.u64()?;
            let color = cursor.color()?;
            out.image(rect, image_id, color);
        }
        4 => {
            let rect = cursor.rect()?;
            out.push_clip(rect);
        }
        5 => out.pop_clip(),
        6 => {
            let transform = Transform {
                translate_x: cursor.f32()?,
                translate_y: cursor.f32()?,
                scale_x: cursor.f32()?,
                scale_y: cursor.f32()?,
            };
            out.push_transform(transform);
        }
        7 => out.pop_transform(),
        8 => out.push_opacity(cursor.f32()?),
        9 => out.pop_opacity(),
        10 => out.pattern(cursor.pattern()?),
        11 => {
            let count = cursor.u32()? as usize;
            if count > MAX_MASK_LAYERS {
                return Err(CompositorError::LimitExceeded("mask layer count"));
            }
            let layers = (0..count).map(|_| cursor.pattern());
            out.push_mask(layers.collect::<Result<_, _>>()?);
        }
        12 => out.pop_mask(),
        13 => {
            let shape = cursor.shape()?;
            let color = cursor.color()?;
            out.fill_round(shape, color);
        }
        14 => out.shadow(PaintShadow {
            outline: cursor.shape()?,
            shape: cursor.shape()?,
            blur: cursor.f32()?,
            color: cursor.color()?,
            inset: cursor.flag("invalid inset shadow flag")?,
        }),
        15 => out.push_round_clip(cursor.shape()?),
        _ => return Err(CompositorError::InvalidFrame("unknown display item tag")),
    }
    Ok(())
}

fn border_style_tag(style: BorderStyle) -> u8 {
    match style {
        BorderStyle::None => 0,
        BorderStyle::Solid => 1,
        BorderStyle::Dashed => 2,
        BorderStyle::Dotted => 3,
        BorderStyle::Double => 4,
        BorderStyle::Groove => 5,
        BorderStyle::Ridge => 6,
        BorderStyle::Inset => 7,
        BorderStyle::Outset => 8,
    }
}

fn decode_border_style(tag: u8) -> Result<BorderStyle, FrameError> {
    Ok(match tag {
        0 => BorderStyle::None,
        1 => BorderStyle::Solid,
        2 => BorderStyle::Dashed,
        3 => BorderStyle::Dotted,
        4 => BorderStyle::Double,
        5 => BorderStyle::Groove,
        6 => BorderStyle::Ridge,
        7 => BorderStyle::Inset,
        8 => BorderStyle::Outset,
        _ => return Err(CompositorError::InvalidFrame("invalid border style")),
    })
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_color(out: &mut Vec<u8>, color: Rgba) {
    out.extend_from_slice(&[color.r, color.g, color.b, color.a]);
}

fn push_rect(out: &mut Vec<u8>, rect: Rect) {
    push_f32(out, rect.x);
    push_f32(out, rect.y);
    push_f32(out, rect.width);
    push_f32(out, rect.height);
}

fn push_pattern(out: &mut Vec<u8>, pattern: &ImagePattern) {
    push_rect(out, pattern.rect);
    push_rect(out, pattern.tile);
    push_f32(out, pattern.step.width);
    push_f32(out, pattern.step.height);
    match &pattern.source {
        PatternSource::Image(id) => {
            out.push(0);
            push_u64(out, *id);
        }
        PatternSource::Gradient(gradient) => push_gradient(out, gradient),
    }
}

fn push_gradient(out: &mut Vec<u8>, gradient: &Gradient) {
    let (tag, values) = match gradient.shape {
        GradientShape::Linear { from, to } => (1, vec![from.x, from.y, to.x, to.y]),
        GradientShape::Radial { center, radius } => {
            (2, vec![center.x, center.y, radius.width, radius.height])
        }
        GradientShape::Conic { center, turn } => (3, vec![center.x, center.y, turn]),
    };
    out.push(tag);
    for value in values {
        push_f32(out, value);
    }
    out.push(u8::from(gradient.repeating));
    push_u32(out, u32::try_from(gradient.stops.len()).unwrap_or(u32::MAX));
    for (place, color) in &gradient.stops {
        push_f32(out, *place);
        push_color(out, *color);
    }
}

fn push_shape(out: &mut Vec<u8>, shape: &RoundRect) {
    push_rect(out, shape.rect);
    push_radii(out, shape.radii);
}

fn push_radii(out: &mut Vec<u8>, radii: [Size; 4]) {
    for radius in radii {
        push_f32(out, radius.width);
        push_f32(out, radius.height);
    }
}

fn push_string(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    push_u32(out, length);
    out.extend_from_slice(bytes);
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn is_empty(&self) -> bool {
        self.position == self.bytes.len()
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], FrameError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(CompositorError::InvalidFrame("frame offset overflow"))?;
        if end > self.bytes.len() {
            return Err(CompositorError::InvalidFrame("truncated frame"));
        }
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, FrameError> {
        Ok(self.take(1)?[0])
    }

    /// A boolean; `error` describes any other value.
    fn flag(&mut self, error: &'static str) -> Result<bool, FrameError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CompositorError::InvalidFrame(error)),
        }
    }

    fn u32(&mut self) -> Result<u32, FrameError> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| CompositorError::InvalidFrame("invalid u32"))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, FrameError> {
        let bytes: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| CompositorError::InvalidFrame("invalid u64"))?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn f32(&mut self) -> Result<f32, FrameError> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| CompositorError::InvalidFrame("invalid f32"))?;
        Ok(f32::from_le_bytes(bytes))
    }

    fn color(&mut self) -> Result<Rgba, FrameError> {
        let bytes = self.take(4)?;
        Ok(Rgba::new(bytes[0], bytes[1], bytes[2], bytes[3]))
    }

    fn rect(&mut self) -> Result<Rect, FrameError> {
        Ok(Rect::new(
            self.f32()?,
            self.f32()?,
            self.f32()?,
            self.f32()?,
        ))
    }

    fn pattern(&mut self) -> Result<ImagePattern, FrameError> {
        Ok(ImagePattern {
            rect: self.rect()?,
            tile: self.rect()?,
            step: Size {
                width: self.f32()?,
                height: self.f32()?,
            },
            source: match self.u8()? {
                0 => PatternSource::Image(self.u64()?),
                tag => PatternSource::Gradient(Arc::new(self.gradient(tag)?)),
            },
        })
    }

    fn point(&mut self) -> Result<Point, FrameError> {
        Ok(Point {
            x: self.f32()?,
            y: self.f32()?,
        })
    }

    fn size(&mut self) -> Result<Size, FrameError> {
        Ok(Size {
            width: self.f32()?,
            height: self.f32()?,
        })
    }

    fn radii(&mut self) -> Result<[Size; 4], FrameError> {
        Ok([self.size()?, self.size()?, self.size()?, self.size()?])
    }

    fn shape(&mut self) -> Result<RoundRect, FrameError> {
        Ok(RoundRect {
            rect: self.rect()?,
            radii: self.radii()?,
        })
    }

    fn gradient(&mut self, tag: u8) -> Result<Gradient, FrameError> {
        let shape = match tag {
            1 => GradientShape::Linear {
                from: self.point()?,
                to: self.point()?,
            },
            2 => GradientShape::Radial {
                center: self.point()?,
                radius: self.size()?,
            },
            3 => GradientShape::Conic {
                center: self.point()?,
                turn: self.f32()?,
            },
            _ => return Err(CompositorError::InvalidFrame("unknown pattern tag")),
        };
        let repeating = self.flag("invalid gradient flag")?;
        let count = self.u32()? as usize;
        if count > MAX_GRADIENT_STOPS {
            return Err(CompositorError::LimitExceeded("gradient color count"));
        }
        let stops = (0..count).map(|_| Ok((self.f32()?, self.color()?)));
        Ok(Gradient {
            shape,
            repeating,
            stops: stops.collect::<Result<_, FrameError>>()?,
        })
    }

    fn string(&mut self) -> Result<String, FrameError> {
        let length = self.u32()? as usize;
        if length > MAX_TEXT_BYTES {
            return Err(CompositorError::LimitExceeded("encoded string length"));
        }
        let bytes = self.take(length)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| CompositorError::InvalidFrame("invalid UTF-8 string"))
    }
}
