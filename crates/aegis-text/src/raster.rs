use ab_glyph_rasterizer::{Point, Rasterizer, point};
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};

use crate::Typeface;

/// Largest font size, in pixels per em, that is drawn. Bounds the memory that
/// a single glyph can claim.
pub const MAX_GLYPH_SIZE: f32 = 2048.0;

/// How much synthetic bold widens strokes, in ems.
const SYNTHETIC_BOLD: f32 = 1.0 / 24.0;

/// Anti-aliased coverage of one glyph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphMask {
    /// Offset of the left column from the pen position.
    pub left: i32,
    /// Offset of the top row from the baseline; negative is above it.
    pub top: i32,
    pub width: usize,
    pub height: usize,
    /// Row-major coverage, `width * height` values.
    pub coverage: Vec<u8>,
}

impl Typeface {
    /// Rasterize `ch` with `size_x` by `size_y` pixels per em, shifted right by
    /// `offset_x` pixels. Returns `None` when there is nothing to draw, which
    /// includes sizes that are not positive or exceed [`MAX_GLYPH_SIZE`].
    #[must_use]
    pub fn rasterize(self, ch: char, size_x: f32, size_y: f32, offset_x: f32) -> Option<GlyphMask> {
        let drawable = |size: f32| size > 0.0 && size <= MAX_GLYPH_SIZE;
        if !drawable(size_x) || !drawable(size_y) || !(0.0..=1.0).contains(&offset_x) {
            return None;
        }
        let (font, glyph) = self.glyph(ch)?;
        let mut outline = Outline {
            scale_x: size_x * font.em_scale,
            scale_y: size_y * font.em_scale,
            offset_x,
            curves: Vec::new(),
            start: point(0.0, 0.0),
            current: point(0.0, 0.0),
        };
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        font.font
            .outline_glyphs()
            .get(glyph)?
            .draw(settings, &mut outline)
            .ok()?;
        if self.needs_synthetic_bold(font) {
            outline.widen(size_x * SYNTHETIC_BOLD);
        }
        outline.fill()
    }
}

enum Curve {
    Line([Point; 2]),
    Quad([Point; 3]),
    Cubic([Point; 4]),
}

impl Curve {
    fn shifted(&self, x: f32) -> Self {
        let by = point(x, 0.0);
        match self {
            Self::Line(points) => Self::Line(points.map(|p| p + by)),
            Self::Quad(points) => Self::Quad(points.map(|p| p + by)),
            Self::Cubic(points) => Self::Cubic(points.map(|p| p + by)),
        }
    }

    fn points(&self) -> &[Point] {
        match self {
            Self::Line(points) => points,
            Self::Quad(points) => points,
            Self::Cubic(points) => points,
        }
    }
}

/// Collects an outline in pixels, with y pointing down from the baseline.
struct Outline {
    scale_x: f32,
    scale_y: f32,
    offset_x: f32,
    curves: Vec<Curve>,
    start: Point,
    current: Point,
}

impl Outline {
    fn to_pixels(&self, x: f32, y: f32) -> Point {
        point(x * self.scale_x + self.offset_x, -y * self.scale_y)
    }

    /// Add a copy that is shifted to the right. Where both overlap, `fill`
    /// limits the coverage.
    fn widen(&mut self, by: f32) {
        let copy: Vec<Curve> = self.curves.iter().map(|curve| curve.shifted(by)).collect();
        self.curves.extend(copy);
    }

    fn fill(&self) -> Option<GlyphMask> {
        let mut points = self.curves.iter().flat_map(Curve::points);
        let first = *points.next()?;
        let (min, max) = points.fold((first, first), |(min, max), p| {
            (
                point(min.x.min(p.x), min.y.min(p.y)),
                point(max.x.max(p.x), max.y.max(p.y)),
            )
        });
        let origin = point(min.x.floor(), min.y.floor());
        // One spare column and row keep points on the far edge in bounds.
        let width = (max.x - origin.x).ceil() as usize + 1;
        let height = (max.y - origin.y).ceil() as usize + 1;

        let mut rasterizer = Rasterizer::new(width, height);
        for curve in &self.curves {
            match curve {
                Curve::Line([a, b]) => rasterizer.draw_line(*a - origin, *b - origin),
                Curve::Quad([a, b, c]) => {
                    rasterizer.draw_quad(*a - origin, *b - origin, *c - origin);
                }
                Curve::Cubic([a, b, c, d]) => {
                    rasterizer.draw_cubic(*a - origin, *b - origin, *c - origin, *d - origin);
                }
            }
        }
        let mut coverage = vec![0; width * height];
        rasterizer.for_each_pixel(|index, alpha| {
            // Overlapping contours can sum to more than full coverage.
            coverage[index] = (alpha.min(1.0) * 255.0).round() as u8;
        });
        Some(GlyphMask {
            left: origin.x as i32,
            top: origin.y as i32,
            width,
            height,
            coverage,
        })
    }
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.to_pixels(x, y);
        self.current = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let end = self.to_pixels(x, y);
        self.curves.push(Curve::Line([self.current, end]));
        self.current = end;
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let control = self.to_pixels(x1, y1);
        let end = self.to_pixels(x, y);
        self.curves.push(Curve::Quad([self.current, control, end]));
        self.current = end;
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let first = self.to_pixels(x1, y1);
        let second = self.to_pixels(x2, y2);
        let end = self.to_pixels(x, y);
        self.curves
            .push(Curve::Cubic([self.current, first, second, end]));
        self.current = end;
    }

    fn close(&mut self) {
        self.curves.push(Curve::Line([self.current, self.start]));
        self.current = self.start;
    }
}
