//! CSS component values and parser producing a lightweight stylesheet AST.
//!
//! The parser is error-recovering: malformed rules and declarations are
//! dropped and parsing resumes at the next safe boundary. It never panics or
//! returns an error for malformed CSS.

use crate::media::MediaQueryList;
use crate::selectors::SelectorList;
use crate::tokenizer::{Token, tokenize};

/// A parsed CSS component value: either a token, a function, or a simple
/// block (`[...]`, `(...)`, `{...}`).
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentValue {
    Token(Token),
    Function {
        name: String,
        arguments: Vec<ComponentValue>,
    },
    Block {
        kind: BlockKind,
        values: Vec<ComponentValue>,
    },
}

/// Delimiter kind for a parsed block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Square,
    Paren,
    Brace,
}

impl ComponentValue {
    #[must_use]
    pub fn is_whitespace(&self) -> bool {
        matches!(self, Self::Token(Token::Whitespace))
    }

    #[must_use]
    pub fn as_token(&self) -> Option<&Token> {
        match self {
            Self::Token(token) => Some(token),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_ident(&self) -> Option<&str> {
        match self {
            Self::Token(Token::Ident(value)) => Some(value),
            _ => None,
        }
    }
}

/// A single `property: value [!important]` declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    /// Normalized property name: ASCII lowercase unless it is a custom
    /// property (`--*`), whose name is case-sensitive.
    pub name: String,
    /// Value component values with surrounding whitespace trimmed and the
    /// `!important` marker removed.
    pub value: Vec<ComponentValue>,
    pub important: bool,
}

/// A style rule: selector list plus declarations.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleRule {
    pub selectors: SelectorList,
    pub declarations: Vec<Declaration>,
}

/// An `@media` rule containing nested rules.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaRule {
    pub query: MediaQueryList,
    pub rules: Vec<Rule>,
}

/// Top-level or nested CSS rule.
#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    Style(StyleRule),
    Media(MediaRule),
}

/// Parsed stylesheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
}

impl Stylesheet {
    /// Parse a stylesheet from CSS text. Never fails on malformed input.
    #[must_use]
    pub fn parse(input: &str) -> Self {
        let values = parse_component_values(input);
        Self {
            rules: parse_rules(&values),
        }
    }
}

/// Parse a stylesheet from CSS text. Never fails on malformed input.
#[must_use]
pub fn parse_stylesheet(input: &str) -> Stylesheet {
    Stylesheet::parse(input)
}

/// Tokenize and parse a string into component values.
#[must_use]
pub fn parse_component_values(input: &str) -> Vec<ComponentValue> {
    let tokens = tokenize(input);
    parse_component_values_from_tokens(&tokens)
}

/// Group tokens into component values (functions and blocks are nested).
#[must_use]
pub fn parse_component_values_from_tokens(tokens: &[Token]) -> Vec<ComponentValue> {
    let mut index = 0;
    parse_component_list(tokens, &mut index, None)
}

fn parse_component_list(
    tokens: &[Token],
    index: &mut usize,
    closing: Option<BlockKind>,
) -> Vec<ComponentValue> {
    let mut values = Vec::new();
    while let Some(token) = tokens.get(*index) {
        match token {
            Token::Function(name) => {
                let name = name.clone();
                *index += 1;
                let arguments = parse_component_list(tokens, index, Some(BlockKind::Paren));
                values.push(ComponentValue::Function { name, arguments });
            }
            Token::LeftBracket => {
                *index += 1;
                let block = parse_component_list(tokens, index, Some(BlockKind::Square));
                values.push(ComponentValue::Block {
                    kind: BlockKind::Square,
                    values: block,
                });
            }
            Token::LeftParen => {
                *index += 1;
                let block = parse_component_list(tokens, index, Some(BlockKind::Paren));
                values.push(ComponentValue::Block {
                    kind: BlockKind::Paren,
                    values: block,
                });
            }
            Token::LeftBrace => {
                *index += 1;
                let block = parse_component_list(tokens, index, Some(BlockKind::Brace));
                values.push(ComponentValue::Block {
                    kind: BlockKind::Brace,
                    values: block,
                });
            }
            Token::RightBracket | Token::RightParen | Token::RightBrace => {
                let kind = match token {
                    Token::RightBracket => BlockKind::Square,
                    Token::RightParen => BlockKind::Paren,
                    _ => BlockKind::Brace,
                };
                *index += 1;
                if closing == Some(kind) {
                    return values;
                }
                let delim = match token {
                    Token::RightBracket => ']',
                    Token::RightParen => ')',
                    _ => '}',
                };
                values.push(ComponentValue::Token(Token::Delim(delim)));
            }
            other => {
                *index += 1;
                values.push(ComponentValue::Token(other.clone()));
            }
        }
    }
    values
}

/// Trim leading and trailing whitespace component values.
#[must_use]
pub fn trim_whitespace(values: &[ComponentValue]) -> &[ComponentValue] {
    let mut start = 0;
    let mut end = values.len();
    while start < end && values[start].is_whitespace() {
        start += 1;
    }
    while end > start && values[end - 1].is_whitespace() {
        end -= 1;
    }
    &values[start..end]
}

/// Parse a declaration list, as found in a style rule or `style` attribute.
#[must_use]
pub fn parse_declarations(input: &str) -> Vec<Declaration> {
    let values = parse_component_values(input);
    parse_declaration_block(&values)
}

/// Parse declarations from already-parsed component values.
#[must_use]
pub fn parse_declaration_block(values: &[ComponentValue]) -> Vec<Declaration> {
    let mut declarations = Vec::new();
    let mut start = 0;
    for index in 0..=values.len() {
        let at_end = index == values.len();
        let separator = !at_end && matches!(values[index].as_token(), Some(Token::Semicolon));
        if !at_end && !separator {
            continue;
        }
        if let Some(declaration) = parse_one_declaration(&values[start..index]) {
            declarations.push(declaration);
        }
        start = index + 1;
    }
    declarations
}

fn parse_one_declaration(values: &[ComponentValue]) -> Option<Declaration> {
    let values = trim_whitespace(values);
    if values.is_empty() {
        return None;
    }
    let colon = values
        .iter()
        .position(|value| matches!(value.as_token(), Some(Token::Colon)))?;
    let name_part = trim_whitespace(&values[..colon]);
    if name_part.len() != 1 {
        return None;
    }
    let name = match name_part[0].as_ident()? {
        custom if custom.starts_with("--") => custom.to_owned(),
        standard => standard.to_ascii_lowercase(),
    };
    if name.is_empty() {
        return None;
    }

    let mut value_part = trim_whitespace(&values[colon + 1..]);
    let mut important = false;
    let mut end = value_part.len();
    while end > 0 && value_part[end - 1].is_whitespace() {
        end -= 1;
    }
    if end > 0 {
        if let Some(ident) = value_part[end - 1].as_ident() {
            if ident.eq_ignore_ascii_case("important") {
                let mut bang = end - 1;
                while bang > 0 && value_part[bang - 1].is_whitespace() {
                    bang -= 1;
                }
                if bang > 0 && matches!(value_part[bang - 1].as_token(), Some(Token::Delim('!'))) {
                    important = true;
                    value_part = trim_whitespace(&value_part[..bang - 1]);
                }
            }
        }
    }

    if value_part.is_empty() && !name.starts_with("--") {
        return None;
    }
    Some(Declaration {
        name,
        value: value_part.to_vec(),
        important,
    })
}

fn parse_rules(values: &[ComponentValue]) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mut index = 0;
    while index < values.len() {
        match &values[index] {
            value if value.is_whitespace() => {
                index += 1;
            }
            ComponentValue::Token(Token::Cdo | Token::Cdc) => {
                index += 1;
            }
            ComponentValue::Token(Token::AtKeyword(name)) => {
                let name = name.to_ascii_lowercase();
                index += 1;
                let mut prelude = Vec::new();
                let mut block = None;
                while index < values.len() {
                    match &values[index] {
                        ComponentValue::Token(Token::Semicolon) => {
                            index += 1;
                            break;
                        }
                        ComponentValue::Block {
                            kind: BlockKind::Brace,
                            values: body,
                        } => {
                            block = Some(body.clone());
                            index += 1;
                            break;
                        }
                        other => {
                            prelude.push(other.clone());
                            index += 1;
                        }
                    }
                }
                if name == "media" {
                    if let Some(body) = block {
                        if let Some(query) = MediaQueryList::parse(&prelude) {
                            let nested = parse_rules(&body);
                            if !nested.is_empty() {
                                rules.push(Rule::Media(MediaRule {
                                    query,
                                    rules: nested,
                                }));
                            }
                        }
                    }
                }
            }
            _ => {
                let mut prelude = Vec::new();
                let mut block = None;
                let mut aborted = false;
                while index < values.len() {
                    match &values[index] {
                        ComponentValue::Block {
                            kind: BlockKind::Brace,
                            values: body,
                        } => {
                            block = Some(body);
                            index += 1;
                            break;
                        }
                        ComponentValue::Token(Token::Semicolon) => {
                            index += 1;
                            aborted = true;
                            break;
                        }
                        other => {
                            prelude.push(other.clone());
                            index += 1;
                        }
                    }
                }
                if aborted {
                    continue;
                }
                if let Some(body) = block {
                    if let Some(selectors) = SelectorList::parse(&prelude) {
                        let declarations = parse_declaration_block(body);
                        if !declarations.is_empty() {
                            rules.push(Rule::Style(StyleRule {
                                selectors,
                                declarations,
                            }));
                        }
                    }
                }
            }
        }
    }
    rules
}
