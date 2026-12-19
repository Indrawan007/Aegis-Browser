//! State-machine HTML tokenizer.
//!
//! The tokenizer is incremental: bytes or `&str` chunks may be fed in
//! arbitrary pieces, including in the middle of tags, character references,
//! comments, and UTF-8 code points (when using the byte decoder in the crate
//! root). It never rejects input; malformed markup only affects which tokens
//! are produced.

use std::collections::VecDeque;

use crate::entities::{ENTITIES, MAX_ENTITY_LEN, numeric_char};

/// A single attribute on a tag token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenAttribute {
    pub name: String,
    pub value: String,
}

/// Tokens emitted by the tokenizer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Doctype {
        name: Option<String>,
        public_id: Option<String>,
        system_id: Option<String>,
        force_quirks: bool,
    },
    StartTag {
        name: String,
        attributes: Vec<TokenAttribute>,
        self_closing: bool,
    },
    EndTag {
        name: String,
    },
    Comment(String),
    Characters(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextKind {
    Rcdata,
    Rawtext,
}

impl TextKind {
    const fn state(self) -> State {
        match self {
            Self::Rcdata => State::Rcdata,
            Self::Rawtext => State::Rawtext,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Data,
    Rcdata,
    Rawtext,
    Plaintext,
    TagOpen,
    EndTagOpen,
    TagName,
    TextLessThanSign(TextKind),
    TextEndTagOpen(TextKind),
    TextEndTagName(TextKind),
    BeforeAttributeName,
    AttributeName,
    AfterAttributeName,
    BeforeAttributeValue,
    AttributeValueDoubleQuoted,
    AttributeValueSingleQuoted,
    AttributeValueUnquoted,
    AfterAttributeValueQuoted,
    SelfClosingStartTag,
    MarkupDeclarationOpen,
    BogusComment,
    CommentStart,
    CommentStartDash,
    Comment,
    CommentEndDash,
    CommentEnd,
    CommentEndBang,
    Doctype,
    BeforeDoctypeName,
    DoctypeName,
    AfterDoctypeName,
    AfterDoctypePublicKeyword,
    BeforeDoctypePublicIdentifier,
    DoctypePublicIdentifierDoubleQuoted,
    DoctypePublicIdentifierSingleQuoted,
    AfterDoctypePublicIdentifier,
    BetweenDoctypePublicAndSystemIdentifiers,
    AfterDoctypeSystemKeyword,
    BeforeDoctypeSystemIdentifier,
    DoctypeSystemIdentifierDoubleQuoted,
    DoctypeSystemIdentifierSingleQuoted,
    AfterDoctypeSystemIdentifier,
    BogusDoctype,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Progress,
    NeedInput,
}

#[derive(Clone, Debug, Default)]
struct TagBuilder {
    name: String,
    is_end: bool,
    attributes: Vec<TokenAttribute>,
    current_attribute: Option<TokenAttribute>,
    self_closing: bool,
}

impl TagBuilder {
    fn start_attribute(&mut self) {
        self.finalize_attribute();
        self.current_attribute = Some(TokenAttribute {
            name: String::new(),
            value: String::new(),
        });
    }

    fn finalize_attribute(&mut self) {
        if let Some(attribute) = self.current_attribute.take() {
            let duplicate = self
                .attributes
                .iter()
                .any(|existing| existing.name == attribute.name);
            if !attribute.name.is_empty() && !duplicate {
                self.attributes.push(attribute);
            }
        }
    }

    fn append_name(&mut self, ch: char) {
        if let Some(attribute) = &mut self.current_attribute {
            attribute.name.push(ch);
        }
    }

    fn append_value(&mut self, ch: char) {
        if let Some(attribute) = &mut self.current_attribute {
            attribute.value.push(ch);
        }
    }

    fn append_value_str(&mut self, text: &str) {
        if let Some(attribute) = &mut self.current_attribute {
            attribute.value.push_str(text);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct DoctypeBuilder {
    name: Option<String>,
    public_id: Option<String>,
    system_id: Option<String>,
    force_quirks: bool,
}

enum CharRef {
    Decoded(String),
    NotAReference,
    NeedMore,
}

/// Incremental HTML tokenizer.
#[derive(Clone, Debug)]
pub struct Tokenizer {
    input: VecDeque<char>,
    state: State,
    done: bool,
    eof_emitted: bool,
    skip_next_lf: bool,
    tag: Option<TagBuilder>,
    temp: String,
    pending_chars: String,
    out: VecDeque<Token>,
    last_start_tag_name: String,
    doctype: Option<DoctypeBuilder>,
}

impl Default for Tokenizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Tokenizer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            input: VecDeque::new(),
            state: State::Data,
            done: false,
            eof_emitted: false,
            skip_next_lf: false,
            tag: None,
            temp: String::new(),
            pending_chars: String::new(),
            out: VecDeque::new(),
            last_start_tag_name: String::new(),
            doctype: None,
        }
    }

    /// Feed decoded input. Newlines are normalized (`\r\n` and `\r` become
    /// `\n`) across chunk boundaries.
    pub fn feed_str(&mut self, chunk: &str) {
        if self.done {
            return;
        }
        for ch in chunk.chars() {
            if self.skip_next_lf {
                self.skip_next_lf = false;
                if ch == '\n' {
                    continue;
                }
            }
            if ch == '\r' {
                self.input.push_back('\n');
                self.skip_next_lf = true;
            } else {
                self.input.push_back(ch);
            }
        }
    }

    /// Signal end of input. Calling this more than once is harmless.
    pub fn finish(&mut self) {
        self.done = true;
    }

    /// Produce the next token, or `None` when more input is needed or input
    /// has ended and all tokens were drained.
    pub fn next_token(&mut self) -> Option<Token> {
        loop {
            if let Some(token) = self.out.pop_front() {
                return Some(token);
            }
            if self.eof_emitted && self.input.is_empty() {
                return None;
            }
            match self.step() {
                Step::Progress => {}
                Step::NeedInput => {
                    if !self.pending_chars.is_empty() {
                        self.flush_chars();
                    } else {
                        return None;
                    }
                }
            }
        }
    }

    pub(crate) fn set_rcdata(&mut self) {
        self.state = State::Rcdata;
    }

    pub(crate) fn set_rawtext(&mut self) {
        self.state = State::Rawtext;
    }

    pub(crate) fn set_plaintext(&mut self) {
        self.state = State::Plaintext;
    }

    fn flush_chars(&mut self) {
        if !self.pending_chars.is_empty() {
            let text = std::mem::take(&mut self.pending_chars);
            self.out.push_back(Token::Characters(text));
        }
    }

    fn emit_comment(&mut self) {
        self.flush_chars();
        let data = std::mem::take(&mut self.temp);
        self.out.push_back(Token::Comment(data));
        self.state = State::Data;
    }

    fn emit_doctype(&mut self) {
        self.flush_chars();
        let builder = self.doctype.take().unwrap_or_default();
        self.out.push_back(Token::Doctype {
            name: builder.name,
            public_id: builder.public_id,
            system_id: builder.system_id,
            force_quirks: builder.force_quirks,
        });
        self.state = State::Data;
    }

    fn emit_current_tag(&mut self) {
        let Some(mut tag) = self.tag.take() else {
            self.state = State::Data;
            return;
        };
        tag.finalize_attribute();
        self.flush_chars();
        if tag.is_end {
            self.out.push_back(Token::EndTag { name: tag.name });
        } else {
            self.last_start_tag_name = tag.name.clone();
            self.out.push_back(Token::StartTag {
                name: tag.name,
                attributes: tag.attributes,
                self_closing: tag.self_closing,
            });
        }
        self.state = State::Data;
    }

    fn begin_tag(&mut self, is_end: bool) {
        self.tag = Some(TagBuilder {
            is_end,
            ..TagBuilder::default()
        });
        self.temp.clear();
    }

    fn tag_mut(&mut self) -> &mut TagBuilder {
        self.tag.get_or_insert_with(TagBuilder::default)
    }

    fn append_tag_name(&mut self, ch: char) {
        self.tag_mut().name.push(ch);
    }

    fn doctype_mut(&mut self) -> &mut DoctypeBuilder {
        self.doctype.get_or_insert_with(DoctypeBuilder::default)
    }

    fn push_doctype_name(&mut self, ch: char) {
        self.doctype_mut()
            .name
            .get_or_insert_with(String::new)
            .push(ch);
    }

    fn push_public_id(&mut self, ch: char) {
        self.doctype_mut()
            .public_id
            .get_or_insert_with(String::new)
            .push(ch);
    }

    fn push_system_id(&mut self, ch: char) {
        self.doctype_mut()
            .system_id
            .get_or_insert_with(String::new)
            .push(ch);
    }

    fn is_appropriate_end_tag(&self) -> bool {
        self.tag.as_ref().is_some_and(|tag| {
            tag.is_end
                && !self.last_start_tag_name.is_empty()
                && tag.name == self.last_start_tag_name
        })
    }

    fn emit_text_end_tag_fallback(&mut self, kind: TextKind) {
        self.pending_chars.push('<');
        self.pending_chars.push('/');
        self.pending_chars.push_str(&self.temp);
        self.temp.clear();
        self.tag = None;
        self.state = kind.state();
    }

    fn attribute_char_ref(&mut self) -> Step {
        match self.resolve_char_ref(true) {
            CharRef::Decoded(text) => {
                self.tag_mut().append_value_str(&text);
                Step::Progress
            }
            CharRef::NotAReference => {
                self.tag_mut().append_value('&');
                Step::Progress
            }
            CharRef::NeedMore => Step::NeedInput,
        }
    }

    fn resolve_char_ref(&mut self, in_attribute: bool) -> CharRef {
        // Called with '&' at the front of the input queue.
        let Some(second) = self.input.get(1).copied() else {
            return if self.done {
                self.input.pop_front();
                CharRef::NotAReference
            } else {
                CharRef::NeedMore
            };
        };
        if second == '#' {
            self.resolve_numeric_char_ref(in_attribute)
        } else {
            self.resolve_named_char_ref(in_attribute)
        }
    }

    fn pop_amp(&mut self) -> CharRef {
        self.input.pop_front();
        CharRef::NotAReference
    }

    fn resolve_numeric_char_ref(&mut self, in_attribute: bool) -> CharRef {
        // input[0] == '&', input[1] == '#'
        let mut cursor = 2usize;
        let mut hex = false;
        let Some(&maybe_x) = self.input.get(cursor) else {
            return if self.done {
                self.pop_amp()
            } else {
                CharRef::NeedMore
            };
        };
        if maybe_x == 'x' || maybe_x == 'X' {
            hex = true;
            cursor += 1;
            if self.input.get(cursor).is_none() {
                return if self.done {
                    self.pop_amp()
                } else {
                    CharRef::NeedMore
                };
            }
        }

        let mut value: u32 = 0;
        let mut saw_digit = false;
        while let Some(&ch) = self.input.get(cursor) {
            let Some(digit) = ch.to_digit(if hex { 16 } else { 10 }) else {
                break;
            };
            saw_digit = true;
            let base = if hex { 16 } else { 10 };
            value = value
                .saturating_mul(base)
                .saturating_add(digit)
                .min(0x11_0000);
            cursor += 1;
        }

        if !saw_digit {
            if !self.done && cursor == self.input.len() {
                return CharRef::NeedMore;
            }
            return self.pop_amp();
        }
        if !self.done && cursor == self.input.len() {
            // Digits may continue in the next chunk.
            return CharRef::NeedMore;
        }

        let has_semicolon = self.input.get(cursor) == Some(&';');
        if !has_semicolon && in_attribute {
            if let Some(&next) = self.input.get(cursor) {
                if next.is_ascii_alphanumeric() || next == '=' {
                    return self.pop_amp();
                }
            }
        }

        let consume = cursor + usize::from(has_semicolon);
        for _ in 0..consume {
            self.input.pop_front();
        }
        CharRef::Decoded(numeric_char(value).to_string())
    }

    fn resolve_named_char_ref(&mut self, in_attribute: bool) -> CharRef {
        let window: Vec<char> = self
            .input
            .iter()
            .skip(1)
            .take(MAX_ENTITY_LEN)
            .copied()
            .collect();
        let available = window.len();

        if !self.done && available < MAX_ENTITY_LEN {
            let could_extend = ENTITIES.iter().any(|(pattern, _)| {
                pattern.len() > available
                    && pattern
                        .chars()
                        .zip(window.iter())
                        .all(|(expected, actual)| expected == *actual)
            });
            if could_extend {
                return CharRef::NeedMore;
            }
        }

        let mut best: Option<(&str, &str)> = None;
        for &(pattern, value) in ENTITIES {
            if pattern.len() <= available
                && pattern
                    .chars()
                    .zip(window.iter())
                    .all(|(expected, actual)| expected == *actual)
                && best.is_none_or(|(best_pattern, _)| pattern.len() > best_pattern.len())
            {
                best = Some((pattern, value));
            }
        }

        let Some((pattern, value)) = best else {
            return self.pop_amp();
        };

        let has_semicolon = pattern.ends_with(';');
        if in_attribute && !has_semicolon {
            if let Some(&next) = self.input.get(1 + pattern.len()) {
                if next.is_ascii_alphanumeric() || next == '=' {
                    return self.pop_amp();
                }
            }
        }

        let consume = 1 + pattern.len();
        for _ in 0..consume {
            self.input.pop_front();
        }
        CharRef::Decoded(value.to_owned())
    }

    fn step(&mut self) -> Step {
        let Some(ch) = self.input.front().copied() else {
            if !self.done {
                return Step::NeedInput;
            }
            return self.handle_eof();
        };

        match self.state {
            State::Data => match ch {
                '&' => self.data_char_ref(),
                '<' => {
                    self.input.pop_front();
                    self.state = State::TagOpen;
                    Step::Progress
                }
                '\0' => {
                    self.input.pop_front();
                    self.pending_chars.push('\u{FFFD}');
                    Step::Progress
                }
                _ => {
                    self.input.pop_front();
                    self.pending_chars.push(ch);
                    Step::Progress
                }
            },
            State::Rcdata => match ch {
                '&' => self.text_char_ref(),
                '<' => {
                    self.input.pop_front();
                    self.state = State::TextLessThanSign(TextKind::Rcdata);
                    Step::Progress
                }
                '\0' => {
                    self.input.pop_front();
                    self.pending_chars.push('\u{FFFD}');
                    Step::Progress
                }
                _ => {
                    self.input.pop_front();
                    self.pending_chars.push(ch);
                    Step::Progress
                }
            },
            State::Rawtext => match ch {
                '<' => {
                    self.input.pop_front();
                    self.state = State::TextLessThanSign(TextKind::Rawtext);
                    Step::Progress
                }
                '\0' => {
                    self.input.pop_front();
                    self.pending_chars.push('\u{FFFD}');
                    Step::Progress
                }
                _ => {
                    self.input.pop_front();
                    self.pending_chars.push(ch);
                    Step::Progress
                }
            },
            State::Plaintext => {
                self.input.pop_front();
                self.pending_chars
                    .push(if ch == '\0' { '\u{FFFD}' } else { ch });
                Step::Progress
            }

            State::TagOpen => {
                if ch == '!' {
                    self.input.pop_front();
                    self.state = State::MarkupDeclarationOpen;
                } else if ch == '/' {
                    self.input.pop_front();
                    self.state = State::EndTagOpen;
                } else if ch.is_ascii_alphabetic() {
                    self.begin_tag(false);
                    self.state = State::TagName;
                } else if ch == '?' {
                    self.input.pop_front();
                    self.temp.clear();
                    self.temp.push('?');
                    self.state = State::BogusComment;
                } else {
                    self.pending_chars.push('<');
                    self.state = State::Data;
                }
                Step::Progress
            }
            State::EndTagOpen => {
                if ch.is_ascii_alphabetic() {
                    self.begin_tag(true);
                    self.state = State::TagName;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.state = State::Data;
                } else {
                    self.temp.clear();
                    self.state = State::BogusComment;
                }
                Step::Progress
            }
            State::TagName => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::BeforeAttributeName;
                } else if ch == '/' {
                    self.input.pop_front();
                    self.state = State::SelfClosingStartTag;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else if ch == '\0' {
                    self.input.pop_front();
                    self.append_tag_name('\u{FFFD}');
                } else {
                    self.input.pop_front();
                    self.append_tag_name(ch.to_ascii_lowercase());
                }
                Step::Progress
            }

            State::TextLessThanSign(kind) => {
                if ch == '/' {
                    self.input.pop_front();
                    self.temp.clear();
                    self.state = State::TextEndTagOpen(kind);
                } else {
                    self.pending_chars.push('<');
                    self.state = kind.state();
                }
                Step::Progress
            }
            State::TextEndTagOpen(kind) => {
                if ch.is_ascii_alphabetic() {
                    self.begin_tag(true);
                    self.state = State::TextEndTagName(kind);
                } else {
                    self.pending_chars.push('<');
                    self.pending_chars.push('/');
                    self.state = kind.state();
                }
                Step::Progress
            }
            State::TextEndTagName(kind) => {
                if ch.is_ascii_alphabetic() {
                    self.input.pop_front();
                    self.append_tag_name(ch.to_ascii_lowercase());
                    self.temp.push(ch);
                } else if self.is_appropriate_end_tag()
                    && (ch.is_ascii_whitespace() || ch == '/' || ch == '>')
                {
                    self.input.pop_front();
                    if ch.is_ascii_whitespace() {
                        self.state = State::BeforeAttributeName;
                    } else if ch == '/' {
                        self.state = State::SelfClosingStartTag;
                    } else {
                        self.emit_current_tag();
                    }
                } else {
                    self.emit_text_end_tag_fallback(kind);
                }
                Step::Progress
            }

            State::BeforeAttributeName => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '/' {
                    self.input.pop_front();
                    self.state = State::SelfClosingStartTag;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else if ch == '=' {
                    self.input.pop_front();
                    let tag = self.tag_mut();
                    tag.start_attribute();
                    tag.append_name('=');
                    self.state = State::AttributeName;
                } else {
                    self.tag_mut().start_attribute();
                    self.state = State::AttributeName;
                }
                Step::Progress
            }
            State::AttributeName => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::AfterAttributeName;
                } else if ch == '/' {
                    self.input.pop_front();
                    self.state = State::SelfClosingStartTag;
                } else if ch == '=' {
                    self.input.pop_front();
                    self.state = State::BeforeAttributeValue;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else if ch == '\0' {
                    self.input.pop_front();
                    self.tag_mut().append_name('\u{FFFD}');
                } else {
                    self.input.pop_front();
                    self.tag_mut().append_name(ch.to_ascii_lowercase());
                }
                Step::Progress
            }
            State::AfterAttributeName => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '/' {
                    self.input.pop_front();
                    self.state = State::SelfClosingStartTag;
                } else if ch == '=' {
                    self.input.pop_front();
                    self.state = State::BeforeAttributeValue;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else {
                    self.state = State::BeforeAttributeName;
                }
                Step::Progress
            }
            State::BeforeAttributeValue => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '"' {
                    self.input.pop_front();
                    self.state = State::AttributeValueDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.state = State::AttributeValueSingleQuoted;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else {
                    self.state = State::AttributeValueUnquoted;
                }
                Step::Progress
            }
            State::AttributeValueDoubleQuoted => {
                if ch == '"' {
                    self.input.pop_front();
                    self.state = State::AfterAttributeValueQuoted;
                } else if ch == '&' {
                    return self.attribute_char_ref();
                } else {
                    self.input.pop_front();
                    self.tag_mut()
                        .append_value(if ch == '\0' { '\u{FFFD}' } else { ch });
                }
                Step::Progress
            }
            State::AttributeValueSingleQuoted => {
                if ch == '\'' {
                    self.input.pop_front();
                    self.state = State::AfterAttributeValueQuoted;
                } else if ch == '&' {
                    return self.attribute_char_ref();
                } else {
                    self.input.pop_front();
                    self.tag_mut()
                        .append_value(if ch == '\0' { '\u{FFFD}' } else { ch });
                }
                Step::Progress
            }
            State::AttributeValueUnquoted => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.tag_mut().finalize_attribute();
                    self.state = State::BeforeAttributeName;
                } else if ch == '&' {
                    return self.attribute_char_ref();
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else {
                    self.input.pop_front();
                    self.tag_mut()
                        .append_value(if ch == '\0' { '\u{FFFD}' } else { ch });
                }
                Step::Progress
            }
            State::AfterAttributeValueQuoted => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.tag_mut().finalize_attribute();
                    self.state = State::BeforeAttributeName;
                } else if ch == '/' {
                    self.input.pop_front();
                    self.tag_mut().finalize_attribute();
                    self.state = State::SelfClosingStartTag;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_current_tag();
                } else {
                    self.tag_mut().finalize_attribute();
                    self.state = State::BeforeAttributeName;
                }
                Step::Progress
            }
            State::SelfClosingStartTag => {
                if ch == '>' {
                    self.input.pop_front();
                    self.tag_mut().self_closing = true;
                    self.emit_current_tag();
                } else {
                    self.state = State::BeforeAttributeName;
                }
                Step::Progress
            }

            State::MarkupDeclarationOpen => self.step_markup_declaration_open(),
            State::BogusComment => {
                if ch == '>' {
                    self.input.pop_front();
                    self.emit_comment();
                } else if ch == '\0' {
                    self.input.pop_front();
                    self.temp.push('\u{FFFD}');
                } else {
                    self.input.pop_front();
                    self.temp.push(ch);
                }
                Step::Progress
            }
            State::CommentStart => {
                if ch == '-' {
                    self.input.pop_front();
                    self.state = State::CommentStartDash;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_comment();
                } else {
                    self.state = State::Comment;
                }
                Step::Progress
            }
            State::CommentStartDash => {
                if ch == '-' {
                    self.input.pop_front();
                    self.state = State::CommentEnd;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_comment();
                } else {
                    self.temp.push('-');
                    self.state = State::Comment;
                }
                Step::Progress
            }
            State::Comment => {
                if ch == '-' {
                    self.input.pop_front();
                    self.state = State::CommentEndDash;
                } else {
                    self.input.pop_front();
                    self.temp.push(if ch == '\0' { '\u{FFFD}' } else { ch });
                }
                Step::Progress
            }
            State::CommentEndDash => {
                if ch == '-' {
                    self.input.pop_front();
                    self.state = State::CommentEnd;
                } else {
                    self.temp.push('-');
                    self.state = State::Comment;
                }
                Step::Progress
            }
            State::CommentEnd => {
                if ch == '>' {
                    self.input.pop_front();
                    self.emit_comment();
                } else if ch == '!' {
                    self.input.pop_front();
                    self.state = State::CommentEndBang;
                } else if ch == '-' {
                    self.input.pop_front();
                    self.temp.push('-');
                } else {
                    self.temp.push_str("--");
                    self.state = State::Comment;
                }
                Step::Progress
            }
            State::CommentEndBang => {
                if ch == '>' {
                    self.input.pop_front();
                    self.emit_comment();
                } else if ch == '-' {
                    self.input.pop_front();
                    self.temp.push_str("--!");
                    self.state = State::CommentEndDash;
                } else {
                    self.temp.push_str("--!");
                    self.state = State::Comment;
                }
                Step::Progress
            }

            State::Doctype => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::BeforeDoctypeName;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.doctype_mut().force_quirks = true;
                    self.emit_doctype();
                } else {
                    self.state = State::BeforeDoctypeName;
                }
                Step::Progress
            }
            State::BeforeDoctypeName => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '>' {
                    self.input.pop_front();
                    self.doctype_mut().force_quirks = true;
                    self.emit_doctype();
                } else {
                    self.input.pop_front();
                    let mapped = if ch == '\0' {
                        '\u{FFFD}'
                    } else {
                        ch.to_ascii_lowercase()
                    };
                    self.push_doctype_name(mapped);
                    self.state = State::DoctypeName;
                }
                Step::Progress
            }
            State::DoctypeName => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::AfterDoctypeName;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_doctype();
                } else {
                    self.input.pop_front();
                    let mapped = if ch == '\0' {
                        '\u{FFFD}'
                    } else {
                        ch.to_ascii_lowercase()
                    };
                    self.push_doctype_name(mapped);
                }
                Step::Progress
            }
            State::AfterDoctypeName => self.step_after_doctype_name(ch),
            State::AfterDoctypePublicKeyword => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::BeforeDoctypePublicIdentifier;
                } else if ch == '"' {
                    self.input.pop_front();
                    self.doctype_mut().public_id = Some(String::new());
                    self.state = State::DoctypePublicIdentifierDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.doctype_mut().public_id = Some(String::new());
                    self.state = State::DoctypePublicIdentifierSingleQuoted;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.doctype_mut().force_quirks = true;
                    self.emit_doctype();
                } else {
                    self.doctype_mut().force_quirks = true;
                    self.state = State::BogusDoctype;
                }
                Step::Progress
            }
            State::BeforeDoctypePublicIdentifier => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '"' {
                    self.input.pop_front();
                    self.doctype_mut().public_id = Some(String::new());
                    self.state = State::DoctypePublicIdentifierDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.doctype_mut().public_id = Some(String::new());
                    self.state = State::DoctypePublicIdentifierSingleQuoted;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.doctype_mut().force_quirks = true;
                    self.emit_doctype();
                } else {
                    self.doctype_mut().force_quirks = true;
                    self.state = State::BogusDoctype;
                }
                Step::Progress
            }
            State::DoctypePublicIdentifierDoubleQuoted => {
                self.step_quoted_doctype_id(ch, '"', true);
                Step::Progress
            }
            State::DoctypePublicIdentifierSingleQuoted => {
                self.step_quoted_doctype_id(ch, '\'', true);
                Step::Progress
            }
            State::AfterDoctypePublicIdentifier => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::BetweenDoctypePublicAndSystemIdentifiers;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_doctype();
                } else if ch == '"' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierSingleQuoted;
                } else {
                    self.doctype_mut().force_quirks = true;
                    self.state = State::BogusDoctype;
                }
                Step::Progress
            }
            State::BetweenDoctypePublicAndSystemIdentifiers => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '>' {
                    self.input.pop_front();
                    self.emit_doctype();
                } else if ch == '"' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierSingleQuoted;
                } else {
                    self.doctype_mut().force_quirks = true;
                    self.state = State::BogusDoctype;
                }
                Step::Progress
            }
            State::AfterDoctypeSystemKeyword => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                    self.state = State::BeforeDoctypeSystemIdentifier;
                } else if ch == '"' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierSingleQuoted;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.doctype_mut().force_quirks = true;
                    self.emit_doctype();
                } else {
                    self.doctype_mut().force_quirks = true;
                    self.state = State::BogusDoctype;
                }
                Step::Progress
            }
            State::BeforeDoctypeSystemIdentifier => {
                if ch.is_ascii_whitespace() {
                    self.input.pop_front();
                } else if ch == '"' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierDoubleQuoted;
                } else if ch == '\'' {
                    self.input.pop_front();
                    self.doctype_mut().system_id = Some(String::new());
                    self.state = State::DoctypeSystemIdentifierSingleQuoted;
                } else if ch == '>' {
                    self.input.pop_front();
                    self.doctype_mut().force_quirks = true;
                    self.emit_doctype();
                } else {
                    self.doctype_mut().force_quirks = true;
                    self.state = State::BogusDoctype;
                }
                Step::Progress
            }
            State::DoctypeSystemIdentifierDoubleQuoted => {
                self.step_quoted_doctype_id(ch, '"', false);
                Step::Progress
            }
            State::DoctypeSystemIdentifierSingleQuoted => {
                self.step_quoted_doctype_id(ch, '\'', false);
                Step::Progress
            }
            State::AfterDoctypeSystemIdentifier => {
                self.input.pop_front();
                if ch == '>' {
                    self.emit_doctype();
                }
                Step::Progress
            }
            State::BogusDoctype => {
                self.input.pop_front();
                if ch == '>' {
                    self.emit_doctype();
                }
                Step::Progress
            }
        }
    }

    fn data_char_ref(&mut self) -> Step {
        match self.resolve_char_ref(false) {
            CharRef::Decoded(text) => {
                self.pending_chars.push_str(&text);
                Step::Progress
            }
            CharRef::NotAReference => {
                self.pending_chars.push('&');
                Step::Progress
            }
            CharRef::NeedMore => Step::NeedInput,
        }
    }

    fn text_char_ref(&mut self) -> Step {
        match self.resolve_char_ref(false) {
            CharRef::Decoded(text) => {
                self.pending_chars.push_str(&text);
                Step::Progress
            }
            CharRef::NotAReference => {
                self.pending_chars.push('&');
                Step::Progress
            }
            CharRef::NeedMore => Step::NeedInput,
        }
    }

    fn step_markup_declaration_open(&mut self) -> Step {
        let prefix: Vec<char> = self.input.iter().take(9).copied().collect();
        let lower: String = prefix.iter().map(|ch| ch.to_ascii_lowercase()).collect();

        if prefix.len() >= 2 && prefix[0] == '-' && prefix[1] == '-' {
            self.input.pop_front();
            self.input.pop_front();
            self.temp.clear();
            self.state = State::CommentStart;
            return Step::Progress;
        }
        if lower.starts_with("doctype") {
            for _ in 0..7 {
                self.input.pop_front();
            }
            self.doctype = Some(DoctypeBuilder::default());
            self.state = State::Doctype;
            return Step::Progress;
        }
        let is_cdata = prefix.len() >= 7 && prefix[..7].iter().copied().eq("[CDATA[".chars());
        if is_cdata {
            for _ in 0..7 {
                self.input.pop_front();
            }
            self.temp.clear();
            self.temp.push_str("[CDATA[");
            self.state = State::BogusComment;
            return Step::Progress;
        }
        if !self.done {
            let targets = ["--", "doctype", "[cdata["];
            let could_be_more = targets
                .iter()
                .any(|target| prefix.len() < target.len() && target.starts_with(lower.as_str()));
            if could_be_more {
                return Step::NeedInput;
            }
        }
        self.temp.clear();
        self.state = State::BogusComment;
        Step::Progress
    }

    fn step_after_doctype_name(&mut self, ch: char) -> Step {
        if ch.is_ascii_whitespace() {
            self.input.pop_front();
            return Step::Progress;
        }
        if ch == '>' {
            self.input.pop_front();
            self.emit_doctype();
            return Step::Progress;
        }

        let input_len = self.input.len();
        let prefix: String = self
            .input
            .iter()
            .take(6)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if input_len >= 6 && prefix == "public" {
            for _ in 0..6 {
                self.input.pop_front();
            }
            self.state = State::AfterDoctypePublicKeyword;
            return Step::Progress;
        }
        if input_len >= 6 && prefix == "system" {
            for _ in 0..6 {
                self.input.pop_front();
            }
            self.state = State::AfterDoctypeSystemKeyword;
            return Step::Progress;
        }
        if !self.done
            && input_len < 6
            && ("public".starts_with(prefix.as_str()) || "system".starts_with(prefix.as_str()))
        {
            return Step::NeedInput;
        }
        self.doctype_mut().force_quirks = true;
        self.state = State::BogusDoctype;
        Step::Progress
    }

    fn step_quoted_doctype_id(&mut self, ch: char, quote: char, public: bool) {
        if ch == quote {
            self.input.pop_front();
            self.state = if public {
                State::AfterDoctypePublicIdentifier
            } else {
                State::AfterDoctypeSystemIdentifier
            };
        } else if ch == '>' {
            self.input.pop_front();
            self.doctype_mut().force_quirks = true;
            self.emit_doctype();
        } else {
            self.input.pop_front();
            let mapped = if ch == '\0' { '\u{FFFD}' } else { ch };
            if public {
                self.push_public_id(mapped);
            } else {
                self.push_system_id(mapped);
            }
        }
    }

    fn handle_eof(&mut self) -> Step {
        use State::{
            AfterAttributeName, AfterAttributeValueQuoted, AfterDoctypeName,
            AfterDoctypePublicIdentifier, AfterDoctypePublicKeyword, AfterDoctypeSystemIdentifier,
            AfterDoctypeSystemKeyword, AttributeName, AttributeValueDoubleQuoted,
            AttributeValueSingleQuoted, AttributeValueUnquoted, BeforeAttributeName,
            BeforeAttributeValue, BeforeDoctypeName, BeforeDoctypePublicIdentifier,
            BeforeDoctypeSystemIdentifier, BetweenDoctypePublicAndSystemIdentifiers, BogusComment,
            BogusDoctype, Comment, CommentEnd, CommentEndBang, CommentEndDash, CommentStart,
            CommentStartDash, Data, Doctype, DoctypeName, DoctypePublicIdentifierDoubleQuoted,
            DoctypePublicIdentifierSingleQuoted, DoctypeSystemIdentifierDoubleQuoted,
            DoctypeSystemIdentifierSingleQuoted, EndTagOpen, MarkupDeclarationOpen, Plaintext,
            Rawtext, Rcdata, SelfClosingStartTag, TagName, TagOpen, TextEndTagName, TextEndTagOpen,
            TextLessThanSign,
        };

        match self.state {
            Data | Rcdata | Rawtext | Plaintext => {
                self.flush_chars();
                self.eof_emitted = true;
            }
            TagOpen => {
                self.pending_chars.push('<');
                self.state = Data;
                self.flush_chars();
                self.eof_emitted = true;
            }
            EndTagOpen => {
                self.pending_chars.push('<');
                self.pending_chars.push('/');
                self.state = Data;
                self.flush_chars();
                self.eof_emitted = true;
            }
            TextLessThanSign(kind) => {
                self.pending_chars.push('<');
                self.state = kind.state();
                self.flush_chars();
                self.eof_emitted = true;
            }
            TextEndTagOpen(kind) => {
                self.pending_chars.push('<');
                self.pending_chars.push('/');
                self.state = kind.state();
                self.flush_chars();
                self.eof_emitted = true;
            }
            TextEndTagName(kind) => {
                self.pending_chars.push('<');
                self.pending_chars.push('/');
                self.pending_chars.push_str(&self.temp);
                self.temp.clear();
                self.tag = None;
                self.state = kind.state();
                self.flush_chars();
                self.eof_emitted = true;
            }
            TagName
            | BeforeAttributeName
            | AttributeName
            | AfterAttributeName
            | BeforeAttributeValue
            | AttributeValueDoubleQuoted
            | AttributeValueSingleQuoted
            | AttributeValueUnquoted
            | AfterAttributeValueQuoted
            | SelfClosingStartTag => {
                self.tag = None;
                self.temp.clear();
                self.state = Data;
                self.flush_chars();
                self.eof_emitted = true;
            }
            MarkupDeclarationOpen => {
                self.state = Data;
                self.flush_chars();
                self.eof_emitted = true;
            }
            BogusComment | CommentStart | CommentStartDash | Comment | CommentEndDash
            | CommentEnd | CommentEndBang => {
                self.emit_comment();
                self.eof_emitted = true;
            }
            Doctype
            | BeforeDoctypeName
            | DoctypeName
            | AfterDoctypeName
            | AfterDoctypePublicKeyword
            | BeforeDoctypePublicIdentifier
            | DoctypePublicIdentifierDoubleQuoted
            | DoctypePublicIdentifierSingleQuoted
            | AfterDoctypePublicIdentifier
            | BetweenDoctypePublicAndSystemIdentifiers
            | AfterDoctypeSystemKeyword
            | BeforeDoctypeSystemIdentifier
            | DoctypeSystemIdentifierDoubleQuoted
            | DoctypeSystemIdentifierSingleQuoted
            | AfterDoctypeSystemIdentifier
            | BogusDoctype => {
                let mut builder = self.doctype.take().unwrap_or_default();
                builder.force_quirks = true;
                self.flush_chars();
                self.out.push_back(Token::Doctype {
                    name: builder.name,
                    public_id: builder.public_id,
                    system_id: builder.system_id,
                    force_quirks: builder.force_quirks,
                });
                self.state = Data;
                self.eof_emitted = true;
            }
        }
        Step::Progress
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(tokenizer: &mut Tokenizer) -> Vec<Token> {
        let mut tokens = Vec::new();
        while let Some(token) = tokenizer.next_token() {
            tokens.push(token);
        }
        tokens
    }

    #[test]
    fn rawtext_state_ignores_markup_until_matching_end_tag() {
        let mut tokenizer = Tokenizer::new();
        tokenizer.feed_str("<script>");
        assert!(matches!(
            drain(&mut tokenizer).as_slice(),
            [Token::StartTag { .. }]
        ));
        tokenizer.set_rawtext();
        tokenizer.feed_str("if (a < b && c > d) { x = \"</div>\"; }</script >");
        tokenizer.finish();
        assert_eq!(
            drain(&mut tokenizer),
            vec![
                Token::Characters("if (a < b && c > d) { x = \"</div>\"; }".to_owned()),
                Token::EndTag {
                    name: "script".to_owned()
                }
            ]
        );
    }

    #[test]
    fn rcdata_decodes_entities_but_keeps_tags_literal() {
        let mut tokenizer = Tokenizer::new();
        tokenizer.feed_str("<title>");
        assert!(matches!(
            drain(&mut tokenizer).as_slice(),
            [Token::StartTag { .. }]
        ));
        tokenizer.set_rcdata();
        tokenizer.feed_str("A &amp; B <b>x</b></title>rest");
        tokenizer.finish();
        assert_eq!(
            drain(&mut tokenizer),
            vec![
                Token::Characters("A & B <b>x</b>".to_owned()),
                Token::EndTag {
                    name: "title".to_owned()
                },
                Token::Characters("rest".to_owned()),
            ]
        );
    }

    #[test]
    fn rawtext_end_tag_split_across_chunks() {
        let mut tokens = Vec::new();
        let mut tokenizer = Tokenizer::new();
        let input = "<script>abcdef</script>";
        for ch in input.chars() {
            tokenizer.feed_str(&ch.to_string());
            tokens.extend(drain(&mut tokenizer));
            if matches!(tokens.last(), Some(Token::StartTag { .. })) {
                tokenizer.set_rawtext();
            }
        }
        tokenizer.finish();
        tokens.extend(drain(&mut tokenizer));
        let mut text = String::new();
        let mut saw_end = false;
        for token in &tokens {
            match token {
                Token::Characters(chunk) => text.push_str(chunk),
                Token::EndTag { name } if name == "script" => saw_end = true,
                _ => {}
            }
        }
        assert_eq!(text, "abcdef");
        assert!(saw_end);
    }
}
