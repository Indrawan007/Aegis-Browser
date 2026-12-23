use aegis_layout::{TextMetrics, TextShaper};
use aegis_style::{ComputedStyle, FontStyle, LineHeight};
use aegis_text::{FontFamily, Typeface};

/// Measures text with the bundled fonts that the rasterizer draws.
#[derive(Clone, Copy, Debug, Default)]
pub struct FontShaper;

impl TextShaper for FontShaper {
    fn measure(&self, text: &str, style: &ComputedStyle) -> TextMetrics {
        let font_size = style.font_size.max(0.0);
        let typeface = typeface(style);
        let font = typeface.metrics(font_size);
        let content = font.ascent + font.descent;
        let line_height = match style.line_height {
            LineHeight::Normal => content + font.line_gap,
            LineHeight::Number(number) => font_size * number.max(0.0),
            LineHeight::Px(px) => px.max(0.0),
        };
        // CSS half-leading: center the glyphs within the line height.
        let half_leading = (line_height - content) / 2.0;
        TextMetrics {
            width: typeface.text_width(text, font_size),
            ascent: font.ascent + half_leading,
            descent: font.descent + half_leading,
            line_height,
            content_ascent: font.ascent,
            content_descent: font.descent,
        }
    }
}

pub(crate) fn typeface(style: &ComputedStyle) -> Typeface {
    Typeface::new(
        FontFamily::resolve(&style.font_family),
        style.font_weight,
        is_italic(style),
    )
}

pub(crate) fn is_italic(style: &ComputedStyle) -> bool {
    matches!(style.font_style, FontStyle::Italic | FontStyle::Oblique)
}
