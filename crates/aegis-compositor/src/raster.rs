use std::collections::HashMap;

use aegis_core::Rect;
use aegis_text::{FontFamily, Glyph, GlyphMask, Typeface};

use crate::display_list::{
    BorderStyle, DisplayItem, ImagePattern, PaintBorder, TextPaint, Transform, union_rect,
};
use crate::{CompositorError, CompositorFrame, ImageBitmap, ImageStore, Rgba};

/// Maximum width or height accepted by the software rasterizer.
pub const MAX_RASTER_DIMENSION: u32 = 8192;
const MAX_RASTER_PIXELS: u64 = 64 * 1024 * 1024;
/// Pixels of an opacity group painted at once. Groups nest, so this bounds the
/// memory they take together.
const MAX_GROUP_PIXELS: u32 = 1024 * 1024;

/// A straight-alpha RGBA8 image produced by the software rasterizer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterImage {
    width: u32,
    height: u32,
    pixels: Vec<Rgba>,
}

impl RasterImage {
    /// Undo [`Self::to_rgba8`]. Returns `None` if the size does not fit.
    #[must_use]
    pub fn from_rgba8(width: u32, height: u32, bytes: &[u8]) -> Option<Self> {
        let pixels = u64::from(width) * u64::from(height);
        if pixels.checked_mul(4) != Some(bytes.len() as u64) {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels: bytes
                .as_chunks()
                .0
                .iter()
                .map(|&[r, g, b, a]| Rgba::new(r, g, b, a))
                .collect(),
        })
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn pixels(&self) -> &[Rgba] {
        &self.pixels
    }

    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<Rgba> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.pixels
            .get(y as usize * self.width as usize + x as usize)
            .copied()
    }

    /// Exchange some of the pixels. Returns `false` if they do not fit.
    #[must_use]
    pub fn replace(&mut self, part: &RasterPart) -> bool {
        let (width, height) = (part.image.width, part.image.height);
        let fits = |start: u32, length: u32, all: u32| {
            start.checked_add(length).is_some_and(|end| end <= all)
        };
        if width == 0 || !fits(part.left, width, self.width) || !fits(part.top, height, self.height)
        {
            return false;
        }
        let (left, width) = (part.left as usize, width as usize);
        let rows = self.pixels.chunks_exact_mut(self.width as usize);
        let new_rows = part.image.pixels.chunks_exact(width);
        for (row, new) in rows.skip(part.top as usize).zip(new_rows) {
            row[left..left + width].copy_from_slice(new);
        }
        true
    }

    /// Return a tightly packed RGBA8 buffer suitable for a window surface.
    #[must_use]
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in &self.pixels {
            out.extend_from_slice(&[pixel.r, pixel.g, pixel.b, pixel.a]);
        }
        out
    }
}

/// Some of the pixels of a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterPart {
    /// The place of `image` in the picture.
    pub left: u32,
    pub top: u32,
    pub image: RasterImage,
}

#[derive(Clone, Debug, Default)]
pub struct SoftwareRasterizer {
    /// Optional fixed background; `None` uses the frame background.
    pub background: Option<Rgba>,
}

impl SoftwareRasterizer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_background(background: Rgba) -> Self {
        Self {
            background: Some(background),
        }
    }

    /// Rasterize a frame without image pixels; images show as placeholders.
    pub fn rasterize(&self, frame: &CompositorFrame) -> Result<RasterImage, CompositorError> {
        self.rasterize_with_images(frame, &ImageStore::new())
    }

    pub fn rasterize_with_images(
        &self,
        frame: &CompositorFrame,
        images: &ImageStore,
    ) -> Result<RasterImage, CompositorError> {
        let area = Rect::new(0.0, 0.0, frame.size.width, frame.size.height);
        Ok(self.rasterize_part(frame, images, area)?.image)
    }

    /// Rasterize only the pixels that `area` touches.
    pub fn rasterize_part(
        &self,
        frame: &CompositorFrame,
        images: &ImageStore,
        area: Rect,
    ) -> Result<RasterPart, CompositorError> {
        frame.validate()?;
        let viewport = Rect::new(0.0, 0.0, frame.size.width, frame.size.height);
        let area = intersect(viewport, area);
        let (left, top) = (area.x.floor() as u32, area.y.floor() as u32);
        let width = (area.right().ceil() as u32).saturating_sub(left);
        let height = (area.bottom().ceil() as u32).saturating_sub(top);
        if area.is_empty() || width == 0 || height == 0 {
            return Err(CompositorError::InvalidFrame("empty raster target"));
        }
        if width > MAX_RASTER_DIMENSION || height > MAX_RASTER_DIMENSION {
            return Err(CompositorError::LimitExceeded("raster dimensions"));
        }
        if u64::from(width) * u64::from(height) > MAX_RASTER_PIXELS {
            return Err(CompositorError::LimitExceeded("raster pixel count"));
        }
        let background = self.background.unwrap_or(frame.background);
        let mut image = RasterImage {
            width,
            height,
            pixels: vec![background; width as usize * height as usize],
        };
        let to_image = Transform::translation(-(left as f32), -(top as f32));
        let mut glyphs = GlyphCache::default();
        for layer in &frame.layers {
            let offset = Transform::translation(layer.offset.x, layer.offset.y);
            let clip = intersect(viewport, layer.bounds);
            let mut state = PaintState {
                transform: to_image.then(offset),
                clips: vec![to_image.apply_rect(clip)],
            };
            if state.clips[0].is_empty() {
                continue;
            }
            paint_items(
                &mut image,
                &mut state,
                &mut glyphs,
                images,
                layer.display_list.items(),
            );
        }
        Ok(RasterPart { left, top, image })
    }
}

struct PaintState {
    transform: Transform,
    clips: Vec<Rect>,
}

fn paint_items(
    image: &mut RasterImage,
    state: &mut PaintState,
    glyphs: &mut GlyphCache,
    images: &ImageStore,
    items: &[DisplayItem],
) {
    let mut transforms = Vec::new();
    let mut index = 0;
    while let Some(item) = items.get(index) {
        index += 1;
        match item {
            DisplayItem::FillRect { rect, color } => {
                let rect = state.transform.apply_rect(*rect);
                fill_rect(image, state.clips.last().copied(), rect, *color);
            }
            DisplayItem::Border(border) => paint_border(image, state, border),
            DisplayItem::Text(text) => paint_text(image, state, glyphs, text),
            DisplayItem::Image {
                rect,
                image_id,
                color,
            } => {
                let rect = state.transform.apply_rect(*rect);
                if let Some(bitmap) = images.get(image_id) {
                    draw_bitmap(image, state.clips.last().copied(), rect, bitmap);
                    continue;
                }
                if color.is_transparent() {
                    continue;
                }
                fill_rect(image, state.clips.last().copied(), rect, *color);
                let outline = Rect::new(rect.x, rect.y, rect.width, 1.0);
                fill_rect(image, state.clips.last().copied(), outline, Rgba::BLACK);
            }
            DisplayItem::PushClip { rect } => {
                let rect = state.transform.apply_rect(*rect);
                let clip = state
                    .clips
                    .last()
                    .copied()
                    .map_or(rect, |current| intersect(current, rect));
                state.clips.push(clip);
            }
            DisplayItem::PopClip => {
                if state.clips.len() > 1 {
                    state.clips.pop();
                }
            }
            DisplayItem::PushTransform { transform } => {
                transforms.push(state.transform);
                state.transform = state.transform.then(*transform);
            }
            DisplayItem::PopTransform => {
                if let Some(previous) = transforms.pop() {
                    state.transform = previous;
                }
            }
            DisplayItem::PushOpacity { opacity } => {
                let group = &items[index..index + group_len(&items[index..])];
                index += group.len();
                paint_group(image, state, glyphs, images, group, *opacity, &[]);
            }
            DisplayItem::PushMask { layers } => {
                let group = &items[index..index + group_len(&items[index..])];
                index += group.len();
                paint_group(image, state, glyphs, images, group, 1.0, layers);
            }
            DisplayItem::Pattern(pattern) => {
                visit_pattern(image, state, images, pattern, |pixel, color| {
                    *pixel = color.over_with_coverage(*pixel, 1.0);
                });
            }
            DisplayItem::PopOpacity | DisplayItem::PopMask => {}
        }
    }
}

/// Number of items before the one that ends the current group.
fn group_len(items: &[DisplayItem]) -> usize {
    let mut depth = 0_usize;
    items
        .iter()
        .position(|item| {
            match item {
                DisplayItem::PushOpacity { .. } | DisplayItem::PushMask { .. } => depth += 1,
                DisplayItem::PopOpacity | DisplayItem::PopMask if depth == 0 => return true,
                DisplayItem::PopOpacity | DisplayItem::PopMask => depth -= 1,
                _ => {}
            }
            false
        })
        .unwrap_or(items.len())
}

/// Paint items on transparent ground and blend the result with `opacity`. Only
/// parts where one of `masks` is opaque remain, unless there are none. A large
/// group is painted in several strips to save memory.
fn paint_group(
    image: &mut RasterImage,
    state: &PaintState,
    glyphs: &mut GlyphCache,
    images: &ImageStore,
    items: &[DisplayItem],
    opacity: f32,
    masks: &[ImagePattern],
) {
    let Some(&clip) = state.clips.last() else {
        return;
    };
    let Some(area) = painted_area(items, state.transform, clip) else {
        return;
    };
    let left = area.x.floor().max(0.0) as u32;
    let right = area.right().ceil().min(image.width as f32) as u32;
    let mut top = area.y.floor().max(0.0) as u32;
    let bottom = area.bottom().ceil().min(image.height as f32) as u32;
    if opacity <= 0.0 || left >= right {
        return;
    }
    let width = right - left;
    let strip_height = (MAX_GROUP_PIXELS / width).max(1);
    while top < bottom {
        let height = strip_height.min(bottom - top);
        let mut group = RasterImage {
            width,
            height,
            pixels: vec![Rgba::TRANSPARENT; width as usize * height as usize],
        };
        let to_group = Transform::translation(-(left as f32), -(top as f32));
        let strip = Rect::new(0.0, 0.0, width as f32, height as f32);
        let mut group_state = PaintState {
            transform: to_group.then(state.transform),
            clips: vec![intersect(to_group.apply_rect(clip), strip)],
        };
        paint_items(&mut group, &mut group_state, glyphs, images, items);
        if !masks.is_empty() {
            group_state.clips = vec![strip];
            apply_masks(&mut group, &group_state, images, masks);
        }
        for (y, row) in (top..).zip(group.pixels.chunks_exact(width as usize)) {
            for (x, &color) in (left..).zip(row) {
                blend_pixel(image, x as i32, y as i32, color, opacity);
            }
        }
        top += height;
    }
}

/// The part of the image that items can change.
fn painted_area(items: &[DisplayItem], transform: Transform, clip: Rect) -> Option<Rect> {
    let mut area = None;
    visit_items(items, transform, clip, |item, transform, clip| {
        let rect =
            match item {
                DisplayItem::FillRect { rect, .. }
                | DisplayItem::Border(PaintBorder { rect, .. }) => *rect,
                // The edges are snapped to whole pixels.
                DisplayItem::Image { rect, .. }
                | DisplayItem::Pattern(ImagePattern { rect, .. }) => outset(*rect, 1.0),
                DisplayItem::Text(text) => outset(text.bounds(), text.font_size),
                _ => return,
            };
        union_rect(&mut area, intersect(transform.apply_rect(rect), clip));
    });
    area
}

/// Identifiers of the images that are inside of a frame, at least with a part of them,
/// and where that is. Other items can cover them.
#[must_use]
pub fn visible_images(frame: &CompositorFrame) -> HashMap<u64, Rect> {
    let mut images = HashMap::new();
    let viewport = Rect::new(0.0, 0.0, frame.size.width, frame.size.height);
    for layer in &frame.layers {
        let transform = Transform::translation(layer.offset.x, layer.offset.y);
        let clip = intersect(viewport, layer.bounds);
        let items = layer.display_list.items();
        visit_items(items, transform, clip, |item, transform, clip| {
            let mut add = |rect: Rect, image| {
                // The edges are snapped to whole pixels.
                let rect = intersect(outset(transform.apply_rect(rect), 1.0), clip);
                if !rect.is_empty() {
                    let mut area = images.get(&image).copied();
                    union_rect(&mut area, rect);
                    images.extend(area.map(|area| (image, area)));
                }
            };
            match item {
                DisplayItem::Image { rect, image_id, .. } => add(*rect, *image_id),
                DisplayItem::Pattern(pattern) => add(pattern.rect, pattern.image_id),
                DisplayItem::PushMask { layers } => {
                    for layer in layers {
                        add(layer.rect, layer.image_id);
                    }
                }
                _ => {}
            }
        });
    }
    images
}

/// Call `visit` for all items with the transform and the clip that apply to them.
fn visit_items(
    items: &[DisplayItem],
    mut transform: Transform,
    mut clip: Rect,
    mut visit: impl FnMut(&DisplayItem, Transform, Rect),
) {
    let mut transforms = Vec::new();
    let mut clips = Vec::new();
    for item in items {
        match item {
            DisplayItem::PushClip { rect } => {
                clips.push(clip);
                clip = intersect(clip, transform.apply_rect(*rect));
            }
            DisplayItem::PopClip => clip = clips.pop().unwrap_or(clip),
            DisplayItem::PushTransform { transform: inner } => {
                transforms.push(transform);
                transform = transform.then(*inner);
            }
            DisplayItem::PopTransform => transform = transforms.pop().unwrap_or(transform),
            _ => visit(item, transform, clip),
        }
    }
}

fn outset(rect: Rect, by: f32) -> Rect {
    Rect::new(
        rect.x - by,
        rect.y - by,
        rect.width + 2.0 * by,
        rect.height + 2.0 * by,
    )
}

/// Draw a bitmap with its edges snapped to whole pixels, so that images shown at
/// their natural size are not blurred by a fractional position.
fn draw_bitmap(image: &mut RasterImage, clip: Option<Rect>, rect: Rect, bitmap: &ImageBitmap) {
    let Some(clip) = clip else {
        return;
    };
    let left = rect.x.round() as i64;
    let top = rect.y.round() as i64;
    let width = (rect.right().round() as i64).saturating_sub(left);
    let height = (rect.bottom().round() as i64).saturating_sub(top);
    if width <= 0 || height <= 0 {
        return;
    }
    let scaled = bitmap.scaled(width as usize, height as usize);
    let columns = left.max(clip.x.round() as i64).max(0)
        ..(left.saturating_add(width))
            .min(clip.right().round() as i64)
            .min(i64::from(image.width));
    let rows = top.max(clip.y.round() as i64).max(0)
        ..(top.saturating_add(height))
            .min(clip.bottom().round() as i64)
            .min(i64::from(image.height));
    for y in rows {
        for x in columns.clone() {
            let color = scaled.pixel((x - left) as usize, (y - top) as usize);
            blend_pixel(image, x as i32, y as i32, color, 1.0);
        }
    }
}

/// Copies of an image along one axis, snapped to whole pixels.
struct PatternAxis {
    first: f32,
    /// Length of a copy before it was rounded to `pixels`.
    length: f32,
    pixels: usize,
    step: f32,
}

impl PatternAxis {
    fn new(start: f32, length: f32, step: f32) -> Self {
        Self {
            first: start.round(),
            length,
            pixels: length.round().max(1.0) as usize,
            step,
        }
    }

    /// The pixel of a copy that is shown at `position`.
    fn source(&self, position: i64) -> Option<usize> {
        let offset = position as f32 + 0.5 - self.first;
        if self.step <= 0.0 {
            let is_inside = offset >= 0.0 && offset < self.pixels as f32;
            return is_inside.then_some(offset as usize);
        }
        let offset = offset.rem_euclid(self.step);
        // Rounding leaves gaps that are narrower than a pixel.
        if offset >= self.length && self.step - self.length >= 0.5 {
            return None;
        }
        let pixel = offset * self.pixels as f32 / self.length;
        Some((pixel as usize).min(self.pixels - 1))
    }
}

/// Call `visit` with every pixel that a pattern covers and the color there.
fn visit_pattern(
    image: &mut RasterImage,
    state: &PaintState,
    images: &ImageStore,
    pattern: &ImagePattern,
    mut visit: impl FnMut(&mut Rgba, Rgba),
) {
    let (Some(&clip), Some(bitmap)) = (state.clips.last(), images.get(&pattern.image_id)) else {
        return;
    };
    let rect = intersect(state.transform.apply_rect(pattern.rect), clip);
    let tile = state.transform.apply_rect(pattern.tile);
    if rect.is_empty() || tile.is_empty() {
        return;
    }
    let step_x = pattern.step.width * state.transform.scale_x.abs();
    let step_y = pattern.step.height * state.transform.scale_y.abs();
    let columns = PatternAxis::new(tile.x, tile.width, step_x);
    let rows = PatternAxis::new(tile.y, tile.height, step_y);
    let scaled = bitmap.scaled(columns.pixels, rows.pixels);

    let left = rect.x.round().max(0.0) as i64;
    let right = (rect.right().round() as i64).min(i64::from(image.width));
    let top = rect.y.round().max(0.0) as i64;
    let bottom = (rect.bottom().round() as i64).min(i64::from(image.height));
    let sources: Vec<(usize, usize)> = (left..right)
        .filter_map(|x| Some((x as usize, columns.source(x)?)))
        .collect();
    for y in top..bottom {
        let Some(source_y) = rows.source(y) else {
            continue;
        };
        let row = y as usize * image.width as usize;
        for &(x, source_x) in &sources {
            visit(&mut image.pixels[row + x], scaled.pixel(source_x, source_y));
        }
    }
}

/// Make an image transparent except where one of `masks` is opaque.
fn apply_masks(
    image: &mut RasterImage,
    state: &PaintState,
    images: &ImageStore,
    masks: &[ImagePattern],
) {
    let mut coverage = RasterImage {
        width: image.width,
        height: image.height,
        pixels: vec![Rgba::TRANSPARENT; image.pixels.len()],
    };
    for mask in masks {
        visit_pattern(&mut coverage, state, images, mask, |pixel, color| {
            let uncovered = u16::from(255 - pixel.a) * u16::from(255 - color.a);
            pixel.a = 255 - (uncovered / 255) as u8;
        });
    }
    for (pixel, mask) in image.pixels.iter_mut().zip(&coverage.pixels) {
        pixel.a = ((u16::from(pixel.a) * u16::from(mask.a) + 127) / 255) as u8;
    }
}

fn paint_border(image: &mut RasterImage, state: &PaintState, border: &PaintBorder) {
    let clip = state.clips.last().copied();
    let rect = border.rect;
    let widths = border.widths;
    // Draw each side as an axis-aligned rectangle in local coordinates, then
    // transform it. Corners are painted by both adjacent sides; for a
    // prototype this is visually correct for opaque borders and avoids
    // trapezoid clipping.
    let sides = [
        Rect::new(rect.x, rect.y, rect.width, widths[0]),
        Rect::new(rect.right() - widths[1], rect.y, widths[1], rect.height),
        Rect::new(rect.x, rect.bottom() - widths[2], rect.width, widths[2]),
        Rect::new(rect.x, rect.y, widths[3], rect.height),
    ];
    for index in 0..4 {
        let style = border.styles[index];
        if style == BorderStyle::None || widths[index] <= 0.0 {
            continue;
        }
        let color = border.colors[index];
        let side = state.transform.apply_rect(sides[index]);
        match style {
            BorderStyle::Dashed | BorderStyle::Dotted => {
                paint_dashed_side(
                    image,
                    clip,
                    side,
                    color,
                    style == BorderStyle::Dotted,
                    index,
                );
            }
            BorderStyle::Double => {
                let third = widths[index] / 3.0;
                if third <= 0.0 {
                    continue;
                }
                let mut first = sides[index];
                let mut second = sides[index];
                match index {
                    0 => {
                        first.height = third;
                        second.y += widths[index] - third;
                        second.height = third;
                    }
                    2 => {
                        first.height = third;
                        second.y += widths[index] - third;
                        second.height = third;
                    }
                    1 => {
                        first.width = third;
                        second.x += widths[index] - third;
                        second.width = third;
                    }
                    _ => {
                        first.width = third;
                        second.x += widths[index] - third;
                        second.width = third;
                    }
                }
                fill_rect(image, clip, state.transform.apply_rect(first), color);
                fill_rect(image, clip, state.transform.apply_rect(second), color);
            }
            BorderStyle::Groove | BorderStyle::Ridge | BorderStyle::Inset | BorderStyle::Outset => {
                let dark = Rgba::new(
                    color.r.saturating_sub(40),
                    color.g.saturating_sub(40),
                    color.b.saturating_sub(40),
                    color.a,
                );
                let light = Rgba::new(
                    color.r.saturating_add(40),
                    color.g.saturating_add(40),
                    color.b.saturating_add(40),
                    color.a,
                );
                let (near, far) = if matches!(style, BorderStyle::Groove | BorderStyle::Inset) {
                    (dark, light)
                } else {
                    (light, dark)
                };
                let half = widths[index] / 2.0;
                let mut a = sides[index];
                let mut b = sides[index];
                match index {
                    0 | 2 => {
                        a.height = half;
                        b.y += half;
                        b.height = widths[index] - half;
                    }
                    _ => {
                        a.width = half;
                        b.x += half;
                        b.width = widths[index] - half;
                    }
                }
                fill_rect(image, clip, state.transform.apply_rect(a), near);
                fill_rect(image, clip, state.transform.apply_rect(b), far);
            }
            _ => fill_rect(image, clip, side, color),
        }
    }
}

fn paint_dashed_side(
    image: &mut RasterImage,
    clip: Option<Rect>,
    side: Rect,
    color: Rgba,
    dotted: bool,
    index: usize,
) {
    let horizontal = index == 0 || index == 2;
    let length = if horizontal { side.width } else { side.height };
    let thickness = if horizontal { side.height } else { side.width };
    if length <= 0.0 || thickness <= 0.0 {
        return;
    }
    let dash = if dotted {
        (thickness * 1.5).max(1.0)
    } else {
        (thickness * 3.0).max(2.0)
    };
    let gap = if dotted {
        (thickness * 1.5).max(1.0)
    } else {
        (thickness * 2.0).max(2.0)
    };
    let step = dash + gap;
    let mut offset = 0.0;
    while offset < length {
        let part_len = dash.min(length - offset);
        let part = if horizontal {
            Rect::new(side.x + offset, side.y, part_len, thickness)
        } else {
            Rect::new(side.x, side.y + offset, thickness, part_len)
        };
        fill_rect(image, clip, part, color);
        offset += step;
    }
}

fn paint_text(
    image: &mut RasterImage,
    state: &PaintState,
    glyphs: &mut GlyphCache,
    text: &TextPaint,
) {
    let Some(&clip) = state.clips.last() else {
        return;
    };
    let size_x = text.font_size * state.transform.scale_x.abs();
    let size_y = text.font_size * state.transform.scale_y.abs();
    let typeface = Typeface::new(
        FontFamily::resolve([&text.font_family]),
        text.font_weight,
        text.italic,
    );
    let origin = state.transform.apply_point(text.origin);
    // Whole-pixel baselines keep horizontal strokes sharp.
    let baseline = origin.y.round();
    // No glyph reaches further than two ems from its origin, apart from Arabic
    // ligatures of whole phrases, which are up to ten ems wide.
    if baseline + 2.0 * size_y < clip.y || baseline - 2.0 * size_y > clip.bottom() {
        return;
    }
    let mut pen_x = origin.x;
    for shaped in typeface.shape(&text.text, size_x, text.rtl) {
        let x = pen_x + shaped.offset_x;
        if let Some(glyph) = shaped.glyph
            && x + 10.0 * size_x >= clip.x
            && x - 2.0 * size_x <= clip.right()
        {
            let column = x.floor();
            let key = GlyphKey {
                glyph,
                size_x: size_x.to_bits(),
                size_y: size_y.to_bits(),
                subpixel: ((x - column) * SUBPIXEL_STEPS) as u8,
            };
            if let Some(mask) = glyphs.get(key) {
                draw_mask(
                    image,
                    clip,
                    mask,
                    column as i32,
                    (baseline - shaped.rise * size_y).round() as i32,
                    text.color,
                );
            }
        }
        pen_x += shaped.advance;
    }
}

fn draw_mask(
    image: &mut RasterImage,
    clip: Rect,
    mask: &GlyphMask,
    pen_x: i32,
    baseline: i32,
    color: Rgba,
) {
    // A clip edge inside a pixel keeps the pixel if it covers its center.
    let columns = clip.x.round() as i32..clip.right().round() as i32;
    let rows = clip.y.round() as i32..clip.bottom().round() as i32;
    for (y, row) in (baseline + mask.top..).zip(mask.coverage.chunks_exact(mask.width)) {
        if !rows.contains(&y) {
            continue;
        }
        for (x, &coverage) in (pen_x + mask.left..).zip(row) {
            if coverage > 0 && columns.contains(&x) {
                blend_pixel(image, x, y, color, f32::from(coverage) / 255.0);
            }
        }
    }
}

/// Horizontal glyph positions are quantized to this many steps per pixel.
const SUBPIXEL_STEPS: f32 = 4.0;
/// Glyph masks kept during one rasterization, in bytes.
const MAX_GLYPH_CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    glyph: Glyph,
    size_x: u32,
    size_y: u32,
    subpixel: u8,
}

/// Masks of glyphs drawn so far; text repeats few distinct ones.
#[derive(Default)]
struct GlyphCache {
    masks: HashMap<GlyphKey, Option<GlyphMask>>,
    bytes: usize,
}

impl GlyphCache {
    fn get(&mut self, key: GlyphKey) -> Option<&GlyphMask> {
        if !self.masks.contains_key(&key) {
            let mask = key.glyph.rasterize(
                f32::from_bits(key.size_x),
                f32::from_bits(key.size_y),
                f32::from(key.subpixel) / SUBPIXEL_STEPS,
            );
            let bytes = size_of::<GlyphKey>()
                + size_of::<Option<GlyphMask>>()
                + mask.as_ref().map_or(0, |mask| mask.coverage.len());
            if self.bytes + bytes > MAX_GLYPH_CACHE_BYTES {
                self.masks.clear();
                self.bytes = 0;
            }
            self.bytes += bytes;
            self.masks.insert(key, mask);
        }
        self.masks.get(&key)?.as_ref()
    }
}

fn fill_rect(image: &mut RasterImage, clip: Option<Rect>, rect: Rect, color: Rgba) {
    let Some(clip) = clip else {
        return;
    };
    if color.a == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let rect = intersect(rect, clip);
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let x0 = rect.x.floor().max(0.0) as i32;
    let y0 = rect.y.floor().max(0.0) as i32;
    let x1 = rect.right().ceil().min(image.width as f32) as i32;
    let y1 = rect.bottom().ceil().min(image.height as f32) as i32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for py in y0..y1 {
        for px in x0..x1 {
            let pixel = Rect::new(px as f32, py as f32, 1.0, 1.0);
            let overlap = intersect(pixel, rect);
            let coverage = overlap.width * overlap.height;
            if coverage > 0.0 {
                blend_pixel(image, px, py, color, coverage);
            }
        }
    }
}

fn blend_pixel(image: &mut RasterImage, x: i32, y: i32, color: Rgba, coverage: f32) {
    if x < 0 || y < 0 || x >= image.width as i32 || y >= image.height as i32 {
        return;
    }
    let index = y as usize * image.width as usize + x as usize;
    let backdrop = image.pixels[index];
    image.pixels[index] = color.over_with_coverage(backdrop, coverage);
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}
