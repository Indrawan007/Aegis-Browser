use std::sync::LazyLock;

use skrifa::charmap::Charmap;
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::GlyphMetrics;
use skrifa::{FontRef, GlyphId, MetadataProvider};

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
    /// Distance from the baseline down to the top of an underline.
    pub underline_offset: f32,
    /// Distance from the baseline up to the top of a strikeout line.
    pub strikeout_offset: f32,
    /// Thickness of underlines and strikeout lines.
    pub decoration_thickness: f32,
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

    pub(crate) const fn is_bold(self) -> bool {
        self.bold
    }

    #[must_use]
    pub fn metrics(self, font_size: f32) -> FontMetrics {
        let em = FONTS[self.font()].em_metrics;
        FontMetrics {
            ascent: em.ascent * font_size,
            descent: em.descent * font_size,
            line_gap: em.line_gap * font_size,
            underline_offset: em.underline_offset * font_size,
            strikeout_offset: em.strikeout_offset * font_size,
            decoration_thickness: em.decoration_thickness * font_size,
        }
    }

    /// Horizontal advance of one character by itself. Control and format characters,
    /// including line breaks, take no space.
    #[must_use]
    pub fn advance(self, ch: char, font_size: f32) -> f32 {
        if ch == '\t' {
            return self.advance(' ', font_size) * TAB_SPACES;
        }
        let font = &FONTS[self.font()];
        if let Some(units) = font.ascii_advances.get(ch as usize) {
            return units * font.em_scale * font_size;
        }
        self.glyph(ch).map_or(0.0, |glyph| {
            let font = glyph.font();
            font.advance_units(glyph.id) * font.em_scale * font_size
        })
    }

    /// The glyph that draws `ch` by itself, or `None` for characters that are
    /// never drawn. Falls back to the sans-serif family, the Arabic font, the
    /// Chinese and Japanese font, the emoji font, and finally the missing-glyph
    /// box.
    #[must_use]
    pub fn glyph(self, ch: char) -> Option<Glyph> {
        if is_invisible(ch) {
            return None;
        }
        let fallback = Self {
            family: FontFamily::SansSerif,
            ..self
        };
        let arabic = ARABIC + usize::from(self.bold);
        let glyph = [self.font(), fallback.font(), arabic, CJK, EMOJI]
            .into_iter()
            .find_map(|font| Some(Glyph::new(font, FONTS[font].charmap.map(ch)?)))
            .unwrap_or(Glyph::new(self.font(), GlyphId::NOTDEF));
        Some(Glyph {
            // The font for Chinese has no bold variant.
            synthetic_bold: self.bold && glyph.font == CJK,
            ..glyph
        })
    }

    /// Position in [`FONTS`].
    fn font(self) -> usize {
        let family = match self.family {
            FontFamily::SansSerif => 0,
            FontFamily::Serif => 4,
            FontFamily::Monospace => 8,
        };
        family + usize::from(self.bold) + 2 * usize::from(self.italic)
    }
}

/// A glyph of one of the bundled fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Glyph {
    /// Position in [`FONTS`].
    font: usize,
    pub(crate) id: GlyphId,
    pub(crate) synthetic_bold: bool,
}

impl Glyph {
    pub(crate) const fn new(font: usize, id: GlyphId) -> Self {
        Self {
            font,
            id,
            synthetic_bold: false,
        }
    }

    pub(crate) fn font(self) -> &'static LoadedFont {
        &FONTS[self.font]
    }
}

pub(crate) struct LoadedFont {
    pub(crate) font: FontRef<'static>,
    charmap: Charmap<'static>,
    /// Unscaled metrics, in font design units.
    glyph_metrics: GlyphMetrics<'static>,
    /// Vertical metrics for a font size of one pixel.
    em_metrics: FontMetrics,
    /// Ems per font design unit.
    pub(crate) em_scale: f32,
    /// Advances of ASCII characters, which dominate text measurement.
    ascii_advances: [f32; 128],
}

impl LoadedFont {
    fn load(data: &'static [u8]) -> Self {
        let font = FontRef::new(data).expect("bundled fonts are valid");
        let metrics = font.metrics(Size::unscaled(), LocationRef::default());
        let em_scale = 1.0 / f32::from(metrics.units_per_em);
        let (underline_offset, decoration_thickness) =
            metrics.underline.map_or((0.1, 0.05), |line| {
                (-line.offset * em_scale, line.thickness * em_scale)
            });
        let strikeout_offset = metrics.strikeout.map_or(0.3, |line| line.offset * em_scale);
        let mut font = Self {
            charmap: font.charmap(),
            glyph_metrics: font.glyph_metrics(Size::unscaled(), LocationRef::default()),
            font,
            em_metrics: FontMetrics {
                ascent: metrics.ascent * em_scale,
                descent: -metrics.descent * em_scale,
                line_gap: metrics.leading * em_scale,
                underline_offset,
                strikeout_offset,
                decoration_thickness,
            },
            em_scale,
            ascii_advances: [0.0; 128],
        };
        for code in b' '..=b'~' {
            let glyph = font.charmap.map(code).unwrap_or(GlyphId::NOTDEF);
            font.ascii_advances[usize::from(code)] = font.advance_units(glyph);
        }
        font
    }

    fn advance_units(&self, glyph: GlyphId) -> f32 {
        self.glyph_metrics.advance_width(glyph).unwrap_or(0.0)
    }
}

/// Positions in [`FONTS`] of the fonts that only serve as a fallback.
const CJK: usize = 12;
const EMOJI: usize = 13;
/// Regular; the bold font follows.
pub(crate) const ARABIC: usize = 14;

/// The regular and the bold Arabic font, for shaping.
pub(crate) const fn arabic_font_data() -> [&'static [u8]; 2] {
    [
        include_bytes!("../fonts/NotoSansArabic-Regular.ttf"),
        include_bytes!("../fonts/NotoSansArabic-Bold.ttf"),
    ]
}

const SANS: &[u8] = include_bytes!("../fonts/Arimo-Regular.ttf");
const CJK_DATA: &[u8] = include_bytes!("../fonts/NotoSansSC-Regular.ttf");
const EMOJI_DATA: &[u8] = include_bytes!("../fonts/NotoEmoji-Regular.ttf");

/// Names and files of the fonts for the interface of the browser, in the order in
/// which they are searched for a character.
#[must_use]
pub const fn interface_fonts() -> [(&'static str, &'static [u8]); 4] {
    [
        ("Arimo", SANS),
        ("Noto Sans Arabic", arabic_font_data()[0]),
        ("Noto Sans SC", CJK_DATA),
        ("Noto Emoji", EMOJI_DATA),
    ]
}

/// Ordered by family, then slant, then weight; see [`Typeface::font`]. The
/// fallback fonts come last.
static FONTS: LazyLock<[LoadedFont; 16]> = LazyLock::new(|| {
    let [arabic, arabic_bold] = arabic_font_data();
    [
        LoadedFont::load(SANS),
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
        LoadedFont::load(CJK_DATA),
        LoadedFont::load(EMOJI_DATA),
        LoadedFont::load(arabic),
        LoadedFont::load(arabic_bold),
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
                | '\u{20e3}' // keycap around the previous character
                | '\u{fe00}'..='\u{fe0f}' // variation selectors
                | '\u{feff}' // byte order mark
                | '\u{1f3fb}'..='\u{1f3ff}' // skin tones, which emoji here do not have
                | '\u{e0020}'..='\u{e007f}' // tags of regional flags
                | '\u{e0100}'..='\u{e01ef}' // more variation selectors
        )
}
