//! Direction of the characters in inline content, and joining of Arabic
//! letters across elements.

use std::collections::HashMap;
use std::ops::Range;

use aegis_style::{ComputedStyle, Direction, UnicodeBidi};
use unicode_bidi::{BidiInfo, Level};

use super::{Builder, FlowItem, is_css_space};
use crate::error::LayoutError;

/// Embedding levels of consecutive inline content: even for text that reads
/// from left to right and odd for the opposite direction.
pub(super) struct BidiText {
    /// Whether the lines start on the right.
    pub(super) rtl: bool,
    /// Offset of each item in the text that `levels` describes.
    offsets: Vec<usize>,
    /// One level per byte, or empty if all of them are zero.
    levels: Vec<Level>,
    /// Texts whose letters join those of a neighboring item.
    joined: HashMap<usize, String>,
}

impl BidiText {
    /// The text of an item, given its original text.
    pub(super) fn text<'a>(&'a self, item: usize, original: &'a str) -> &'a str {
        self.joined.get(&item).map_or(original, String::as_str)
    }

    /// Level of the character at a byte offset of an item.
    pub(super) fn level(&self, item: usize, offset: usize) -> Level {
        let level = self
            .offsets
            .get(item)
            .and_then(|start| self.levels.get(start + offset));
        level.copied().unwrap_or(Level::ltr())
    }

    /// Split a part of an item where the level changes.
    pub(super) fn runs(&self, item: usize, range: Range<usize>) -> Vec<(Range<usize>, Level)> {
        let mut runs: Vec<(Range<usize>, Level)> = Vec::new();
        if self.levels.is_empty() {
            runs.push((range, Level::ltr()));
            return runs;
        }
        for offset in range {
            let level = self.level(item, offset);
            match runs.last_mut() {
                Some((run, last)) if *last == level => run.end = offset + 1,
                _ => runs.push((offset..offset + 1, level)),
            }
        }
        runs
    }
}

/// Parts of one line of text from left to right, each with whether it reads from
/// right to left. `rtl` is the direction of the line.
#[must_use]
pub fn text_directions(line: &str, rtl: bool) -> Vec<(Range<usize>, bool)> {
    if line.is_empty() {
        return Vec::new();
    }
    if !rtl && !line.chars().any(can_be_rtl) {
        return vec![(0..line.len(), false)];
    }
    let base = if rtl { Level::rtl() } else { Level::ltr() };
    let bidi = BidiInfo::new(line, Some(base));
    let mut parts = Vec::new();
    for paragraph in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
        let parts_of = runs.into_iter().filter(|run| !run.is_empty());
        parts.extend(parts_of.map(|run| {
            let is_rtl = levels[run.start].is_rtl();
            (run, is_rtl)
        }));
    }
    parts
}

impl Builder<'_> {
    /// Apply the Unicode bidirectional algorithm to the content of a block with
    /// the given style.
    pub(super) fn bidi_text(
        &self,
        items: &[FlowItem],
        style: &ComputedStyle,
    ) -> Result<BidiText, LayoutError> {
        let block_start = match style.unicode_bidi {
            UnicodeBidi::BidiOverride | UnicodeBidi::IsolateOverride => {
                controls(UnicodeBidi::BidiOverride, style.direction).0
            }
            _ => "",
        };
        let joined = self.join_texts(items)?;
        let mut text = String::from(block_start);
        let mut offsets = Vec::with_capacity(items.len());
        let mut open: Vec<(&str, &str)> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            offsets.push(text.len());
            match item {
                FlowItem::Text { text: part, .. } => {
                    let part = joined.get(&index).unwrap_or(part);
                    // A line feed would end the paragraph.
                    text.extend(
                        part.chars()
                            .map(|ch| if is_css_space(ch) { ' ' } else { ch }),
                    );
                }
                FlowItem::Atomic { .. } | FlowItem::Element { .. } => text.push('\u{fffc}'),
                FlowItem::WordBreak
                | FlowItem::Float { .. }
                | FlowItem::OutOfFlow { .. }
                | FlowItem::Clear(_) => {}
                FlowItem::Break => {
                    text.push('\n');
                    text.push_str(block_start);
                    for (start, _) in &open {
                        text.push_str(start);
                    }
                }
                FlowItem::InlineStart { element, .. } => {
                    let style = self.element_style(*element)?;
                    let controls = controls(style.unicode_bidi, style.direction);
                    text.push_str(controls.0);
                    open.push(controls);
                }
                FlowItem::InlineEnd { .. } => {
                    if let Some((_, end)) = open.pop() {
                        text.push_str(end);
                    }
                }
            }
        }

        let mut bidi = BidiText {
            rtl: style.direction.is_rtl(),
            offsets,
            levels: Vec::new(),
            joined,
        };
        if bidi.rtl || text.chars().any(can_be_rtl) {
            let base = match (style.unicode_bidi, bidi.rtl) {
                (UnicodeBidi::Plaintext, _) => None,
                (_, true) => Some(Level::rtl()),
                (_, false) => Some(Level::ltr()),
            };
            let info = BidiInfo::new(&text, base);
            if let Some(paragraph) = info.paragraphs.first() {
                bidi.rtl = paragraph.level.is_rtl();
            }
            bidi.levels = info.levels;
        }
        Ok(bidi)
    }

    /// Arabic letters join even if only one of them is inside an inline element.
    /// Each text is shaped on its own, so a joiner has to stand for the
    /// neighboring letter.
    fn join_texts(&self, items: &[FlowItem]) -> Result<HashMap<usize, String>, LayoutError> {
        const JOINER: char = '\u{200d}';
        let mut joined: HashMap<usize, String> = HashMap::new();
        // The text before the current item, if its last letter can be joined.
        let mut before: Option<usize> = None;
        for (index, item) in items.iter().enumerate() {
            match item {
                FlowItem::Text { text, .. } => {
                    let mut letters = text.chars().filter(|&ch| !is_arabic_mark(ch));
                    let first = letters.next();
                    let last = letters.next_back().or(first);
                    if let Some(before) = before
                        && first.is_some_and(joins_previous)
                    {
                        let FlowItem::Text { text: previous, .. } = &items[before] else {
                            continue;
                        };
                        joined
                            .entry(before)
                            .or_insert_with(|| previous.clone())
                            .push(JOINER);
                        joined.insert(index, format!("{JOINER}{text}"));
                    }
                    before = last.is_some_and(joins_next).then_some(index);
                }
                FlowItem::InlineStart { element, has_edges } => {
                    let style = self.element_style(*element)?;
                    if *has_edges || style.unicode_bidi != UnicodeBidi::Normal {
                        before = None;
                    }
                }
                FlowItem::InlineEnd { has_edges: false }
                | FlowItem::Float { .. }
                | FlowItem::OutOfFlow { .. } => {}
                _ => before = None,
            }
        }
        Ok(joined)
    }
}

/// Control characters with the effect of `unicode-bidi` on an inline element,
/// for its start and its end.
const fn controls(bidi: UnicodeBidi, direction: Direction) -> (&'static str, &'static str) {
    match (bidi, direction) {
        (UnicodeBidi::Normal, _) => ("", ""),
        (UnicodeBidi::Embed, Direction::Ltr) => ("\u{202a}", "\u{202c}"),
        (UnicodeBidi::Embed, Direction::Rtl) => ("\u{202b}", "\u{202c}"),
        (UnicodeBidi::BidiOverride, Direction::Ltr) => ("\u{202d}", "\u{202c}"),
        (UnicodeBidi::BidiOverride, Direction::Rtl) => ("\u{202e}", "\u{202c}"),
        (UnicodeBidi::Isolate, Direction::Ltr) => ("\u{2066}", "\u{2069}"),
        (UnicodeBidi::Isolate, Direction::Rtl) => ("\u{2067}", "\u{2069}"),
        (UnicodeBidi::IsolateOverride, Direction::Ltr) => ("\u{2066}\u{202d}", "\u{202c}\u{2069}"),
        (UnicodeBidi::IsolateOverride, Direction::Rtl) => ("\u{2067}\u{202e}", "\u{202c}\u{2069}"),
        (UnicodeBidi::Plaintext, _) => ("\u{2068}", "\u{2069}"),
    }
}

/// Whether a character can give text a level above zero. Covers the scripts that
/// are written from right to left and control characters.
const fn can_be_rtl(ch: char) -> bool {
    matches!(
        ch,
        '\u{590}'..='\u{8ff}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe70}'..='\u{feff}'
            | '\u{10800}'..='\u{10fff}'
            | '\u{1e800}'..='\u{1efff}'
    )
}

/// Vowel signs and other marks, which do not keep letters from joining.
const fn is_arabic_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{610}'..='\u{61a}'
            | '\u{64b}'..='\u{65f}'
            | '\u{670}'
            | '\u{6d6}'..='\u{6dc}'
            | '\u{6df}'..='\u{6e4}'
            | '\u{6e7}'
            | '\u{6e8}'
            | '\u{6ea}'..='\u{6ed}'
    )
}

/// Arabic letters that connect to the letter before them.
const fn joins_previous(ch: char) -> bool {
    matches!(
        ch,
        '\u{620}'
            | '\u{622}'..='\u{64a}'
            | '\u{66e}'
            | '\u{66f}'
            | '\u{671}'..='\u{673}'
            | '\u{675}'..='\u{6d3}'
            | '\u{6d5}'
            | '\u{6ee}'
            | '\u{6ef}'
            | '\u{6fa}'..='\u{6fc}'
            | '\u{6ff}'
            | '\u{750}'..='\u{77f}'
    )
}

/// Arabic letters that connect to the letter after them.
const fn joins_next(ch: char) -> bool {
    joins_previous(ch)
        && !matches!(
            ch,
            '\u{622}'..='\u{625}'
                | '\u{627}'
                | '\u{629}'
                | '\u{62f}'..='\u{632}'
                | '\u{648}'
                | '\u{671}'..='\u{677}'
                | '\u{688}'..='\u{699}'
                | '\u{6c0}'
                | '\u{6c3}'..='\u{6cb}'
                | '\u{6cd}'
                | '\u{6cf}'
                | '\u{6d2}'..='\u{6d5}'
                | '\u{6ee}'
                | '\u{6ef}'
                | '\u{759}'..='\u{75b}'
                | '\u{76b}'
                | '\u{76c}'
                | '\u{771}'
                | '\u{773}'
                | '\u{774}'
                | '\u{778}'
                | '\u{779}'
        )
}
