//! Places inside a word where a line can end.
//!
//! Chinese and Japanese have no spaces between words, so lines can end between
//! most characters. The exceptions keep punctuation next to what it belongs to.
//! This covers the part of UAX #14 that matters for text without spaces.

/// Stands for an atomic inline box.
pub(super) const OBJECT: char = '\u{fffc}';

/// Decides whether a line can end between two parts of inline content.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BreakState {
    /// The last character, and whether its text wraps.
    last: Option<(char, bool)>,
    /// White space after it, and whether a line can end there.
    space: Option<bool>,
}

impl BreakState {
    /// Add white space, or another place where a line can end if `wraps`.
    pub(super) fn add_space(&mut self, wraps: bool) {
        self.space = Some(self.space.unwrap_or(false) || wraps);
    }

    pub(super) fn add_text(&mut self, last: char, wraps: bool) {
        *self = Self {
            last: Some((last, wraps)),
            space: None,
        };
    }

    /// Whether a line can end in front of text that starts with `first`.
    pub(super) fn allows(&self, first: char, wraps: bool) -> bool {
        if let Some(breaks) = self.space {
            return breaks;
        }
        self.last.is_none_or(|(last, last_wraps)| {
            let is_object = last == OBJECT || first == OBJECT;
            last_wraps
                && wraps
                && if is_object {
                    !is_joiner(last) && !is_joiner(first)
                } else {
                    can_break(last, first)
                }
        })
    }
}

/// Split a word, which contains no white space, where a line can end.
pub(super) fn segments(word: &str) -> impl Iterator<Item = &str> {
    let mut rest = word;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = if rest.is_ascii() {
            rest.len()
        } else {
            first_segment_len(rest)
        };
        let (segment, after) = rest.split_at(end);
        rest = after;
        Some(segment)
    })
}

fn first_segment_len(text: &str) -> usize {
    let mut before = None;
    for (index, ch) in text.char_indices() {
        if before.is_some_and(|before| can_break(before, ch)) {
            return index;
        }
        before = Some(ch);
    }
    text.len()
}

fn can_break(before: char, after: char) -> bool {
    // Two of these form a flag.
    let is_flag = is_regional_indicator(before) && is_regional_indicator(after);
    (before == '\u{200b}' || breaks_around(before) || breaks_around(after))
        && !is_flag
        && !attaches_to_previous(after)
        && !attaches_to_next(before)
}

/// Characters that are words of their own: ideographs, kana, Hangul, full-width
/// forms, and emoji.
const fn breaks_around(ch: char) -> bool {
    matches!(
        ch,
        '\u{2e80}'..='\u{a4cf}'
            | '\u{ac00}'..='\u{d7a3}'
            | '\u{f900}'..='\u{faff}'
            | '\u{fe30}'..='\u{fe4f}'
            | '\u{ff01}'..='\u{ffe6}'
            | '\u{1f000}'..='\u{1faff}'
            | '\u{20000}'..='\u{3fffd}'
    )
}

const fn is_regional_indicator(ch: char) -> bool {
    matches!(ch, '\u{1f1e6}'..='\u{1f1ff}')
}

/// Punctuation that cannot start a line.
const CLOSING: &str = "!%),./:;?]}-\"'¢°»’”›…‰′″‼⁇⁈⁉℃、。々〉》」』】〕〗〙〛〜〞〟〻゠・ヽヾゝゞ゛゜\
                       ！％），．：；？］｝｠｡｣､･";
/// Punctuation that cannot end a line.
const OPENING: &str = "([{\"'$#@£¥€«‘“‹〈《「『【〔〖〘〚〝＄（［｛｟｢￡￥";

fn attaches_to_previous(ch: char) -> bool {
    CLOSING.contains(ch)
        || is_joiner(ch)
        || matches!(
            ch,
            '\u{200b}'
                | '‐'..='—'
                // Marks that combine with the previous character.
                | '\u{300}'..='\u{36f}'
                | '\u{20e3}'
                | '\u{302a}'..='\u{302f}'
                | '\u{3099}'
                | '\u{309a}'
                // Variants, skin tones, and tags of emoji.
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{1f3fb}'..='\u{1f3ff}'
                | '\u{e0020}'..='\u{e007f}'
                | '\u{e0100}'..='\u{e01ef}'
        )
}

fn attaches_to_next(ch: char) -> bool {
    OPENING.contains(ch) || is_joiner(ch)
}

/// Characters that keep both sides together.
const fn is_joiner(ch: char) -> bool {
    matches!(
        ch,
        '\u{a0}' | '\u{200d}' | '\u{202f}' | '\u{2060}' | '\u{feff}'
    )
}

#[cfg(test)]
mod tests {
    use super::segments;

    #[test]
    fn splits_text_without_spaces() {
        for (word, expected) in [
            ("", ""),
            ("well-known", "well-known"),
            ("café", "café"),
            ("中文字", "中|文|字"),
            ("用Rust写", "用|Rust|写"),
            ("「你好」，世界。", "「你|好」，|世|界。"),
            ("（abc）", "（abc）"),
            ("第1.5版", "第|1.5|版"),
            ("“好”吗？", "“好”|吗？"),
            ("が\u{3099}ー", "が\u{3099}|ー"),
            ("😀😀", "😀|😀"),
            ("👍\u{1f3fd}👩\u{200d}💻", "👍\u{1f3fd}|👩\u{200d}💻"),
            ("🇮🇩", "🇮🇩"),
            ("ä\u{200b}b", "ä\u{200b}|b"),
            ("中\u{a0}文", "中\u{a0}文"),
        ] {
            let split: Vec<&str> = segments(word).collect();
            assert_eq!(split.join("|"), expected);
        }
    }
}
