//! Places inside a word where a line can end.
//!
//! Chinese and Japanese have no spaces between words, so lines can end between
//! most characters. The exceptions keep punctuation next to what it belongs to.
//! This covers the part of UAX #14 that matters for text without spaces.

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
    if attaches_to_previous(after) || attaches_to_next(before) {
        return false;
    }
    // Two of these form a flag.
    if is_regional_indicator(before) && is_regional_indicator(after) {
        return false;
    }
    before == '\u{200b}' || breaks_around(before) || breaks_around(after)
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

/// Closing punctuation, marks, and joiners, which cannot start a line.
const fn attaches_to_previous(ch: char) -> bool {
    matches!(
        ch,
        '!' | '%' | ')' | ',' | '.' | '/' | ':' | ';' | '?' | ']' | '}' | '-' | '"' | '\''
            | '\u{a0}' | '¢' | '°' | '»'
            | '\u{300}'..='\u{36f}'
            | '\u{200b}' | '\u{200d}' | '\u{2060}' | '\u{202f}' | '\u{feff}'
            | '‐'..='—' | '’' | '”' | '…' | '‰' | '′' | '″' | '›' | '‼' | '⁇'..='⁉'
            | '\u{20e3}' | '℃'
            | '、' | '。' | '々' | '〉' | '》' | '」' | '』' | '】' | '〕' | '〗' | '〙' | '〛'
            | '〜' | '〞' | '〟' | '\u{302a}'..='\u{302f}' | '〻'
            | '\u{3099}'..='゠' | '・' | 'ヽ' | 'ヾ'
            | '\u{fe00}'..='\u{fe0f}'
            | '！' | '％' | '）' | '，' | '．' | '：' | '；' | '？' | '］' | '｝' | '｠' | '｡'
            | '｣' | '､' | '･'
            | '\u{1f3fb}'..='\u{1f3ff}'
            | '\u{e0020}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}'
    )
}

/// Opening punctuation and joiners, which cannot end a line.
const fn attaches_to_next(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '"' | '\'' | '$' | '#' | '@' | '£' | '¥' | '€' | '«' | '\u{a0}'
            | '\u{200d}' | '\u{2060}' | '\u{202f}' | '\u{feff}'
            | '‘' | '“' | '‹'
            | '〈' | '《' | '「' | '『' | '【' | '〔' | '〖' | '〘' | '〚' | '〝'
            | '＄' | '（' | '［' | '｛' | '｟' | '｢' | '￡' | '￥'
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
