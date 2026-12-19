//! CSS tokenizer following the CSS Syntax Level 3 token model.
//!
//! The tokenizer is stateless over a `&str`: it preprocesses newlines/NUL and
//! emits a flat token stream. Malformed input never fails; bad strings, URLs,
//! and escapes are represented as dedicated tokens or replacement characters.

/// A CSS token produced by [`tokenize`].
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Ident(String),
    Function(String),
    AtKeyword(String),
    Hash {
        value: String,
        id: bool,
    },
    String(String),
    BadString,
    Url(String),
    BadUrl,
    Delim(char),
    Number {
        value: f64,
        integer: bool,
    },
    Percentage(f64),
    Dimension {
        value: f64,
        integer: bool,
        unit: String,
    },
    Whitespace,
    Colon,
    Semicolon,
    Comma,
    LeftBracket,
    RightBracket,
    LeftParen,
    RightParen,
    LeftBrace,
    RightBrace,
    Cdo,
    Cdc,
}

/// Tokenize a CSS string.
#[must_use]
pub fn tokenize(input: &str) -> Vec<Token> {
    let mut scanner = Scanner::new(input);
    let mut tokens = Vec::new();
    while let Some(token) = scanner.next_token() {
        tokens.push(token);
    }
    tokens
}

fn is_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000C}')
}

fn is_name_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch >= '\u{80}'
}

fn is_name_char(ch: char) -> bool {
    is_name_start(ch) || ch.is_ascii_digit() || ch == '-'
}

fn is_hex_digit(ch: char) -> bool {
    ch.is_ascii_hexdigit()
}

struct Scanner {
    chars: Vec<char>,
    pos: usize,
}

impl Scanner {
    fn new(input: &str) -> Self {
        let mut chars = Vec::with_capacity(input.len());
        let mut iter = input.chars().peekable();
        while let Some(ch) = iter.next() {
            match ch {
                '\r' => {
                    if iter.peek() == Some(&'\n') {
                        iter.next();
                    }
                    chars.push('\n');
                }
                '\u{000C}' => chars.push('\n'),
                '\0' => chars.push('\u{FFFD}'),
                other => chars.push(other),
            }
        }
        Self { chars, pos: 0 }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn starts_with(&self, text: &str) -> bool {
        let mut chars = self.chars.iter().skip(self.pos);
        for expected in text.chars() {
            if chars.next().copied() != Some(expected) {
                return false;
            }
        }
        true
    }

    fn valid_escape_at(&self, offset: usize) -> bool {
        if self.peek_at(offset) != Some('\\') {
            return false;
        }
        match self.peek_at(offset + 1) {
            Some('\n') | None => false,
            Some(_) => true,
        }
    }

    fn starts_ident(&self) -> bool {
        match self.peek() {
            Some('-') => match self.peek_at(1) {
                Some(next) if is_name_start(next) => true,
                Some('-') => true,
                _ => self.valid_escape_at(1),
            },
            Some(ch) if is_name_start(ch) => true,
            Some('\\') => self.valid_escape_at(0),
            _ => false,
        }
    }

    fn starts_number(&self) -> bool {
        match self.peek() {
            Some(ch) if ch.is_ascii_digit() => true,
            Some('.') => self.peek_at(1).is_some_and(|ch| ch.is_ascii_digit()),
            Some('+') | Some('-') => match self.peek_at(1) {
                Some(ch) if ch.is_ascii_digit() => true,
                Some('.') => self.peek_at(2).is_some_and(|ch| ch.is_ascii_digit()),
                _ => false,
            },
            _ => false,
        }
    }

    fn consume_escape(&mut self) -> char {
        let Some(first) = self.peek() else {
            return '\u{FFFD}';
        };
        if is_hex_digit(first) {
            let mut value: u32 = 0;
            let mut count = 0;
            while count < 6 {
                let Some(ch) = self.peek() else { break };
                let Some(digit) = ch.to_digit(16) else { break };
                self.pos += 1;
                value = value.saturating_mul(16).saturating_add(digit);
                count += 1;
            }
            if matches!(self.peek(), Some(ch) if is_whitespace(ch)) {
                self.pos += 1;
            }
            if value == 0 || value > 0x10FFFF || (0xD800..=0xDFFF).contains(&value) {
                '\u{FFFD}'
            } else {
                char::from_u32(value).unwrap_or('\u{FFFD}')
            }
        } else {
            self.pos += 1;
            first
        }
    }

    fn consume_name(&mut self) -> String {
        let mut name = String::new();
        loop {
            match self.peek() {
                Some(ch) if is_name_char(ch) => {
                    self.pos += 1;
                    name.push(ch);
                }
                Some('\\') if self.valid_escape_at(0) => {
                    self.pos += 1;
                    name.push(self.consume_escape());
                }
                _ => break,
            }
        }
        name
    }

    fn consume_number(&mut self) -> (f64, bool) {
        let start = self.pos;
        if matches!(self.peek(), Some('+') | Some('-')) {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(ch) if ch.is_ascii_digit()) {
            self.pos += 1;
        }
        let mut integer = true;
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|ch| ch.is_ascii_digit()) {
            integer = false;
            self.pos += 1;
            while matches!(self.peek(), Some(ch) if ch.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            let next = self.peek_at(1);
            let exponent_follows = match next {
                Some(ch) if ch.is_ascii_digit() => true,
                Some('+') | Some('-') => self.peek_at(2).is_some_and(|ch| ch.is_ascii_digit()),
                _ => false,
            };
            if exponent_follows {
                integer = false;
                self.pos += 1;
                if matches!(self.peek(), Some('+') | Some('-')) {
                    self.pos += 1;
                }
                while matches!(self.peek(), Some(ch) if ch.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let value = text.parse::<f64>().unwrap_or(0.0);
        (value, integer)
    }

    fn consume_numeric_token(&mut self) -> Token {
        let (value, integer) = self.consume_number();
        if self.peek() == Some('%') {
            self.pos += 1;
            return Token::Percentage(value);
        }
        if self.starts_ident() {
            let unit = self.consume_name();
            return Token::Dimension {
                value,
                integer,
                unit,
            };
        }
        Token::Number { value, integer }
    }

    fn consume_string(&mut self, quote: char) -> Token {
        let mut value = String::new();
        loop {
            match self.bump() {
                None => return Token::String(value),
                Some('\n') => {
                    self.pos -= 1;
                    return Token::BadString;
                }
                Some(ch) if ch == quote => return Token::String(value),
                Some('\\') => match self.peek() {
                    None => {}
                    Some('\n') => {
                        self.pos += 1;
                    }
                    Some(_) => value.push(self.consume_escape()),
                },
                Some(ch) => value.push(ch),
            }
        }
    }

    fn consume_url(&mut self) -> Token {
        while matches!(self.peek(), Some(ch) if is_whitespace(ch)) {
            self.pos += 1;
        }
        let mut value = String::new();
        loop {
            match self.peek() {
                None => return Token::Url(value),
                Some(')') => {
                    self.pos += 1;
                    return Token::Url(value);
                }
                Some(ch) if is_whitespace(ch) => {
                    while matches!(self.peek(), Some(c) if is_whitespace(c)) {
                        self.pos += 1;
                    }
                    match self.peek() {
                        Some(')') => {
                            self.pos += 1;
                            return Token::Url(value);
                        }
                        None => return Token::Url(value),
                        Some(_) => return self.consume_bad_url(),
                    }
                }
                Some('"' | '\'' | '(') => return self.consume_bad_url(),
                Some(ch)
                    if (ch as u32) <= 0x08
                        || ch == '\u{000B}'
                        || (ch as u32) >= 0x0E && (ch as u32) <= 0x1F
                        || ch == '\u{007F}' =>
                {
                    return self.consume_bad_url();
                }
                Some('\\') => {
                    if self.valid_escape_at(0) {
                        self.pos += 1;
                        value.push(self.consume_escape());
                    } else {
                        return self.consume_bad_url();
                    }
                }
                Some(ch) => {
                    self.pos += 1;
                    value.push(ch);
                }
            }
        }
    }

    fn consume_bad_url(&mut self) -> Token {
        loop {
            match self.bump() {
                None => return Token::BadUrl,
                Some(')') => return Token::BadUrl,
                Some('\\') if matches!(self.peek(), Some(ch) if ch != '\n') => {
                    let _ = self.consume_escape();
                }
                _ => {}
            }
        }
    }

    fn next_token(&mut self) -> Option<Token> {
        self.skip_comments();
        match self.peek() {
            Some(ch) if is_whitespace(ch) => {
                self.pos += 1;
                while matches!(self.peek(), Some(c) if is_whitespace(c)) {
                    self.pos += 1;
                }
                return Some(Token::Whitespace);
            }
            None => return None,
            Some(_) => {}
        }
        let ch = self.peek()?;
        let token = match ch {
            '"' | '\'' => {
                self.pos += 1;
                self.consume_string(ch)
            }
            '#' => {
                self.pos += 1;
                let id = self.starts_ident();
                if matches!(self.peek(), Some(next) if is_name_char(next))
                    || self.valid_escape_at(0)
                {
                    Token::Hash {
                        value: self.consume_name(),
                        id,
                    }
                } else {
                    Token::Delim('#')
                }
            }
            '(' => {
                self.pos += 1;
                Token::LeftParen
            }
            ')' => {
                self.pos += 1;
                Token::RightParen
            }
            '[' => {
                self.pos += 1;
                Token::LeftBracket
            }
            ']' => {
                self.pos += 1;
                Token::RightBracket
            }
            '{' => {
                self.pos += 1;
                Token::LeftBrace
            }
            '}' => {
                self.pos += 1;
                Token::RightBrace
            }
            ',' => {
                self.pos += 1;
                Token::Comma
            }
            ':' => {
                self.pos += 1;
                Token::Colon
            }
            ';' => {
                self.pos += 1;
                Token::Semicolon
            }
            '@' => {
                self.pos += 1;
                if self.starts_ident() {
                    Token::AtKeyword(self.consume_name())
                } else {
                    Token::Delim('@')
                }
            }
            '<' if self.starts_with("<!--") => {
                self.pos += 4;
                Token::Cdo
            }
            '-' if self.starts_with("-->") => {
                self.pos += 3;
                Token::Cdc
            }
            '+' | '.' => {
                if self.starts_number() {
                    self.consume_numeric_token()
                } else {
                    self.pos += 1;
                    Token::Delim(ch)
                }
            }
            '-' => {
                if self.starts_number() {
                    self.consume_numeric_token()
                } else if self.starts_ident() {
                    self.consume_ident_like()
                } else {
                    self.pos += 1;
                    Token::Delim('-')
                }
            }
            ch if ch.is_ascii_digit() => self.consume_numeric_token(),
            ch if is_name_start(ch) => self.consume_ident_like(),
            '\\' if self.valid_escape_at(0) => self.consume_ident_like(),
            other => {
                self.pos += 1;
                Token::Delim(other)
            }
        };
        Some(token)
    }

    fn consume_ident_like(&mut self) -> Token {
        let name = self.consume_name();
        if self.peek() == Some('(') {
            self.pos += 1;
            if name.eq_ignore_ascii_case("url") {
                let mut lookahead = self.pos;
                while matches!(self.chars.get(lookahead).copied(), Some(ch) if is_whitespace(ch)) {
                    lookahead += 1;
                }
                match self.chars.get(lookahead).copied() {
                    Some('"' | '\'') => return Token::Function(name),
                    _ => return self.consume_url(),
                }
            }
            return Token::Function(name);
        }
        Token::Ident(name)
    }

    fn skip_comments(&mut self) {
        while self.peek() == Some('/') && self.peek_at(1) == Some('*') {
            self.pos += 2;
            while self.pos < self.chars.len() {
                if self.peek() == Some('*') && self.peek_at(1) == Some('/') {
                    self.pos += 2;
                    break;
                }
                self.pos += 1;
            }
        }
    }
}
