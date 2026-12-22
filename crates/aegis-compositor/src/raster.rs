use aegis_core::Rect;

use crate::display_list::{BorderStyle, DisplayItem, PaintBorder, TextPaint, Transform};
use crate::{CompositorError, CompositorFrame, Rgba};

/// Maximum width or height accepted by the software rasterizer.
pub const MAX_RASTER_DIMENSION: u32 = 8192;
const MAX_RASTER_PIXELS: u64 = 64 * 1024 * 1024;

/// A straight-alpha RGBA8 image produced by the software rasterizer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterImage {
    width: u32,
    height: u32,
    pixels: Vec<Rgba>,
}

impl RasterImage {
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

    pub fn rasterize(&self, frame: &CompositorFrame) -> Result<RasterImage, CompositorError> {
        frame.validate()?;
        let width = frame.size.width.ceil() as u32;
        let height = frame.size.height.ceil() as u32;
        if width == 0 || height == 0 {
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
        let viewport = Rect::new(0.0, 0.0, frame.size.width, frame.size.height);
        for layer in &frame.layers {
            let mut state = PaintState {
                transform: Transform::translation(layer.offset.x, layer.offset.y),
                clips: vec![intersect(viewport, layer.bounds)],
            };
            if state.clips[0].is_empty() {
                continue;
            }
            paint_items(&mut image, &mut state, layer.display_list.items());
        }
        Ok(image)
    }
}

struct PaintState {
    transform: Transform,
    clips: Vec<Rect>,
}

fn paint_items(image: &mut RasterImage, state: &mut PaintState, items: &[DisplayItem]) {
    let mut transforms = Vec::new();
    for item in items {
        match item {
            DisplayItem::FillRect { rect, color } => {
                let rect = state.transform.apply_rect(*rect);
                fill_rect(image, state.clips.last().copied(), rect, *color);
            }
            DisplayItem::Border(border) => paint_border(image, state, border),
            DisplayItem::Text(text) => paint_text(image, state, text),
            DisplayItem::Image { rect, color, .. } => {
                let rect = state.transform.apply_rect(*rect);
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
        }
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

fn paint_text(image: &mut RasterImage, state: &PaintState, text: &TextPaint) {
    let clip = state.clips.last().copied();
    let scale_x = state.transform.scale_x.abs();
    let scale_y = state.transform.scale_y.abs();
    let font_size = text.font_size * scale_y;
    if font_size <= 0.0 || text.text.is_empty() {
        return;
    }
    let origin = state.transform.apply_point(text.origin);
    let advance = font_size * 0.6 * (scale_x / scale_y.max(f32::EPSILON)).max(0.01);
    let cell_height = font_size * 0.75;
    let top = origin.y - font_size * 0.75;
    let bold = text.font_weight >= 600;
    let mut pen_x = origin.x;
    for ch in text.text.chars() {
        if ch == '\n' {
            continue;
        }
        let width = if ch.is_ascii() {
            advance
        } else {
            font_size * (scale_x / scale_y.max(f32::EPSILON)).max(0.01)
        };
        if ch != ' ' {
            draw_glyph(
                image,
                clip,
                ch,
                pen_x,
                top,
                width,
                cell_height,
                text.color,
                bold,
                text.italic,
            );
        }
        pen_x += width;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    image: &mut RasterImage,
    clip: Option<Rect>,
    ch: char,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: Rgba,
    bold: bool,
    italic: bool,
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let rows = glyph(ch);
    let Some(clip) = clip else {
        return;
    };
    let x0 = x.floor().max(clip.x.floor()).max(0.0) as i32;
    let y0 = y.floor().max(clip.y.floor()).max(0.0) as i32;
    let x1 = ((x + width).ceil().min(clip.right()).min(image.width as f32)) as i32;
    let y1 = ((y + height)
        .ceil()
        .min(clip.bottom())
        .min(image.height as f32)) as i32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for py in y0..y1 {
        for px in x0..x1 {
            let local_x = (px as f32 + 0.5 - x) / width;
            let local_y = (py as f32 + 0.5 - y) / height;
            let italic_shift = if italic { local_y * 0.12 } else { 0.0 };
            let local_x = local_x - italic_shift;
            if !(0.0..1.0).contains(&local_x) {
                continue;
            }
            let column = (local_x * 5.0).floor() as usize;
            let row = (local_y * 7.0).floor() as usize;
            if column >= 5 || row >= 7 {
                continue;
            }
            if rows[row] & (1 << (4 - column)) != 0 {
                blend_pixel(image, px, py, color, 1.0);
                if bold {
                    blend_pixel(image, px + 1, py, color, 0.75);
                }
            }
        }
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

/// A compact, deterministic 5x7 bitmap font for printable ASCII. Lowercase
/// letters share uppercase shapes; non-ASCII characters use a hollow box.
/// This keeps M3 self-contained and avoids system font discovery.
fn glyph(ch: char) -> [u8; 7] {
    let ch = ch.to_ascii_uppercase();
    match ch {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01111, 0b10000, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10011, 0b10101, 0b10101, 0b10101, 0b11001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        '!' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
        '"' => [0b01010, 0b01010, 0, 0, 0, 0, 0],
        '#' => [
            0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010,
        ],
        '$' => [
            0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100,
        ],
        '%' => [0b11001, 0b11010, 0b00100, 0b01000, 0b10110, 0b00110, 0],
        '&' => [
            0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101,
        ],
        '\'' => [0b00100, 0b00100, 0, 0, 0, 0, 0],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '*' => [0b00000, 0b00100, 0b10101, 0b01110, 0b10101, 0b00100, 0],
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        ',' => [0, 0, 0, 0, 0b00100, 0b00100, 0b01000],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 0b00110, 0b00110],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        ':' => [0, 0b00110, 0b00110, 0, 0b00110, 0b00110, 0],
        ';' => [0, 0b00110, 0b00110, 0, 0b00110, 0b00110, 0b01000],
        '<' => [
            0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010,
        ],
        '=' => [0, 0, 0b11111, 0, 0b11111, 0, 0],
        '>' => [
            0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000,
        ],
        '?' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100],
        '@' => [
            0b01110, 0b10001, 0b10111, 0b10101, 0b10111, 0b10000, 0b01111,
        ],
        '[' => [
            0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
        ],
        '\\' => [
            0b10000, 0b01000, 0b01000, 0b00100, 0b00010, 0b00010, 0b00001,
        ],
        ']' => [
            0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
        ],
        '^' => [0b00100, 0b01010, 0b10001, 0, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 0b11111],
        '`' => [0b01000, 0b00100, 0, 0, 0, 0, 0],
        '{' => [
            0b00010, 0b00100, 0b00100, 0b01000, 0b00100, 0b00100, 0b00010,
        ],
        '|' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        '}' => [
            0b01000, 0b00100, 0b00100, 0b00010, 0b00100, 0b00100, 0b01000,
        ],
        '~' => [0, 0b01001, 0b10110, 0, 0, 0, 0],
        _ => [
            0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111,
        ],
    }
}
