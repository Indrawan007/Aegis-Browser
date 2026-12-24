use std::sync::Arc;

use aegis_core::{Point, Rect, Size};
use aegis_text::{FontFamily, Typeface};

use crate::shadow::REACH;
use crate::{CompositorError, Gradient, Rgba, RoundRect};

/// Upper bound on paint commands in a single display list.
pub const MAX_DISPLAY_ITEMS: usize = 1_000_000;
/// Deepest accepted nesting of opacity groups and masks together.
pub const MAX_OPACITY_GROUPS: usize = 64;
/// Most images of a single mask.
pub const MAX_MASK_LAYERS: usize = 64;
/// Deepest nesting of clips and of transforms.
const MAX_NESTING: usize = 2048;
const MAX_TEXT_BYTES: usize = 1 << 20;

/// An axis-aligned translation and scale transform.
///
/// M3 only needs transforms that preserve axis alignment; rotations and
/// arbitrary matrices are deliberately left for a later compositor milestone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translate_x: 0.0,
        translate_y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
    };

    #[must_use]
    pub const fn translation(x: f32, y: f32) -> Self {
        Self {
            translate_x: x,
            translate_y: y,
            scale_x: 1.0,
            scale_y: 1.0,
        }
    }

    #[must_use]
    pub const fn scale(x: f32, y: f32) -> Self {
        Self {
            translate_x: 0.0,
            translate_y: 0.0,
            scale_x: x,
            scale_y: y,
        }
    }

    #[must_use]
    pub fn is_identity(self) -> bool {
        self.translate_x == 0.0
            && self.translate_y == 0.0
            && self.scale_x == 1.0
            && self.scale_y == 1.0
    }

    #[must_use]
    pub fn is_finite(self) -> bool {
        self.translate_x.is_finite()
            && self.translate_y.is_finite()
            && self.scale_x.is_finite()
            && self.scale_y.is_finite()
    }

    #[must_use]
    pub fn apply_point(self, point: Point) -> Point {
        Point {
            x: point.x * self.scale_x + self.translate_x,
            y: point.y * self.scale_y + self.translate_y,
        }
    }

    /// Apply this transform to an axis-aligned rectangle, normalizing the
    /// result when a scale is negative.
    #[must_use]
    pub fn apply_rect(self, rect: Rect) -> Rect {
        let a = self.apply_point(Point {
            x: rect.x,
            y: rect.y,
        });
        let b = self.apply_point(Point {
            x: rect.right(),
            y: rect.bottom(),
        });
        Rect::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (b.x - a.x).abs(),
            (b.y - a.y).abs(),
        )
    }

    /// Compose `inner` (applied first) with `self` (applied second).
    #[must_use]
    pub fn then(self, inner: Self) -> Self {
        Self {
            translate_x: inner.translate_x * self.scale_x + self.translate_x,
            translate_y: inner.translate_y * self.scale_y + self.translate_y,
            scale_x: inner.scale_x * self.scale_x,
            scale_y: inner.scale_y * self.scale_y,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

/// A border command with per-side widths, colors, and styles in
/// top/right/bottom/left order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintBorder {
    pub rect: Rect,
    /// The outer radii of the corners, like those of a [`RoundRect`].
    pub radii: [Size; 4],
    pub widths: [f32; 4],
    pub colors: [Rgba; 4],
    pub styles: [BorderStyle; 4],
}

/// The shadow of a box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintShadow {
    /// The box. Its shadow never shows inside of it or, if `inset`, only there.
    pub outline: RoundRect,
    /// The shadow before it is blurred. An inset shadow covers everything else.
    pub shape: RoundRect,
    /// Standard deviation of the blur.
    pub blur: f32,
    pub color: Rgba,
    pub inset: bool,
}

impl PaintShadow {
    /// The area that the shadow can change.
    pub(crate) fn bounds(&self) -> Rect {
        if self.inset {
            return self.outline.rect;
        }
        let reach = self.blur * REACH;
        let Rect {
            x,
            y,
            width,
            height,
        } = self.shape.rect;
        if width <= 0.0 || height <= 0.0 {
            return Rect::new(x, y, 0.0, 0.0);
        }
        Rect::new(
            x - reach,
            y - reach,
            width + 2.0 * reach,
            height + 2.0 * reach,
        )
    }
}

/// A text run of one direction. `origin` is the left end of its baseline in the
/// current coordinate space.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPaint {
    pub origin: Point,
    pub text: String,
    /// Whether the first character is on the right.
    pub rtl: bool,
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    pub color: Rgba,
}

impl TextPaint {
    /// The area between the ascent and descent of the font. Single glyphs can
    /// reach a little further.
    pub(crate) fn bounds(&self) -> Rect {
        let typeface = Typeface::new(
            FontFamily::resolve([&self.font_family]),
            self.font_weight,
            self.italic,
        );
        let metrics = typeface.metrics(self.font_size);
        Rect::new(
            self.origin.x,
            self.origin.y - metrics.ascent,
            typeface.text_width(&self.text, self.font_size),
            metrics.ascent + metrics.descent,
        )
    }
}

/// What a pattern consists of.
#[derive(Clone, Debug, PartialEq)]
pub enum PatternSource {
    /// Nothing shows if there is no image with this identifier.
    Image(u64),
    Gradient(Arc<Gradient>),
}

/// An area covered with copies of an image, like a CSS background.
#[derive(Clone, Debug, PartialEq)]
pub struct ImagePattern {
    /// The area to cover.
    pub rect: Rect,
    /// Where one copy is. It can lie outside the area.
    pub tile: Rect,
    /// Distance between the starts of neighboring copies in each direction, or
    /// zero if there is only one copy.
    pub step: Size,
    pub source: PatternSource,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DisplayItem {
    FillRect {
        rect: Rect,
        color: Rgba,
    },
    FillRound {
        shape: RoundRect,
        color: Rgba,
    },
    Border(PaintBorder),
    Shadow(PaintShadow),
    Text(TextPaint),
    /// An image stretched to `rect`. The pixels are looked up by `image_id` in
    /// the [`crate::ImageStore`] passed to the rasterizer. An image that is not
    /// there, because it is loading or broken, shows as a box filled with `color`,
    /// or as nothing if that is transparent.
    Image {
        rect: Rect,
        image_id: u64,
        color: Rgba,
    },
    Pattern(ImagePattern),
    PushClip {
        rect: Rect,
    },
    /// Like `PushClip`, and ends with `PopClip` as well.
    PushRoundClip {
        shape: RoundRect,
    },
    PopClip,
    PushTransform {
        transform: Transform,
    },
    PopTransform,
    /// Paint the items up to the matching `PopOpacity` together, then blend the
    /// result with `opacity`, which is between 0 and 1.
    PushOpacity {
        opacity: f32,
    },
    PopOpacity,
    /// Paint the items up to the matching `PopMask` together, then keep them only
    /// where one of the images is opaque.
    PushMask {
        layers: Vec<ImagePattern>,
    },
    PopMask,
}

/// An ordered, pointer-free paint command list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayList {
    items: Vec<DisplayItem>,
}

impl DisplayList {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn items(&self) -> &[DisplayItem] {
        &self.items
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Rgba) {
        if !color.is_transparent() {
            self.items.push(DisplayItem::FillRect { rect, color });
        }
    }

    pub fn fill_round(&mut self, shape: RoundRect, color: Rgba) {
        if !shape.is_rounded() {
            self.fill_rect(shape.rect, color);
        } else if !color.is_transparent() {
            self.items.push(DisplayItem::FillRound { shape, color });
        }
    }

    pub fn shadow(&mut self, shadow: PaintShadow) {
        if !shadow.color.is_transparent() {
            self.items.push(DisplayItem::Shadow(shadow));
        }
    }

    pub fn border(&mut self, border: PaintBorder) {
        self.items.push(DisplayItem::Border(border));
    }

    pub fn text(&mut self, text: TextPaint) {
        if !text.text.is_empty() {
            self.items.push(DisplayItem::Text(text));
        }
    }

    pub fn image(&mut self, rect: Rect, image_id: u64, color: Rgba) {
        self.items.push(DisplayItem::Image {
            rect,
            image_id,
            color,
        });
    }

    pub fn pattern(&mut self, pattern: ImagePattern) {
        self.items.push(DisplayItem::Pattern(pattern));
    }

    pub fn push_clip(&mut self, rect: Rect) {
        self.items.push(DisplayItem::PushClip { rect });
    }

    pub fn push_round_clip(&mut self, shape: RoundRect) {
        if shape.is_rounded() {
            self.items.push(DisplayItem::PushRoundClip { shape });
        } else {
            self.push_clip(shape.rect);
        }
    }

    pub fn pop_clip(&mut self) {
        self.items.push(DisplayItem::PopClip);
    }

    pub fn push_transform(&mut self, transform: Transform) {
        self.items.push(DisplayItem::PushTransform { transform });
    }

    pub fn pop_transform(&mut self) {
        self.items.push(DisplayItem::PopTransform);
    }

    pub fn push_opacity(&mut self, opacity: f32) {
        self.items.push(DisplayItem::PushOpacity { opacity });
    }

    pub fn pop_opacity(&mut self) {
        self.items.push(DisplayItem::PopOpacity);
    }

    pub fn push_mask(&mut self, layers: Vec<ImagePattern>) {
        self.items.push(DisplayItem::PushMask { layers });
    }

    pub fn pop_mask(&mut self) {
        self.items.push(DisplayItem::PopMask);
    }

    /// Check bounds, finite values, and balanced clip/transform/opacity stacks.
    pub fn validate(&self) -> Result<(), CompositorError> {
        if self.items.len() > MAX_DISPLAY_ITEMS {
            return Err(CompositorError::LimitExceeded("display list item count"));
        }
        let mut clip_depth = 0_usize;
        let mut transform_depth = 0_usize;
        // Clip and transform depth at the start of each open group, and whether
        // it is a mask.
        let mut groups: Vec<(usize, usize, bool)> = Vec::new();
        for item in &self.items {
            match item {
                DisplayItem::FillRect { rect, .. } | DisplayItem::Image { rect, .. } => {
                    validate_rect(*rect)?;
                }
                DisplayItem::FillRound { shape, .. } => validate_shape(shape)?,
                DisplayItem::Shadow(shadow) => {
                    validate_shape(&shadow.outline)?;
                    validate_shape(&shadow.shape)?;
                    if !shadow.blur.is_finite() || shadow.blur < 0.0 {
                        return Err(CompositorError::InvalidFrame(
                            "shadow blur must be finite and non-negative",
                        ));
                    }
                }
                DisplayItem::Border(border) => {
                    validate_shape(&RoundRect {
                        rect: border.rect,
                        radii: border.radii,
                    })?;
                    for width in border.widths {
                        if !width.is_finite() || width < 0.0 {
                            return Err(CompositorError::InvalidFrame(
                                "border width must be finite and non-negative",
                            ));
                        }
                    }
                }
                DisplayItem::Text(text) => {
                    if text.text.len() > MAX_TEXT_BYTES {
                        return Err(CompositorError::LimitExceeded("text run length"));
                    }
                    if !text.origin.x.is_finite()
                        || !text.origin.y.is_finite()
                        || !text.font_size.is_finite()
                        || text.font_size < 0.0
                    {
                        return Err(CompositorError::InvalidFrame(
                            "text origin/font size must be finite",
                        ));
                    }
                }
                DisplayItem::PushClip { .. } | DisplayItem::PushRoundClip { .. } => {
                    match item {
                        DisplayItem::PushRoundClip { shape } => validate_shape(shape)?,
                        DisplayItem::PushClip { rect } => validate_rect(*rect)?,
                        _ => {}
                    }
                    clip_depth += 1;
                    if clip_depth > MAX_NESTING {
                        return Err(CompositorError::LimitExceeded("clip nesting"));
                    }
                }
                DisplayItem::PopClip => {
                    if clip_depth == groups.last().map_or(0, |group| group.0) {
                        return Err(CompositorError::InvalidFrame(
                            "unbalanced PopClip in display list",
                        ));
                    }
                    clip_depth -= 1;
                }
                DisplayItem::PushTransform { transform } => {
                    if !transform.is_finite() {
                        return Err(CompositorError::InvalidFrame(
                            "transform values must be finite",
                        ));
                    }
                    transform_depth += 1;
                    if transform_depth > MAX_NESTING {
                        return Err(CompositorError::LimitExceeded("transform nesting"));
                    }
                }
                DisplayItem::PopTransform => {
                    if transform_depth == groups.last().map_or(0, |group| group.1) {
                        return Err(CompositorError::InvalidFrame(
                            "unbalanced PopTransform in display list",
                        ));
                    }
                    transform_depth -= 1;
                }
                DisplayItem::PushOpacity { opacity } => {
                    if !(0.0..=1.0).contains(opacity) {
                        return Err(CompositorError::InvalidFrame(
                            "opacity must be between 0 and 1",
                        ));
                    }
                    groups.push((clip_depth, transform_depth, false));
                    if groups.len() > MAX_OPACITY_GROUPS {
                        return Err(CompositorError::LimitExceeded("opacity nesting"));
                    }
                }
                DisplayItem::PopOpacity => {
                    if groups.pop() != Some((clip_depth, transform_depth, false)) {
                        return Err(CompositorError::InvalidFrame(
                            "unbalanced PopOpacity in display list",
                        ));
                    }
                }
                DisplayItem::Pattern(pattern) => validate_pattern(pattern)?,
                DisplayItem::PushMask { layers } => {
                    if layers.len() > MAX_MASK_LAYERS {
                        return Err(CompositorError::LimitExceeded("mask layer count"));
                    }
                    layers.iter().try_for_each(validate_pattern)?;
                    groups.push((clip_depth, transform_depth, true));
                    if groups.len() > MAX_OPACITY_GROUPS {
                        return Err(CompositorError::LimitExceeded("mask nesting"));
                    }
                }
                DisplayItem::PopMask => {
                    if groups.pop() != Some((clip_depth, transform_depth, true)) {
                        return Err(CompositorError::InvalidFrame(
                            "unbalanced PopMask in display list",
                        ));
                    }
                }
            }
        }
        if clip_depth != 0 || transform_depth != 0 || !groups.is_empty() {
            return Err(CompositorError::InvalidFrame(
                "unbalanced clip/transform/opacity stack",
            ));
        }
        Ok(())
    }

    /// Approximate painted bounds in the display list's own coordinate space.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let mut bounds: Option<Rect> = None;
        let mut transform = Transform::IDENTITY;
        let mut stack = Vec::new();
        for item in &self.items {
            match item {
                DisplayItem::FillRect { rect, .. }
                | DisplayItem::Image { rect, .. }
                | DisplayItem::FillRound {
                    shape: RoundRect { rect, .. },
                    ..
                }
                | DisplayItem::Pattern(ImagePattern { rect, .. })
                | DisplayItem::Border(PaintBorder { rect, .. }) => {
                    union_rect(&mut bounds, transform.apply_rect(*rect));
                }
                DisplayItem::Text(text) => {
                    union_rect(&mut bounds, transform.apply_rect(text.bounds()));
                }
                DisplayItem::Shadow(shadow) => {
                    union_rect(&mut bounds, transform.apply_rect(shadow.bounds()));
                }
                DisplayItem::PushClip { rect }
                | DisplayItem::PushRoundClip {
                    shape: RoundRect { rect, .. },
                } => {
                    union_rect(&mut bounds, transform.apply_rect(*rect));
                }
                DisplayItem::PushTransform { transform: inner } => {
                    stack.push(transform);
                    transform = transform.then(*inner);
                }
                DisplayItem::PopTransform => {
                    if let Some(previous) = stack.pop() {
                        transform = previous;
                    }
                }
                DisplayItem::PopClip
                | DisplayItem::PushOpacity { .. }
                | DisplayItem::PopOpacity
                | DisplayItem::PushMask { .. }
                | DisplayItem::PopMask => {}
            }
        }
        bounds
    }
}

fn validate_rect(rect: Rect) -> Result<(), CompositorError> {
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

fn validate_shape(shape: &RoundRect) -> Result<(), CompositorError> {
    validate_rect(shape.rect)?;
    let is_valid = |side: f32| side.is_finite() && side >= 0.0;
    if shape
        .radii
        .iter()
        .all(|radius| is_valid(radius.width) && is_valid(radius.height))
    {
        Ok(())
    } else {
        Err(CompositorError::InvalidFrame(
            "corner radii must be finite and non-negative",
        ))
    }
}

fn validate_pattern(pattern: &ImagePattern) -> Result<(), CompositorError> {
    validate_rect(pattern.rect)?;
    validate_rect(pattern.tile)?;
    if let PatternSource::Gradient(gradient) = &pattern.source {
        gradient.validate()?;
    }
    let ImagePattern { tile, step, .. } = pattern;
    for (step, size) in [(step.width, tile.width), (step.height, tile.height)] {
        if !step.is_finite() || size <= 0.0 || (step != 0.0 && step < size) {
            return Err(CompositorError::InvalidFrame(
                "image copies must not be empty or overlap",
            ));
        }
    }
    Ok(())
}

pub(crate) fn union_rect(bounds: &mut Option<Rect>, rect: Rect) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    *bounds = Some(match *bounds {
        None => rect,
        Some(current) => {
            let x = current.x.min(rect.x);
            let y = current.y.min(rect.y);
            let right = current.right().max(rect.right());
            let bottom = current.bottom().max(rect.bottom());
            Rect::new(x, y, right - x, bottom - y)
        }
    });
}
