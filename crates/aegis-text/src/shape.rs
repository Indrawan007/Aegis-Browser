//! Turning text into positioned glyphs.
//!
//! Only Arabic needs an OpenType shaper: its letters join and take a different
//! form at the start, middle, and end of a word, and vowel marks attach to
//! them. Every other character maps to one glyph.

use std::sync::LazyLock;

use harfrust::{
    Buffer, BufferFlags, Direction, Font, Script, ShapeOptions, ShapePlan, ShaperFont, shape,
};
use skrifa::GlyphId;

use crate::Typeface;
use crate::font::{ARABIC, Glyph, arabic_font_data};

/// One step of drawing a run of text from left to right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// `None` for white space without a glyph, such as tabs.
    pub glyph: Option<Glyph>,
    /// Distance from the pen position to the glyph, in pixels.
    pub offset_x: f32,
    /// Distance of the glyph above the baseline, in ems.
    pub rise: f32,
    /// How far the pen moves to the right afterwards, in pixels.
    pub advance: f32,
}

impl Typeface {
    /// The glyphs of `text` in the order in which they appear on screen. The
    /// characters of `text` must have one direction: `rtl` puts the first one on
    /// the right and mirrors brackets. Arabic numbers read from left to right
    /// all the same. The total advance equals
    /// [`Typeface::text_width`] either way.
    #[must_use]
    pub fn shape(self, text: &str, font_size: f32, rtl: bool) -> Vec<ShapedGlyph> {
        let mut shaped = Vec::with_capacity(text.len());
        let mut runs: Vec<(&str, Kind)> = script_runs(text).collect();
        if rtl {
            runs.reverse();
        }
        let simple = |ch: char| ShapedGlyph {
            glyph: self.glyph(ch),
            offset_x: 0.0,
            rise: 0.0,
            advance: self.advance(ch, font_size),
        };
        for (run, kind) in runs {
            if kind != Kind::Simple {
                shaped.extend(self.shape_arabic(run, kind, font_size));
            } else if rtl {
                shaped.extend(run.chars().rev().map(|ch| simple(mirrored(ch))));
            } else {
                shaped.extend(run.chars().map(simple));
            }
        }
        shaped
    }

    #[must_use]
    pub fn text_width(self, text: &str, font_size: f32) -> f32 {
        script_runs(text)
            .map(|(run, kind)| -> f32 {
                if kind != Kind::Simple {
                    let shaped = self.shape_arabic(run, kind, font_size);
                    shaped.iter().map(|glyph| glyph.advance).sum()
                } else {
                    run.chars().map(|ch| self.advance(ch, font_size)).sum()
                }
            })
            .sum()
    }

    fn shape_arabic(self, text: &str, kind: Kind, font_size: f32) -> Vec<ShapedGlyph> {
        let bold = usize::from(self.is_bold());
        let shaper = &ARABIC_SHAPERS[bold];
        let plan = &shaper.plans[usize::from(kind == Kind::Number)];

        let mut buffer = Buffer::new();
        buffer.push_str(text);
        buffer.set_direction(plan.direction());
        buffer.set_script(plan.script());
        buffer.set_flags(BufferFlags::REMOVE_DEFAULT_IGNORABLES);
        let options = ShapeOptions::new().plan(Some(plan));
        if shape(&ShaperFont::new(&shaper.font), &mut buffer, options).is_err() {
            // Not reachable: the plan has the properties of the buffer.
            return Vec::new();
        }

        let em_scale = 1.0 / f32::from(shaper.font.units_per_em());
        let ems = |units: i32| units as f32 * em_scale;
        buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .map(|(info, position)| ShapedGlyph {
                glyph: Some(Glyph::new(ARABIC + bold, GlyphId::new(info.glyph_id))),
                offset_x: ems(position.x_offset) * font_size,
                rise: ems(position.y_offset),
                advance: ems(position.x_advance) * font_size,
            })
            .collect()
    }
}

struct ArabicShaper {
    font: Font,
    /// For words, and for numbers.
    plans: [ShapePlan; 2],
}

/// Regular and bold.
static ARABIC_SHAPERS: LazyLock<[ArabicShaper; 2]> = LazyLock::new(|| {
    arabic_font_data().map(|data| {
        let font = Font::new(data, 0).expect("bundled fonts are valid");
        let plans = [Direction::RightToLeft, Direction::LeftToRight]
            .map(|direction| ShapePlan::new(&font, direction, Some(Script::ARABIC), None, &[]));
        ArabicShaper { font, plans }
    })
});

/// How the characters of a run turn into glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// One glyph for each.
    Simple,
    /// Arabic words, from right to left.
    Arabic,
    /// Arabic numbers, from left to right.
    Number,
}

/// Split text into runs of one kind.
fn script_runs(text: &str) -> impl Iterator<Item = (&str, Kind)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let kind = rest.chars().find_map(kind_of).unwrap_or(Kind::Simple);
        let end = rest.find(|ch| kind_of(ch).is_some_and(|other| other != kind));
        let (run, after) = rest.split_at(end.unwrap_or(rest.len()));
        rest = after;
        (!run.is_empty()).then_some((run, kind))
    })
}

/// `None` for the invisible characters that make neighboring letters join or
/// not. They belong to the run around them.
const fn kind_of(ch: char) -> Option<Kind> {
    match ch {
        '\u{200c}' | '\u{200d}' => None,
        _ if is_arabic_number(ch) => Some(Kind::Number),
        _ if is_arabic(ch) => Some(Kind::Arabic),
        _ => Some(Kind::Simple),
    }
}

/// The characters of the Arabic font.
const fn is_arabic(ch: char) -> bool {
    matches!(
        ch,
        '\u{600}'..='\u{6ff}'
            | '\u{750}'..='\u{77f}'
            | '\u{870}'..='\u{8ff}'
            | '\u{fb50}'..='\u{fdff}'
            | '\u{fe70}'..='\u{fefc}'
    )
}

/// Digits and the separators inside numbers.
const fn is_arabic_number(ch: char) -> bool {
    matches!(ch, '\u{660}'..='\u{669}' | '\u{66b}' | '\u{66c}' | '\u{6f0}'..='\u{6f9}')
}

/// The mirror image that right-to-left text uses for brackets.
fn mirrored(ch: char) -> char {
    const PAIRS: &str = "()[]{}<>«»‹›≤≥⟨⟩〈〉《》「」『』【】〔〕（）［］｛｝";
    let mut chars = PAIRS.chars();
    while let (Some(open), Some(close)) = (chars.next(), chars.next()) {
        if ch == open {
            return close;
        }
        if ch == close {
            return open;
        }
    }
    ch
}
