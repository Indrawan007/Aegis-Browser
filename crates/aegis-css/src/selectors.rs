//! CSS selector AST and parser.
//!
//! Selectors are parsed from component values into a DOM-independent AST.
//! The exact matching logic lives in `aegis-style`.

use crate::parser::{BlockKind, ComponentValue, parse_component_values, trim_whitespace};
use crate::tokenizer::Token;

/// CSS specificity as `(ids, classes, types)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Specificity {
    pub ids: u32,
    pub classes: u32,
    pub types: u32,
}

impl Specificity {
    #[must_use]
    pub const fn new(ids: u32, classes: u32, types: u32) -> Self {
        Self {
            ids,
            classes,
            types,
        }
    }

    #[must_use]
    pub fn combine(self, other: Self) -> Self {
        Self {
            ids: self.ids.saturating_add(other.ids),
            classes: self.classes.saturating_add(other.classes),
            types: self.types.saturating_add(other.types),
        }
    }

    #[must_use]
    pub fn max_in(list: &SelectorList) -> Self {
        list.0
            .iter()
            .map(|selector| selector.specificity)
            .max()
            .unwrap_or_default()
    }
}

/// A comma-separated list of complex selectors.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectorList(pub Vec<ComplexSelector>);

impl SelectorList {
    /// Parse a selector list from component values. Returns `None` when the
    /// list is empty or any selector is invalid (invalidating the rule).
    #[must_use]
    pub fn parse(values: &[ComponentValue]) -> Option<Self> {
        let trimmed = trim_whitespace(values);
        if trimmed.is_empty() {
            return None;
        }
        let chunks = split_commas(trimmed);
        if chunks.is_empty() {
            return None;
        }
        let mut selectors = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let selector = parse_complex(trim_whitespace(chunk))?;
            selectors.push(selector);
        }
        Some(Self(selectors))
    }

    /// Convenience parser for selector strings (used in tests and tooling).
    #[must_use]
    pub fn parse_str(input: &str) -> Option<Self> {
        let values = parse_component_values(input);
        Self::parse(&values)
    }
}

/// A complex selector: compounds joined by combinators.
#[derive(Clone, Debug, PartialEq)]
pub struct ComplexSelector {
    /// At least one compound selector, in left-to-right source order.
    pub compounds: Vec<CompoundSelector>,
    /// Combinators between adjacent compounds; length is `compounds.len() - 1`.
    pub combinators: Vec<Combinator>,
    pub specificity: Specificity,
}

impl ComplexSelector {
    /// True if the selector targets a pseudo-element (`::before`, etc.).
    #[must_use]
    pub fn has_pseudo_element(&self) -> bool {
        self.compounds
            .iter()
            .any(CompoundSelector::has_pseudo_element)
    }
}

/// Combinator between two compound selectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    NextSibling,
    SubsequentSibling,
}

/// A compound selector: a sequence of simple selectors that must all match the
/// same element.
#[derive(Clone, Debug, PartialEq)]
pub struct CompoundSelector {
    pub simples: Vec<SimpleSelector>,
}

impl CompoundSelector {
    #[must_use]
    pub fn has_pseudo_element(&self) -> bool {
        self.simples
            .iter()
            .any(|simple| matches!(simple, SimpleSelector::PseudoElement(_)))
    }
}

/// A simple selector.
#[derive(Clone, Debug, PartialEq)]
pub enum SimpleSelector {
    Type(String),
    Universal,
    Id(String),
    Class(String),
    Attribute(AttributeSelector),
    PseudoClass(PseudoClass),
    PseudoElement(String),
}

/// Attribute selector `[name op value flags]`.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeSelector {
    /// ASCII-lowercased attribute name.
    pub name: String,
    pub operator: Option<AttributeOperator>,
    pub value: Option<String>,
    pub case_insensitive: bool,
}

/// Attribute selector matching operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeOperator {
    Equals,
    Includes,
    DashMatch,
    Prefix,
    Suffix,
    Substring,
}

/// Structural and static pseudo-classes supported by M2.
#[derive(Clone, Debug, PartialEq)]
pub enum PseudoClass {
    Root,
    /// The element that a script starts its search at.
    Scope,
    Empty,
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    OnlyOfType,
    NthChild(NthPattern),
    NthLastChild(NthPattern),
    NthOfType(NthPattern),
    NthLastOfType(NthPattern),
    Not(Box<SelectorList>),
    Is(Box<SelectorList>),
    Where(Box<SelectorList>),
    Link,
    Visited,
    Hover,
    Active,
    Focus,
    Target,
    Checked,
    Disabled,
    Enabled,
    FocusVisible,
    FocusWithin,
    PlaceholderShown,
    ReadOnly,
    ReadWrite,
    Required,
    Optional,
}

/// `An+B` pattern parsed from `:nth-child()` and friends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NthPattern {
    pub a: i32,
    pub b: i32,
}

impl NthPattern {
    /// Check whether a 1-based `index` matches `An+B` with `n >= 0`.
    #[must_use]
    pub const fn matches(self, index: i32) -> bool {
        let offset = index as i64 - self.b as i64;
        let step = self.a as i64;
        if step == 0 {
            offset == 0
        } else if offset % step != 0 {
            false
        } else {
            offset / step >= 0
        }
    }
}

fn split_commas(values: &[ComponentValue]) -> Vec<&[ComponentValue]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    for (index, value) in values.iter().enumerate() {
        if matches!(value.as_token(), Some(Token::Comma)) {
            chunks.push(&values[start..index]);
            start = index + 1;
        }
    }
    chunks.push(&values[start..]);
    chunks
}

fn parse_complex(values: &[ComponentValue]) -> Option<ComplexSelector> {
    if values.is_empty() {
        return None;
    }
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    let mut specificity = Specificity::default();
    let mut index = 0;
    let mut pseudo_element_seen = false;

    loop {
        let (compound, spec) = parse_compound(values, &mut index)?;
        specificity = specificity.combine(spec);
        pseudo_element_seen |= compound.has_pseudo_element();
        compounds.push(compound);

        if index >= values.len() {
            break;
        }
        if pseudo_element_seen {
            return None;
        }

        let mut had_whitespace = false;
        while index < values.len() && values[index].is_whitespace() {
            had_whitespace = true;
            index += 1;
        }
        if index >= values.len() {
            break;
        }

        let explicit = match values[index].as_token() {
            Some(Token::Delim('>')) => Some(Combinator::Child),
            Some(Token::Delim('+')) => Some(Combinator::NextSibling),
            Some(Token::Delim('~')) => Some(Combinator::SubsequentSibling),
            Some(Token::Delim('|')) => return None,
            _ => None,
        };
        if let Some(combinator) = explicit {
            index += 1;
            while index < values.len() && values[index].is_whitespace() {
                index += 1;
            }
            if index >= values.len() {
                return None;
            }
            combinators.push(combinator);
        } else if had_whitespace {
            combinators.push(Combinator::Descendant);
        } else {
            return None;
        }
    }

    if compounds.is_empty() || combinators.len() + 1 != compounds.len() {
        return None;
    }
    Some(ComplexSelector {
        compounds,
        combinators,
        specificity,
    })
}

fn parse_compound(
    values: &[ComponentValue],
    index: &mut usize,
) -> Option<(CompoundSelector, Specificity)> {
    let mut simples = Vec::new();
    let mut specificity = Specificity::default();
    while *index < values.len() && !values[*index].is_whitespace() {
        let value = &values[*index];
        match value {
            ComponentValue::Token(Token::Ident(name)) => {
                if !simples.is_empty() {
                    return None;
                }
                simples.push(SimpleSelector::Type(name.to_ascii_lowercase()));
                specificity.types = specificity.types.saturating_add(1);
                *index += 1;
            }
            ComponentValue::Token(Token::Delim('*')) => {
                if !simples.is_empty() {
                    return None;
                }
                simples.push(SimpleSelector::Universal);
                *index += 1;
            }
            ComponentValue::Token(Token::Hash { value, id }) => {
                if !*id {
                    return None;
                }
                simples.push(SimpleSelector::Id(value.clone()));
                specificity.ids = specificity.ids.saturating_add(1);
                *index += 1;
            }
            ComponentValue::Token(Token::Delim('.')) => {
                let Some(ComponentValue::Token(Token::Ident(name))) = values.get(*index + 1) else {
                    return None;
                };
                simples.push(SimpleSelector::Class(name.clone()));
                specificity.classes = specificity.classes.saturating_add(1);
                *index += 2;
            }
            ComponentValue::Block {
                kind: BlockKind::Square,
                values: body,
            } => {
                let attribute = parse_attribute(body)?;
                simples.push(SimpleSelector::Attribute(attribute));
                specificity.classes = specificity.classes.saturating_add(1);
                *index += 1;
            }
            ComponentValue::Token(Token::Colon) => {
                *index += 1;
                let double_colon = matches!(
                    values.get(*index).and_then(ComponentValue::as_token),
                    Some(Token::Colon)
                );
                if double_colon {
                    *index += 1;
                    let name = match values.get(*index) {
                        Some(ComponentValue::Token(Token::Ident(name))) => {
                            name.to_ascii_lowercase()
                        }
                        _ => return None,
                    };
                    *index += 1;
                    simples.push(SimpleSelector::PseudoElement(name));
                    specificity.types = specificity.types.saturating_add(1);
                    break;
                }
                match values.get(*index) {
                    Some(ComponentValue::Token(Token::Ident(name))) => {
                        let lower = name.to_ascii_lowercase();
                        *index += 1;
                        // The first pseudo-elements were written with one colon.
                        if matches!(
                            lower.as_str(),
                            "before" | "after" | "first-line" | "first-letter"
                        ) {
                            simples.push(SimpleSelector::PseudoElement(lower));
                            specificity.types = specificity.types.saturating_add(1);
                            break;
                        }
                        let pseudo = parse_simple_pseudo(&lower)?;
                        simples.push(SimpleSelector::PseudoClass(pseudo));
                        specificity.classes = specificity.classes.saturating_add(1);
                    }
                    Some(ComponentValue::Function { name, arguments }) => {
                        let lower = name.to_ascii_lowercase();
                        *index += 1;
                        let (pseudo, extra_spec) = parse_function_pseudo(&lower, arguments)?;
                        simples.push(SimpleSelector::PseudoClass(pseudo));
                        specificity = specificity.combine(extra_spec);
                    }
                    _ => return None,
                }
            }
            _ => break,
        }
    }

    if simples.is_empty() {
        return None;
    }
    Some((CompoundSelector { simples }, specificity))
}

fn parse_simple_pseudo(name: &str) -> Option<PseudoClass> {
    Some(match name {
        "root" => PseudoClass::Root,
        "scope" => PseudoClass::Scope,
        "empty" => PseudoClass::Empty,
        "first-child" => PseudoClass::FirstChild,
        "last-child" => PseudoClass::LastChild,
        "only-child" => PseudoClass::OnlyChild,
        "first-of-type" => PseudoClass::FirstOfType,
        "last-of-type" => PseudoClass::LastOfType,
        "only-of-type" => PseudoClass::OnlyOfType,
        "link" | "any-link" => PseudoClass::Link,
        "visited" => PseudoClass::Visited,
        "hover" => PseudoClass::Hover,
        "active" => PseudoClass::Active,
        "focus" => PseudoClass::Focus,
        "target" => PseudoClass::Target,
        "checked" => PseudoClass::Checked,
        "disabled" => PseudoClass::Disabled,
        "enabled" => PseudoClass::Enabled,
        "focus-visible" => PseudoClass::FocusVisible,
        "focus-within" => PseudoClass::FocusWithin,
        "placeholder-shown" => PseudoClass::PlaceholderShown,
        "read-only" => PseudoClass::ReadOnly,
        "read-write" => PseudoClass::ReadWrite,
        "required" => PseudoClass::Required,
        "optional" => PseudoClass::Optional,
        _ => return None,
    })
}

fn parse_function_pseudo(
    name: &str,
    arguments: &[ComponentValue],
) -> Option<(PseudoClass, Specificity)> {
    match name {
        "not" | "is" | "where" => {
            let list = SelectorList::parse(arguments)?;
            let specificity = if name == "where" {
                Specificity::default()
            } else {
                Specificity::max_in(&list)
            };
            let pseudo = match name {
                "not" => PseudoClass::Not(Box::new(list)),
                "is" => PseudoClass::Is(Box::new(list)),
                _ => PseudoClass::Where(Box::new(list)),
            };
            Some((pseudo, specificity))
        }
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let pattern = parse_nth(arguments)?;
            let pseudo = match name {
                "nth-child" => PseudoClass::NthChild(pattern),
                "nth-last-child" => PseudoClass::NthLastChild(pattern),
                "nth-of-type" => PseudoClass::NthOfType(pattern),
                _ => PseudoClass::NthLastOfType(pattern),
            };
            Some((pseudo, Specificity::new(0, 1, 0)))
        }
        _ => None,
    }
}

fn parse_attribute(values: &[ComponentValue]) -> Option<AttributeSelector> {
    let values = trim_whitespace(values);
    if values.is_empty() {
        return None;
    }
    let mut index = 0;
    let ComponentValue::Token(Token::Ident(name)) = &values[index] else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    index += 1;
    while index < values.len() && values[index].is_whitespace() {
        index += 1;
    }
    if index >= values.len() {
        return Some(AttributeSelector {
            name,
            operator: None,
            value: None,
            case_insensitive: false,
        });
    }
    let operator = match values[index].as_token() {
        Some(Token::Delim('=')) => {
            index += 1;
            AttributeOperator::Equals
        }
        Some(Token::Delim(ch)) => {
            let operator = match ch {
                '~' => AttributeOperator::Includes,
                '|' => AttributeOperator::DashMatch,
                '^' => AttributeOperator::Prefix,
                '$' => AttributeOperator::Suffix,
                '*' => AttributeOperator::Substring,
                _ => return None,
            };
            index += 1;
            if !matches!(
                values.get(index).and_then(ComponentValue::as_token),
                Some(Token::Delim('='))
            ) {
                return None;
            }
            index += 1;
            operator
        }
        _ => return None,
    };
    while index < values.len() && values[index].is_whitespace() {
        index += 1;
    }
    let value = match values.get(index) {
        Some(ComponentValue::Token(Token::Ident(value)))
        | Some(ComponentValue::Token(Token::String(value))) => value.clone(),
        _ => return None,
    };
    index += 1;
    while index < values.len() && values[index].is_whitespace() {
        index += 1;
    }
    let mut case_insensitive = false;
    if let Some(ComponentValue::Token(Token::Ident(flag))) = values.get(index) {
        if flag.eq_ignore_ascii_case("i") {
            case_insensitive = true;
            index += 1;
        } else if flag.eq_ignore_ascii_case("s") {
            index += 1;
        }
    }
    while index < values.len() && values[index].is_whitespace() {
        index += 1;
    }
    if index != values.len() {
        return None;
    }
    Some(AttributeSelector {
        name,
        operator: Some(operator),
        value: Some(value),
        case_insensitive,
    })
}

fn parse_nth(values: &[ComponentValue]) -> Option<NthPattern> {
    let tokens: Vec<&Token> = values
        .iter()
        .filter_map(|value| {
            if value.is_whitespace() {
                None
            } else {
                value.as_token()
            }
        })
        .collect();
    if tokens.is_empty() {
        return None;
    }

    let mut index = 0;
    let mut leading_sign = 1_i32;
    if let Some(Token::Delim('+')) = tokens.get(index) {
        index += 1;
    } else if let Some(Token::Delim('-')) = tokens.get(index) {
        leading_sign = -1;
        index += 1;
    }

    let first = *tokens.get(index)?;
    index += 1;
    let (a, mut b): (i32, Option<i32>) = match first {
        Token::Ident(text) => {
            let lower = text.to_ascii_lowercase();
            if lower == "odd" {
                (2, Some(1))
            } else if lower == "even" {
                (2, Some(0))
            } else {
                let (coefficient, offset) = parse_n_ident(&lower)?;
                (coefficient.saturating_mul(leading_sign), offset)
            }
        }
        Token::Dimension {
            value,
            integer,
            unit,
        } if *integer => {
            let coefficient = f64_to_i32(*value)?;
            let (_, offset) = parse_n_dimension(unit)?;
            (coefficient.saturating_mul(leading_sign), offset)
        }
        Token::Number { value, integer } if *integer && leading_sign == 1 => {
            (0, Some(f64_to_i32(*value)?))
        }
        _ => return None,
    };

    if b.is_none() && index < tokens.len() {
        let mut offset_sign = 1_i32;
        if let Some(Token::Delim('+')) = tokens.get(index) {
            index += 1;
        } else if let Some(Token::Delim('-')) = tokens.get(index) {
            offset_sign = -1;
            index += 1;
        }
        match tokens.get(index) {
            Some(Token::Number { value, integer }) if *integer => {
                let offset = f64_to_i32(*value)?;
                b = Some(if offset < 0 {
                    offset
                } else {
                    offset.saturating_mul(offset_sign)
                });
                index += 1;
            }
            _ => return None,
        }
    } else if index < tokens.len() {
        return None;
    }
    if index != tokens.len() {
        return None;
    }
    Some(NthPattern {
        a,
        b: b.unwrap_or(0),
    })
}

fn f64_to_i32(value: f64) -> Option<i32> {
    if !value.is_finite()
        || value.fract() != 0.0
        || value < f64::from(i32::MIN)
        || value > f64::from(i32::MAX)
    {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    Some(value as i32)
}

fn parse_signed_integer(text: &str) -> Option<i32> {
    if text.is_empty() {
        return None;
    }
    if !text.starts_with('+') && !text.starts_with('-') {
        return None;
    }
    text[1..].parse::<i32>().ok().map(|value| {
        if text.starts_with('-') {
            -value.abs()
        } else {
            value.abs()
        }
    })
}

fn parse_n_ident(lower: &str) -> Option<(i32, Option<i32>)> {
    if lower == "n" {
        return Some((1, None));
    }
    if let Some(rest) = lower.strip_prefix("-n") {
        if rest.is_empty() {
            return Some((-1, None));
        }
        return Some((-1, Some(parse_signed_integer(rest)?)));
    }
    if let Some(rest) = lower.strip_prefix('n') {
        return Some((1, Some(parse_signed_integer(rest)?)));
    }
    None
}

fn parse_n_dimension(unit: &str) -> Option<(i32, Option<i32>)> {
    let lower = unit.to_ascii_lowercase();
    let rest = lower.strip_prefix('n')?;
    if rest.is_empty() {
        Some((1, None))
    } else {
        Some((1, Some(parse_signed_integer(rest)?)))
    }
}
