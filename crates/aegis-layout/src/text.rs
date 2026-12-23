use aegis_style::{ComputedStyle, LineHeight};

/// Metrics for a measured text run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    pub line_height: f32,
    /// Ascent and descent of the font itself, without the leading that
    /// `line_height` adds. The background of an inline element covers them.
    pub content_ascent: f32,
    pub content_descent: f32,
}

impl TextMetrics {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            width: 0.0,
            ascent: 0.0,
            descent: 0.0,
            line_height: 0.0,
            content_ascent: 0.0,
            content_descent: 0.0,
        }
    }
}

/// Text measurement abstraction. Layout owns line breaking and box geometry;
/// a shaper may use a bundled font, a system font with an explicit privacy
/// policy, or a deterministic test implementation.
pub trait TextShaper {
    fn measure(&self, text: &str, style: &ComputedStyle) -> TextMetrics;
}

/// Deterministic M3 shaper using approximate advances. It is intentionally
/// independent of installed system fonts so rendering and layout tests are
/// reproducible on every target.
#[derive(Clone, Copy, Debug, Default)]
pub struct SimpleTextShaper;

impl SimpleTextShaper {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub fn char_advance(ch: char, font_size: f32) -> f32 {
        if ch == '\n' {
            0.0
        } else if ch == '\t' {
            font_size * 2.4
        } else if ch.is_ascii() {
            font_size * 0.6
        } else {
            font_size
        }
    }

    #[must_use]
    pub fn line_height(style: &ComputedStyle) -> f32 {
        let font_size = style.font_size.max(0.0);
        let normal = font_size * 1.2;
        let specified = match style.line_height {
            LineHeight::Normal => normal,
            LineHeight::Number(number) => font_size * number.max(0.0),
            LineHeight::Px(px) => px.max(0.0),
        };
        specified.max(font_size).max(0.0)
    }
}

impl TextShaper for SimpleTextShaper {
    fn measure(&self, text: &str, style: &ComputedStyle) -> TextMetrics {
        let font_size = style.font_size.max(0.0);
        let width = text
            .chars()
            .map(|ch| Self::char_advance(ch, font_size))
            .sum();
        TextMetrics {
            width,
            ascent: font_size * 0.8,
            descent: font_size * 0.2,
            line_height: Self::line_height(style),
            content_ascent: font_size * 0.8,
            content_descent: font_size * 0.2,
        }
    }
}
