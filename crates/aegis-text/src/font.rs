use std::sync::LazyLock;

use ttf_parser::{Face, GlyphId};

/// Tab stops are not modelled; a tab is as wide as eight spaces.
const TAB_SPACES: f32 = 8.0;

/// The bundled families, one per supported CSS generic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    /// Arimo, metric-compatible with Arial.
    SansSerif,
    /// Tinos, metric-compatible with Times New Roman.
    Serif,
    /// Cousine, metric-compatible with Courier New.
    Monospace,
}

impl FontFamily {
    /// Pick the first known family of a CSS `font-family` list. Unknown names
    /// are skipped; a list without any known name yields the serif default.
    #[must_use]
    pub fn resolve<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Self {
        names
            .into_iter()
            .find_map(|name| Self::from_name(name.as_ref()))
            .unwrap_or(Self::Serif)
    }

    /// Map a generic keyword or a common font name to a bundled family.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "sans-serif" | "system-ui" | "ui-sans-serif" | "ui-rounded" | "-apple-system"
            | "blinkmacsystemfont" | "arimo" | "arial" | "helvetica" | "helvetica neue"
            | "liberation sans" | "segoe ui" | "roboto" | "verdana" | "tahoma" | "geneva" => {
                Self::SansSerif
            }
            "serif" | "ui-serif" | "tinos" | "times" | "times new roman" | "liberation serif"
            | "georgia" => Self::Serif,
            "monospace" | "ui-monospace" | "cousine" | "courier" | "courier new"
            | "liberation mono" | "consolas" | "menlo" | "monaco" => Self::Monospace,
            _ => return None,
        })
    }

    /// The CSS generic keyword, accepted by [`FontFamily::from_name`].
    #[must_use]
    pub const fn css_name(self) -> &'static str {
        match self {
            Self::SansSerif => "sans-serif",
            Self::Serif => "serif",
            Self::Monospace => "monospace",
        }
    }
}

/// Vertical metrics in pixels. All values are positive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
}

/// One bundled font: a family with a weight and slant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Typeface {
    family: FontFamily,
    bold: bool,
    italic: bool,
}

impl Typeface {
    /// Select the closest bundled font. Only weights 400 and 700 exist, so
    /// weights above 500 are bold, as CSS font matching prescribes.
    #[must_use]
    pub const fn new(family: FontFamily, weight: u16, italic: bool) -> Self {
        Self {
            family,
            bold: weight > 500,
            italic,
        }
    }

    #[must_use]
    pub const fn family(self) -> FontFamily {
        self.family
    }

    #[must_use]
    pub fn metrics(self, font_size: f32) -> FontMetrics {
        let font = self.font();
        let scale = font_size * font.em_scale;
        FontMetrics {
            ascent: f32::from(font.face.ascender()) * scale,
            descent: -f32::from(font.face.descender()) * scale,
            line_gap: f32::from(font.face.line_gap()) * scale,
        }
    }

    /// Horizontal advance of one character. Control and format characters,
    /// including line breaks, take no space.
    #[must_use]
    pub fn advance(self, ch: char, font_size: f32) -> f32 {
        if ch == '\t' {
            return self.advance(' ', font_size) * TAB_SPACES;
        }
        let font = self.font();
        if let Some(units) = font.ascii_advances.get(ch as usize) {
            return f32::from(*units) * font.em_scale * font_size;
        }
        self.glyph(ch).map_or(0.0, |(font, glyph)| {
            f32::from(font.advance_units(glyph)) * font.em_scale * font_size
        })
    }

    #[must_use]
    pub fn text_width(self, text: &str, font_size: f32) -> f32 {
        text.chars().map(|ch| self.advance(ch, font_size)).sum()
    }

    /// The font and glyph that draw `ch`, or `None` for characters that are
    /// never drawn. Falls back to the sans-serif family, then to the
    /// missing-glyph box.
    pub(crate) fn glyph(self, ch: char) -> Option<(&'static LoadedFont, GlyphId)> {
        if is_invisible(ch) {
            return None;
        }
        let fallback = Self {
            family: FontFamily::SansSerif,
            ..self
        };
        let found = [self, fallback].into_iter().find_map(|typeface| {
            let font = typeface.font();
            Some((font, font.face.glyph_index(ch)?))
        });
        Some(found.unwrap_or((self.font(), GlyphId(0))))
    }

    fn font(self) -> &'static LoadedFont {
        let family = match self.family {
            FontFamily::SansSerif => 0,
            FontFamily::Serif => 4,
            FontFamily::Monospace => 8,
        };
        &FONTS[family + usize::from(self.bold) + 2 * usize::from(self.italic)]
    }
}

pub(crate) struct LoadedFont {
    pub(crate) face: Face<'static>,
    /// Ems per font design unit.
    pub(crate) em_scale: f32,
    /// Advances of ASCII characters, which dominate text measurement.
    ascii_advances: [u16; 128],
}

impl LoadedFont {
    fn load(data: &'static [u8]) -> Self {
        let face = Face::parse(data, 0).expect("bundled fonts are valid");
        let mut font = Self {
            em_scale: 1.0 / f32::from(face.units_per_em()),
            face,
            ascii_advances: [0; 128],
        };
        for code in b' '..=b'~' {
            let glyph = font.face.glyph_index(char::from(code)).unwrap_or_default();
            font.ascii_advances[usize::from(code)] = font.advance_units(glyph);
        }
        font
    }

    fn advance_units(&self, glyph: GlyphId) -> u16 {
        self.face.glyph_hor_advance(glyph).unwrap_or(0)
    }
}

/// Ordered by family, then slant, then weight; see [`Typeface::font`].
static FONTS: LazyLock<[LoadedFont; 12]> = LazyLock::new(|| {
    [
        LoadedFont::load(include_bytes!("../fonts/Arimo-Regular.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Arimo-Bold.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Arimo-Italic.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Arimo-BoldItalic.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Tinos-Regular.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Tinos-Bold.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Tinos-Italic.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Tinos-BoldItalic.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Cousine-Regular.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Cousine-Bold.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Cousine-Italic.ttf")),
        LoadedFont::load(include_bytes!("../fonts/Cousine-BoldItalic.ttf")),
    ]
});

/// Control and format characters that must not show up as a missing glyph.
fn is_invisible(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{ad}' // soft hyphen
                | '\u{200b}'..='\u{200f}' // zero-width characters and directional marks
                | '\u{2028}'..='\u{202e}' // separators and directional overrides
                | '\u{2060}'..='\u{206f}' // word joiner and directional isolates
                | '\u{fe00}'..='\u{fe0f}' // variation selectors
                | '\u{feff}' // byte order mark
                | '\u{e0100}'..='\u{e01ef}' // more variation selectors
        )
}
