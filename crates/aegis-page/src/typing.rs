//! What keys do in a page after its scripts learned about them: they change texts,
//! move the text cursor or the focus, and scroll.

use std::ops::Range;

use aegis_dom::{ControlKind, Document, NodeId, TextSelection};
use aegis_ipc::page::{Key, KeyPress};
use aegis_renderer::CursorMove;
use aegis_style::Display;
use aegis_webapi::KeyPress as ScriptKey;

use crate::process::OpenPage;
use crate::view::scroll_to_node;

/// Characters that the user can type before the page answers.
const MAX_TYPED_CHARS: usize = 1_000;
/// What an arrow key scrolls.
const LINE_PIXELS: f32 = 48.0;
/// The part of the viewport that Page Down scrolls.
const PAGE_PART: f32 = 0.9;

/// A change to the text around the cursor.
#[derive(Clone, Copy)]
enum Edit<'a> {
    /// Replace the selection.
    Insert(&'a str),
    /// Remove the selection, or what is before the cursor.
    Before { word: bool },
    /// Remove the selection, or what is behind the cursor.
    Behind { word: bool },
}

impl OpenPage {
    /// The user pressed and released a key.
    pub(crate) fn press(&mut self, press: &KeyPress) {
        let letter;
        let (key, code, key_code) = match press.key {
            Key::Enter => ("Enter", "Enter", 13),
            Key::Tab => ("Tab", "Tab", 9),
            Key::Space => (" ", "Space", 32),
            Key::Backspace => ("Backspace", "Backspace", 8),
            Key::Delete => ("Delete", "Delete", 46),
            Key::Escape => ("Escape", "Escape", 27),
            Key::Left => ("ArrowLeft", "ArrowLeft", 37),
            Key::Right => ("ArrowRight", "ArrowRight", 39),
            Key::Up => ("ArrowUp", "ArrowUp", 38),
            Key::Down => ("ArrowDown", "ArrowDown", 40),
            Key::Home => ("Home", "Home", 36),
            Key::End => ("End", "End", 35),
            Key::PageUp => ("PageUp", "PageUp", 33),
            Key::PageDown => ("PageDown", "PageDown", 34),
            Key::Letter(ch) => {
                let upper = ch.to_ascii_uppercase();
                let shown = if press.shift { upper } else { ch };
                letter = (shown.to_string(), format!("Key{upper}"));
                (letter.0.as_str(), letter.1.as_str(), u32::from(upper))
            }
        };
        let script_key = ScriptKey {
            key,
            code,
            key_code,
            shift: press.shift,
            control: press.control,
            alt: press.alt,
            is_repeated: press.is_repeated,
        };
        if !self.with_scripts(|context| context.press_key(&script_key, true)) {
            self.use_key(press);
        }
        self.with_scripts(|context| context.press_key(&script_key, false));
    }

    /// The user typed characters. Scripts see the keys for them one by one.
    pub(crate) fn type_text(&mut self, text: &str) {
        for ch in text.chars().take(MAX_TYPED_CHARS) {
            let key = ch.to_string();
            let upper = ch.to_ascii_uppercase();
            let (code, key_code) = match ch {
                ' ' => ("Space".to_owned(), 32),
                'a'..='z' | 'A'..='Z' => (format!("Key{upper}"), u32::from(upper)),
                '0'..='9' => (format!("Digit{ch}"), u32::from(ch)),
                _ => (String::new(), 0),
            };
            let script_key = ScriptKey {
                key: &key,
                code: &code,
                key_code,
                shift: ch.is_uppercase(),
                control: false,
                alt: false,
                is_repeated: false,
            };
            if !self.with_scripts(|context| context.press_key(&script_key, true)) {
                self.edit(Edit::Insert(&key), "insertText");
            }
            self.with_scripts(|context| context.press_key(&script_key, false));
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.edit(Edit::Insert(text), "insertFromPaste");
    }

    /// Hand over the selected text of a form control.
    pub(crate) fn copy(&mut self, cut: bool) {
        let Some((node, kind)) = self.focused_text() else {
            return;
        };
        let Some(document) = self.surface.renderer.document() else {
            return;
        };
        let selection = document.text_selection(node);
        if selection.is_empty() || kind == ControlKind::Password {
            return;
        }
        let text = document.control_text(node);
        let text = text[selection.start()..selection.end()].to_owned();
        self.copied = Some(crate::limit_text(&text));
        if cut {
            self.edit(Edit::Insert(""), "deleteByCut");
        }
    }

    /// The text control that has the focus.
    fn focused_text(&self) -> Option<(NodeId, ControlKind)> {
        let document = self.surface.renderer.document()?;
        let node = document.focus()?.node;
        let kind = document.control_kind(node).filter(|it| it.has_text())?;
        Some((node, kind))
    }

    fn use_key(&mut self, press: &KeyPress) {
        if press.key == Key::Tab && !press.control && !press.alt {
            self.step_focus(press.shift);
            return;
        }
        if press.alt {
            return;
        }
        let is_page_key = matches!(press.key, Key::PageUp | Key::PageDown);
        let Some((node, kind)) = self.focused_text().filter(|_| !is_page_key) else {
            self.scroll(press);
            return;
        };
        let word = press.control;
        match press.key {
            Key::Enter if kind == ControlKind::TextArea => {
                self.edit(Edit::Insert("\n"), "insertLineBreak");
                return;
            }
            Key::Space if !press.control => {
                self.edit(Edit::Insert(" "), "insertText");
                return;
            }
            Key::Backspace => {
                let name = if word {
                    "deleteWordBackward"
                } else {
                    "deleteContentBackward"
                };
                self.edit(Edit::Before { word }, name);
                return;
            }
            Key::Delete => {
                let name = if word {
                    "deleteWordForward"
                } else {
                    "deleteContentForward"
                };
                self.edit(Edit::Behind { word }, name);
                return;
            }
            _ => {}
        }
        let Some(document) = self.surface.renderer.document() else {
            return;
        };
        let text = document.control_text(node);
        let selection = document.text_selection(node);
        let is_collapsed = selection.is_empty() || press.shift || word;
        let by_line = |step| {
            self.surface
                .renderer
                .move_text_cursor(node, selection.cursor, step)
        };
        let place = match press.key {
            Key::Letter('a') if press.control => {
                let all = TextSelection {
                    anchor: 0,
                    cursor: text.len(),
                };
                self.select(node, all);
                return;
            }
            Key::Left if !is_collapsed => Some(selection.start()),
            Key::Right if !is_collapsed => Some(selection.end()),
            Key::Left => Some(before(&text, selection.cursor, word)),
            Key::Right => Some(behind(&text, selection.cursor, word)),
            Key::Home if press.control => Some(0),
            Key::End if press.control => Some(text.len()),
            Key::Home => by_line(CursorMove::LineStart),
            Key::End => by_line(CursorMove::LineEnd),
            Key::Up => by_line(CursorMove::Up),
            Key::Down => by_line(CursorMove::Down),
            _ => None,
        };
        if let Some(cursor) = place {
            let anchor = if press.shift {
                selection.anchor
            } else {
                cursor
            };
            self.select(node, TextSelection { anchor, cursor });
        }
    }

    fn scroll(&mut self, press: &KeyPress) {
        let viewport = self.surface.renderer.viewport();
        let page = viewport.height * PAGE_PART;
        let (dx, dy) = match press.key {
            Key::Home | Key::End => {
                let x = self
                    .surface
                    .renderer
                    .layout()
                    .map_or(0.0, |it| it.viewport_scroll().x);
                let y = if press.key == Key::Home {
                    0.0
                } else {
                    f32::MAX
                };
                self.surface.renderer.scroll_viewport_to(x, y);
                return;
            }
            Key::Up => (0.0, -LINE_PIXELS),
            Key::Down => (0.0, LINE_PIXELS),
            Key::Left => (-LINE_PIXELS, 0.0),
            Key::Right => (LINE_PIXELS, 0.0),
            Key::PageUp => (0.0, -page),
            Key::PageDown => (0.0, page),
            Key::Space if press.shift => (0.0, -page),
            Key::Space => (0.0, page),
            _ => return,
        };
        // Pages often scroll an element that fills them.
        let (x, y) = (viewport.width / 2.0, viewport.height / 2.0);
        self.surface.renderer.scroll_at(x, y, dx, dy);
    }

    fn select(&mut self, node: NodeId, selection: TextSelection) {
        if let Some(document) = self.surface.renderer.document_mut() {
            document.set_text_selection(node, selection);
        }
    }

    /// Change the text that has the focus, unless a script prevents it.
    fn edit(&mut self, edit: Edit<'_>, input_type: &str) {
        let Some((node, kind)) = self.focused_text() else {
            return;
        };
        let document = self.surface.renderer.document();
        if !document.is_some_and(|document| document.is_editable(node)) {
            return;
        }
        let data = match edit {
            Edit::Insert(text) if !text.is_empty() && text != "\n" => Some(text),
            _ => None,
        };
        if self.with_scripts(|context| context.before_edit(input_type, data)) {
            return;
        }
        // A script can have changed everything.
        let is_same = self.focused_text() == Some((node, kind));
        let Some(document) = self.surface.renderer.document_mut().filter(|_| is_same) else {
            return;
        };
        let text = document.control_text(node);
        let selection = document.text_selection(node);
        let selected = selection.start()..selection.end();
        let (range, inserted) = match edit {
            Edit::Insert(inserted) => {
                let limit = max_length(document, node)
                    .map(|max| max.saturating_sub(units(&text) - units(&text[selected.clone()])));
                (selected, fitting(inserted, kind, limit))
            }
            _ if !selected.is_empty() => (selected, String::new()),
            Edit::Before { word } => {
                let start = before(&text, selection.cursor, word);
                (start..selection.cursor, String::new())
            }
            Edit::Behind { word } => {
                let end = behind(&text, selection.cursor, word);
                (selection.cursor..end, String::new())
            }
        };
        if range.is_empty() && inserted.is_empty() {
            return;
        }
        let cursor = range.start + inserted.len();
        document.set_control_text(node, &replaced(&text, range, &inserted));
        document.set_text_selection(node, TextSelection::at(cursor));
        self.with_scripts(|context| context.after_edit(input_type, data));
    }

    /// Move the focus to the next element that can have it, or back.
    fn step_focus(&mut self, is_back: bool) {
        let Some(document) = self.surface.renderer.document() else {
            return;
        };
        let current = document.focus().map(|focus| focus.node);
        let nodes = document.descendants(document.root()).into_iter().flatten();
        let mut stops: Vec<NodeId> = nodes
            .filter(|&node| {
                Some(node) == current || (document.is_tab_stop(node) && self.is_visible(node))
            })
            .collect();
        if is_back {
            stops.reverse();
        }
        let position = stops.iter().position(|&node| Some(node) == current);
        let next = position.map_or(0, |position| position + 1);
        let next = stops.get(next).or(stops.first()).copied();
        let Some(next) = next else {
            return;
        };
        self.with_scripts(|context| context.move_focus(Some(next)));
        if let Some((node, _)) = self.focused_text().filter(|&(node, _)| node == next)
            && let Some(document) = self.surface.renderer.document_mut()
        {
            let cursor = document.control_text(node).len();
            document.set_text_selection(node, TextSelection { anchor: 0, cursor });
        }
        let viewport = self.surface.renderer.viewport();
        let is_hidden = self
            .surface
            .renderer
            .element_area(next)
            .is_some_and(|area| area.y < 0.0 || area.bottom() > viewport.height);
        if is_hidden {
            scroll_to_node(&mut self.surface.renderer, next);
        }
    }

    /// Whether an element is on the page at all.
    fn is_visible(&self, node: NodeId) -> bool {
        let (Some(document), Some(styles)) = (
            self.surface.renderer.document(),
            self.surface.renderer.styles(),
        ) else {
            return false;
        };
        let is_shown = |node| {
            let style = styles.get(node);
            style.is_none_or(|style| style.display != Display::None)
        };
        styles.get(node).is_some_and(|style| style.visible)
            && is_shown(node)
            && document
                .ancestors(node)
                .is_ok_and(|mut ancestors| ancestors.all(is_shown))
    }
}

/// Length as scripts and the `maxlength` attribute count it.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn max_length(document: &Document, node: NodeId) -> Option<usize> {
    let length = document.attribute(node, "maxlength").ok()??;
    length.trim().parse().ok()
}

/// The part of a new text that a control takes.
fn fitting(text: &str, kind: ControlKind, limit: Option<usize>) -> String {
    let text = if kind == ControlKind::TextArea {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.replace(['\r', '\n'], "")
    };
    let mut left = limit.unwrap_or(usize::MAX);
    let fits = |ch: &char| {
        let rest = left.checked_sub(ch.len_utf16());
        left = rest.unwrap_or(0);
        rest.is_some()
    };
    text.chars().take_while(fits).collect()
}

fn replaced(text: &str, range: Range<usize>, inserted: &str) -> String {
    [&text[..range.start], inserted, &text[range.end..]].concat()
}

/// Characters that belong to the one before them.
const fn is_attached(ch: char) -> bool {
    matches!(
        ch,
        '\u{300}'..='\u{36f}'
            | '\u{610}'..='\u{61a}'
            | '\u{64b}'..='\u{65f}'
            | '\u{200d}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{1f3fb}'..='\u{1f3ff}'
    )
}

/// The place one character or word before another place.
fn before(text: &str, place: usize, word: bool) -> usize {
    let text = &text[..place];
    if word {
        let end = text.trim_end_matches(|ch: char| !ch.is_alphanumeric());
        return end.trim_end_matches(char::is_alphanumeric).len();
    }
    let mut letters = text.char_indices().rev().peekable();
    while let Some((start, ch)) = letters.next() {
        // A joiner connects the characters on both of its sides.
        let is_joined = letters.peek().is_some_and(|&(_, ch)| ch == '\u{200d}');
        if !is_attached(ch) && !is_joined {
            return start;
        }
    }
    0
}

/// The place one character or word behind another place.
fn behind(text: &str, place: usize, word: bool) -> usize {
    let rest = &text[place..];
    if word {
        let end = rest.trim_start_matches(char::is_alphanumeric);
        let end = end.trim_start_matches(|ch: char| !ch.is_alphanumeric());
        return text.len() - end.len();
    }
    let mut previous = None;
    for (start, ch) in rest.char_indices() {
        if start > 0 && !is_attached(ch) && previous != Some('\u{200d}') {
            return place + start;
        }
        previous = Some(ch);
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_keep_characters_whole() {
        // A letter with an accent, and a family of three.
        let text = "ae\u{301}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}b";
        let mut places = vec![0];
        while places[places.len() - 1] < text.len() {
            places.push(behind(text, places[places.len() - 1], false));
        }
        assert_eq!(places, [0, 1, 4, 22, 23]);
        for pair in places.windows(2) {
            assert_eq!(before(text, pair[1], false), pair[0]);
        }
        assert_eq!(before(text, 0, false), 0);
    }

    #[test]
    fn steps_over_words_stop_at_their_start() {
        let text = "one, two three";
        assert_eq!(behind(text, 0, true), 5);
        assert_eq!(behind(text, 9, true), 14);
        assert_eq!(before(text, 14, true), 9);
        assert_eq!(before(text, 5, true), 0);
    }

    #[test]
    fn inserted_text_fits_the_control() {
        let limit = Some(3);
        assert_eq!(fitting("a\r\nb", ControlKind::Text, None), "ab");
        assert_eq!(fitting("a\r\nb", ControlKind::TextArea, None), "a\nb");
        assert_eq!(fitting("abcd", ControlKind::Text, limit), "abc");
        // Counts as two.
        assert_eq!(fitting("ab\u{1f600}c", ControlKind::Text, limit), "ab");
        assert_eq!(replaced("abcd", 1..3, "x"), "axd");
    }
}
