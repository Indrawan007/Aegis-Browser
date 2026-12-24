//! The text in a form control: its lines, and where each letter is.

use std::ops::Range;

use aegis_core::{Point, Rect};
use aegis_dom::{ControlKind, Document, NodeId, TextSelection};
use aegis_layout::{LayoutBox, TextShaper, text_directions};
use aegis_style::{ComputedStyle, TextAlign};
use aegis_text::Typeface;

use crate::text::{FontShaper, typeface};

const CURSOR_WIDTH: f32 = 1.0;
/// Stands for each character of a password.
const BULLET: char = '\u{2022}';
/// Shortest text that is tried when a line is filled.
const FIRST_GUESS: usize = 32;

/// How a key moves the text cursor when that depends on the lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorMove {
    Up,
    Down,
    LineStart,
    LineEnd,
}

/// A piece of text that reads in one direction.
pub(crate) struct Part {
    /// The left end of its baseline.
    pub(crate) origin: Point,
    pub(crate) text: String,
    pub(crate) rtl: bool,
}

/// Places that others see are those of the document, in bytes. All coordinates
/// are those of the layout.
pub(crate) struct FieldText {
    /// The text as it is shown.
    text: String,
    /// For a password, where each character is in the original text, and its end.
    hidden: Option<Vec<usize>>,
    /// Whether there can be several lines.
    has_lines: bool,
    /// The parts of `text` in each line, without line ends.
    lines: Vec<Range<usize>>,
    /// In the original text.
    selection: TextSelection,
    typeface: Typeface,
    font_size: f32,
    rtl: bool,
    align: TextAlign,
    area: Rect,
    scroll: (f32, f32),
    /// Top of the first line without scrolling.
    top: f32,
    line_height: f32,
    /// From the top of a line to its baseline.
    ascent: f32,
}

impl FieldText {
    /// `None` if the element is no control with a text.
    pub(crate) fn new(
        document: &Document,
        style: &ComputedStyle,
        layout_box: &LayoutBox,
        node: NodeId,
    ) -> Option<Self> {
        let kind = document.control_kind(node)?;
        let text = document.control_text(node);
        let mut field = Self::with_text(style, layout_box, kind, text);
        let is_focused = document.focus().is_some_and(|focus| focus.node == node);
        if kind == ControlKind::TextArea || is_focused {
            field.scroll = document.control_scroll(node);
        }
        if kind.has_text() {
            field.selection = document.text_selection(node);
        }
        Some(field)
    }

    pub(crate) fn with_text(
        style: &ComputedStyle,
        layout_box: &LayoutBox,
        kind: ControlKind,
        text: String,
    ) -> Self {
        let metrics = FontShaper.measure("0", style);
        let content = metrics.content_ascent + metrics.content_descent;
        let line_height = metrics.line_height.max(content).max(1.0);
        let ascent = (line_height - content) / 2.0 + metrics.content_ascent;
        let area = layout_box.content_rect;
        let has_lines = kind == ControlKind::TextArea;
        let hidden = (kind == ControlKind::Password).then(|| {
            let places = text.char_indices().map(|(place, _)| place);
            places.chain(std::iter::once(text.len())).collect()
        });
        let text = if hidden.is_some() {
            text.chars().map(|_| BULLET).collect()
        } else {
            // Both take one byte.
            text.replace('\t', " ")
        };
        let mut field = Self {
            text,
            hidden,
            has_lines,
            lines: Vec::new(),
            selection: TextSelection::default(),
            typeface: typeface(style),
            font_size: style.font_size.max(0.0),
            rtl: style.direction.is_rtl(),
            align: style.text_align,
            area,
            scroll: (0.0, 0.0),
            top: if has_lines {
                area.y
            } else {
                layout_box.baseline - ascent
            },
            line_height,
            ascent,
        };
        field.lines = if has_lines {
            field.break_lines()
        } else {
            std::iter::once(0..field.text.len()).collect()
        };
        field
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn width(&self, text: &str) -> f32 {
        self.typeface.text_width(text, self.font_size)
    }

    /// Break the text at line ends and where it is wider than the control.
    fn break_lines(&self) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let mut start = 0;
        for paragraph in self.text.split('\n') {
            let end = start + paragraph.len();
            let mut line = start;
            loop {
                let length = self.fitting(&self.text[line..end]);
                lines.push(line..line + length);
                line += length;
                if line >= end {
                    break;
                }
            }
            start = end + 1;
        }
        lines
    }

    /// How many bytes of a paragraph fit in one line. At least one character does.
    fn fitting(&self, text: &str) -> usize {
        // Without shaping more than necessary.
        let mut guess = FIRST_GUESS;
        let mut limit = loop {
            let end = text.floor_char_boundary(guess);
            if self.width(&text[..end]) > self.area.width {
                break end;
            }
            if end == text.len() {
                return end;
            }
            guess = guess.saturating_mul(2);
        };
        let mut fits = 0;
        while fits < limit {
            let mut middle = text.floor_char_boundary(fits.midpoint(limit));
            if middle <= fits {
                middle = text.ceil_char_boundary(fits + 1);
            }
            if middle >= limit {
                break;
            }
            if self.width(&text[..middle]) <= self.area.width {
                fits = middle;
            } else {
                limit = middle;
            }
        }
        let rest = &text[fits..];
        // Spaces at the end of a line can stick out.
        let spaces = rest.len() - rest.trim_start_matches(' ').len();
        if spaces > 0 {
            return fits + spaces;
        }
        let word = text[..fits].rfind(' ').map(|space| space + 1);
        let first = text.chars().next().map_or(0, char::len_utf8);
        word.unwrap_or(fits).max(first)
    }

    /// The place in the shown text for one in the original text.
    fn shown(&self, place: usize) -> usize {
        let place = match &self.hidden {
            Some(places) => places.partition_point(|&it| it < place) * BULLET.len_utf8(),
            None => place,
        };
        place.min(self.text.len())
    }

    fn line_of(&self, place: usize) -> usize {
        let after = self.lines.partition_point(|line| line.start <= place);
        after.saturating_sub(1)
    }

    fn line_text(&self, line: usize) -> &str {
        let range = self.lines.get(line).cloned().unwrap_or_default();
        &self.text[range]
    }

    /// The left end of a line without scrolling.
    fn line_left(&self, line: usize) -> f32 {
        let space = (self.area.width - self.width(self.line_text(line))).max(0.0);
        let is_right = match self.align {
            TextAlign::Center | TextAlign::LegacyCenter => return self.area.x + space / 2.0,
            TextAlign::Right | TextAlign::LegacyRight => true,
            TextAlign::Left | TextAlign::LegacyLeft => false,
            TextAlign::Start | TextAlign::Justify => self.rtl,
            TextAlign::End => !self.rtl,
        };
        self.area.x + if is_right { space } else { 0.0 }
    }

    fn line_top(&self, line: usize) -> f32 {
        self.top + line as f32 * self.line_height - self.scroll.1
    }

    /// Where a place in a line is, from the left end of the line.
    fn offset_of(&self, line: usize, place: usize) -> f32 {
        let text = self.line_text(line);
        let mut left = 0.0;
        for (range, rtl) in text_directions(text, self.rtl) {
            let width = self.width(&text[range.clone()]);
            if range.contains(&place) || (place == text.len() && place == range.end) {
                let before = self.width(&text[range.start..place]);
                return left + if rtl { width - before } else { before };
            }
            left += width;
        }
        0.0
    }

    /// The place in a line that is closest to a distance from its left end.
    fn place_in_line(&self, line: usize, x: f32) -> usize {
        let text = self.line_text(line);
        let mut left = 0.0;
        let mut parts = text_directions(text, self.rtl).into_iter().peekable();
        while let Some((range, rtl)) = parts.next() {
            let part = &text[range.clone()];
            let width = self.width(part);
            if x < left + width || parts.peek().is_none() {
                let x = (x - left).clamp(0.0, width);
                let x = if rtl { width - x } else { x };
                return range.start + self.closest(part, x);
            }
            left += width;
        }
        0
    }

    /// The character boundary of a text in one direction that is closest to `x`.
    fn closest(&self, text: &str, x: f32) -> usize {
        let places: Vec<usize> = text.char_indices().map(|(place, _)| place).collect();
        let after = places.partition_point(|&place| self.width(&text[..place]) <= x);
        let before = places.get(after.saturating_sub(1)).copied().unwrap_or(0);
        let after = places.get(after).copied().unwrap_or(text.len());
        let (left, right) = (self.width(&text[..before]), self.width(&text[..after]));
        if x - left <= right - x { before } else { after }
    }

    pub(crate) fn place_at(&self, point: Point) -> usize {
        let row = ((point.y - self.line_top(0)) / self.line_height).max(0.0) as usize;
        let line = row.min(self.lines.len() - 1);
        let x = point.x + self.scroll.0 - self.line_left(line);
        self.original(self.end_in_line(line, self.place_in_line(line, x)))
    }

    /// A place in the document for a byte offset in a line. The end of a line that
    /// was too long is the start of the next one.
    fn end_in_line(&self, line: usize, offset: usize) -> usize {
        let range = &self.lines[line];
        let place = range.start + offset;
        let is_broken = self
            .lines
            .get(line + 1)
            .is_some_and(|it| it.start == range.end);
        if is_broken && place == range.end {
            let last = self.text[range.clone()].char_indices().next_back();
            return range.start + last.map_or(0, |(last, _)| last);
        }
        place
    }

    /// The place in the original text for one in the shown text.
    fn original(&self, place: usize) -> usize {
        match &self.hidden {
            Some(places) => {
                let place = places.get(place / BULLET.len_utf8());
                place.copied().unwrap_or(0)
            }
            None => place,
        }
    }

    pub(crate) fn step(&self, place: usize, step: CursorMove) -> usize {
        let place = self.shown(place);
        let line = self.line_of(place);
        let start = self.lines[line].start;
        let last = self.lines.len() - 1;
        let result = match step {
            CursorMove::LineStart => start,
            CursorMove::LineEnd => self.end_in_line(line, self.lines[line].len()),
            CursorMove::Up if line == 0 => 0,
            CursorMove::Down if line == last => self.text.len(),
            CursorMove::Up | CursorMove::Down => {
                let to = if step == CursorMove::Up {
                    line - 1
                } else {
                    line + 1
                };
                let x = self.line_left(line) + self.offset_of(line, place - start);
                self.end_in_line(to, self.place_in_line(to, x - self.line_left(to)))
            }
        };
        self.original(result)
    }

    pub(crate) fn cursor(&self) -> Rect {
        let place = self.shown(self.selection.cursor);
        let line = self.line_of(place);
        let offset = self.offset_of(line, place - self.lines[line].start);
        Rect::new(
            (self.line_left(line) + offset - self.scroll.0).round(),
            self.line_top(line),
            CURSOR_WIDTH,
            self.line_height,
        )
    }

    /// The least scrolling that makes the text cursor visible.
    pub(crate) fn scroll_to_cursor(&self) -> (f32, f32) {
        let cursor = self.cursor();
        // Long lines are broken if there can be several.
        let text_width = if self.has_lines {
            0.0
        } else {
            self.width(&self.text) + CURSOR_WIDTH
        };
        let into = |scroll: f32, start: f32, size: f32, low: f32, extent: f32, total: f32| {
            let scroll = if start < low {
                scroll - (low - start)
            } else {
                scroll + (start + size - low - extent).max(0.0)
            };
            // No space stays empty that could show text.
            scroll.min(total - extent).max(0.0)
        };
        let area = self.area;
        let x = into(
            self.scroll.0,
            cursor.x,
            CURSOR_WIDTH,
            area.x,
            area.width,
            text_width,
        );
        if !self.has_lines {
            return (x, 0.0);
        }
        let height = self.lines.len() as f32 * self.line_height;
        let y = into(
            self.scroll.1,
            cursor.y,
            self.line_height,
            area.y,
            area.height.max(self.line_height),
            height,
        );
        (x, y)
    }

    /// The lines that are at least partly in `clip`.
    fn visible(&self, clip: Rect) -> Range<usize> {
        let line_at = |y: f32| ((y - self.line_top(0)) / self.line_height).max(0.0);
        let first = line_at(clip.y).floor() as usize;
        let last = line_at(clip.bottom()).ceil() as usize;
        let count = self.lines.len();
        first.min(count)..last.saturating_add(1).min(count)
    }

    pub(crate) fn selected_areas(&self) -> Vec<Rect> {
        if self.selection.is_empty() {
            return Vec::new();
        }
        let start = self.shown(self.selection.start());
        let end = self.shown(self.selection.end());
        let mut areas = Vec::new();
        for line in self.visible(self.area) {
            let range = self.lines[line].clone();
            let text = self.line_text(line);
            let mut left = self.line_left(line) - self.scroll.0;
            for (part, rtl) in text_directions(text, self.rtl) {
                let width = self.width(&text[part.clone()]);
                let from = start.max(range.start + part.start);
                let to = end.min(range.start + part.end);
                if from < to {
                    let first = range.start + part.start;
                    let before = self.width(&self.text[first..from]);
                    let selected = self.width(&self.text[first..to]) - before;
                    let x = if rtl {
                        left + width - before - selected
                    } else {
                        left + before
                    };
                    let top = self.line_top(line);
                    areas.push(Rect::new(x, top, selected, self.line_height));
                }
                left += width;
            }
        }
        areas
    }

    /// The text in `clip`.
    pub(crate) fn parts(&self, clip: Rect) -> Vec<Part> {
        let mut parts = Vec::new();
        for line in self.visible(clip) {
            let text = self.line_text(line);
            let mut x = self.line_left(line) - self.scroll.0;
            for (range, rtl) in text_directions(text, self.rtl) {
                let part = &text[range];
                parts.push(Part {
                    origin: Point {
                        x,
                        y: self.line_top(line) + self.ascent,
                    },
                    text: part.to_owned(),
                    rtl,
                });
                x += self.width(part);
            }
        }
        parts
    }
}
