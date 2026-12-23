//! White space in text: `white-space`, tabs, and line feeds.

use std::borrow::Cow;

use aegis_dom::NodeId;
use aegis_style::WhiteSpace;

use super::breaks::segments;
use super::{FlowItem, is_blank, is_css_space};

const TAB_SIZE: usize = 8;

/// A part of a text without line feeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Piece<'a> {
    /// White space that collapses into a single space.
    Space,
    /// White space that is kept, after which a line can end.
    KeptSpace(&'a str),
    /// Text that stays on one line.
    Word(&'a str),
}

/// Split text into its lines, as far as line feeds end them. In text that never
/// wraps, white space is reduced to single spaces.
pub(super) fn lines(text: &str, white_space: WhiteSpace) -> Vec<Cow<'_, str>> {
    if white_space.keeps_line_feeds() {
        return text.split('\n').map(Cow::Borrowed).collect();
    }
    let is_plain = |text: &str| {
        !text.contains("  ") && !text.chars().any(|ch| ch != ' ' && is_css_space(ch))
    };
    if white_space.wraps() || is_plain(text) {
        return vec![Cow::Borrowed(text)];
    }
    let mut collapsed = String::with_capacity(text.len());
    for ch in text.chars() {
        if !is_css_space(ch) {
            collapsed.push(ch);
        } else if !collapsed.ends_with(' ') {
            collapsed.push(' ');
        }
    }
    vec![Cow::Owned(collapsed)]
}

/// Add text to inline content.
pub(super) fn push_text(
    items: &mut Vec<FlowItem>,
    owner: NodeId,
    text: &str,
    white_space: WhiteSpace,
) {
    for (index, line) in lines(text, white_space).into_iter().enumerate() {
        if index > 0 {
            items.push(FlowItem::Break);
        }
        if !line.is_empty() {
            items.push(FlowItem::Text {
                owner,
                text: line.into_owned(),
                white_space,
            });
        }
    }
}

/// Whether text shows, rather than being white space between two blocks.
pub(super) fn is_visible(text: &str, white_space: WhiteSpace) -> bool {
    !is_blank(text)
        || white_space.keeps_spaces() && !text.is_empty()
        || white_space.keeps_line_feeds() && text.contains('\n')
}

/// Divide a line of text, with the offset of every part.
pub(super) fn pieces(line: &str, white_space: WhiteSpace) -> Vec<(usize, Piece<'_>)> {
    let mut pieces = Vec::new();
    if !white_space.wraps() {
        let word = if white_space.keeps_spaces() {
            line
        } else {
            line.trim_matches(is_css_space)
        };
        let start = line.len() - line.trim_start_matches(is_css_space).len();
        let start = if word.len() == line.len() { 0 } else { start };
        if start > 0 {
            pieces.push((0, Piece::Space));
        }
        if !word.is_empty() {
            pieces.push((start, Piece::Word(word)));
            if start + word.len() < line.len() {
                pieces.push((start + word.len(), Piece::Space));
            }
        }
        return pieces;
    }
    let mut start = 0;
    while start < line.len() {
        let rest = &line[start..];
        let word = rest.trim_start_matches(is_css_space);
        let space = &rest[..rest.len() - word.len()];
        if !space.is_empty() {
            pieces.push(if white_space.keeps_spaces() {
                (start, Piece::KeptSpace(space))
            } else {
                (start, Piece::Space)
            });
            start += space.len();
        }
        let end = word.find(is_css_space).unwrap_or(word.len());
        for segment in segments(&word[..end]) {
            pieces.push((start, Piece::Word(segment)));
            start += segment.len();
        }
    }
    pieces
}

/// Replace tabs by the spaces up to the next tab stop. `column` counts the
/// characters on the line, so that the result is exact for monospaced text.
pub(super) fn expand_tabs<'a>(
    line: &'a str,
    white_space: WhiteSpace,
    column: &mut usize,
) -> Cow<'a, str> {
    if !white_space.keeps_spaces() || !line.contains('\t') {
        *column += line.chars().count();
        return Cow::Borrowed(line);
    }
    let mut expanded = String::with_capacity(line.len() + TAB_SIZE);
    for ch in line.chars() {
        if ch == '\t' {
            let count = TAB_SIZE - *column % TAB_SIZE;
            expanded.extend(std::iter::repeat_n(' ', count));
            *column += count;
        } else {
            expanded.push(ch);
            *column += 1;
        }
    }
    Cow::Owned(expanded)
}

/// [`expand_tabs`] for the inline content of a block.
pub(super) fn expand_item_tabs(items: &[FlowItem]) -> Cow<'_, [FlowItem]> {
    let has_tabs = items.iter().any(|item| {
        matches!(item, FlowItem::Text { text, white_space, .. }
            if white_space.keeps_spaces() && text.contains('\t'))
    });
    if !has_tabs {
        return Cow::Borrowed(items);
    }
    let mut items = items.to_vec();
    let mut column = 0;
    for item in &mut items {
        match item {
            FlowItem::Text {
                text, white_space, ..
            } => {
                if let Cow::Owned(expanded) = expand_tabs(text, *white_space, &mut column) {
                    *text = expanded;
                }
            }
            FlowItem::Break => column = 0,
            _ => {}
        }
    }
    Cow::Owned(items)
}

#[cfg(test)]
mod tests {
    use super::Piece::{KeptSpace, Space, Word};
    use super::*;

    #[test]
    fn divides_text() {
        let text = " a  中b ";
        assert_eq!(
            pieces(text, WhiteSpace::Normal),
            [
                (0, Space),
                (1, Word("a")),
                (2, Space),
                (4, Word("中")),
                (7, Word("b")),
                (8, Space),
            ]
        );
        assert_eq!(
            pieces(text, WhiteSpace::PreWrap),
            [
                (0, KeptSpace(" ")),
                (1, Word("a")),
                (2, KeptSpace("  ")),
                (4, Word("中")),
                (7, Word("b")),
                (8, KeptSpace(" ")),
            ]
        );
        assert_eq!(pieces(text, WhiteSpace::Pre), [(0, Word(text))]);
        assert_eq!(
            pieces(" a 中b ", WhiteSpace::NoWrap),
            [(0, Space), (1, Word("a 中b")), (7, Space)]
        );
        assert_eq!(pieces(" ", WhiteSpace::NoWrap), [(0, Space)]);
        assert_eq!(pieces("a", WhiteSpace::NoWrap), [(0, Word("a"))]);
    }

    #[test]
    fn line_feeds_and_spaces() {
        assert_eq!(lines("a\n b", WhiteSpace::Pre), ["a", " b"]);
        assert_eq!(lines("a\n", WhiteSpace::PreLine), ["a", ""]);
        assert_eq!(lines("a\n  b", WhiteSpace::NoWrap), ["a b"]);
        assert_eq!(lines("a\n  b", WhiteSpace::Normal), ["a\n  b"]);
    }

    #[test]
    fn tabs_reach_the_next_stop() {
        let mut column = 2;
        let expanded = expand_tabs("a\tb\t", WhiteSpace::Pre, &mut column);
        assert_eq!(expanded, "a     b       ");
        assert_eq!(column, 16);
    }
}
