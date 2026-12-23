//! Math functions: `calc()`, `min()`, `max()`, and `clamp()`.

use std::sync::Arc;

use crate::parser::{BlockKind, ComponentValue, trim_whitespace};
use crate::tokenizer::Token;
use crate::values::{Length, LengthContext, LengthPercentage, LengthUnit};

const MAX_DEPTH: usize = 32;
const MAX_OPERANDS: usize = 256;

/// A length that is calculated from other lengths and percentages.
#[derive(Clone, Debug, PartialEq)]
pub struct Calc(Arc<Node>);

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Length(Length),
    Percent(f32),
    Sum(Vec<Node>),
    Product(Box<Node>, f32),
    Min(Vec<Node>),
    Max(Vec<Node>),
}

/// The result of a math function.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MathValue {
    Number(f64),
    Length(Calc),
}

impl Calc {
    /// Whether the result depends on a percentage.
    #[must_use]
    pub fn has_percentage(&self) -> bool {
        self.0.has_percentage()
    }

    /// Resolve all units, so that only percentages are left to be resolved.
    #[must_use]
    pub fn compute(&self, context: &LengthContext) -> LengthPercentage {
        if self.has_percentage() {
            LengthPercentage::Calc(Self(Arc::new(self.0.compute(context))))
        } else {
            LengthPercentage::Length(Length::new(self.to_px(context, 0.0), LengthUnit::Px))
        }
    }

    /// The result in CSS pixels. Percentages refer to `percent_basis`.
    #[must_use]
    pub fn to_px(&self, context: &LengthContext, percent_basis: f32) -> f32 {
        finite(self.0.compute(context).resolve(percent_basis))
    }

    /// The result in CSS pixels of a value returned by [`Calc::compute`].
    #[must_use]
    pub fn resolve(&self, percent_basis: f32) -> f32 {
        finite(self.0.resolve(percent_basis))
    }
}

impl Node {
    fn has_percentage(&self) -> bool {
        match self {
            Self::Length(_) => false,
            Self::Percent(_) => true,
            Self::Product(node, _) => node.has_percentage(),
            Self::Sum(nodes) | Self::Min(nodes) | Self::Max(nodes) => {
                nodes.iter().any(Self::has_percentage)
            }
        }
    }

    fn compute(&self, context: &LengthContext) -> Self {
        let all = |nodes: &[Self]| nodes.iter().map(|node| node.compute(context)).collect();
        match self {
            Self::Length(length) => {
                let px = length.to_px(context).unwrap_or(0.0);
                Self::Length(Length::new(px, LengthUnit::Px))
            }
            Self::Percent(percent) => Self::Percent(*percent),
            Self::Product(node, factor) => Self::Product(Box::new(node.compute(context)), *factor),
            Self::Sum(nodes) => Self::Sum(all(nodes)),
            Self::Min(nodes) => Self::Min(all(nodes)),
            Self::Max(nodes) => Self::Max(all(nodes)),
        }
    }

    fn resolve(&self, basis: f32) -> f32 {
        let all = |nodes: &'_ [Self]| -> Vec<f32> {
            nodes.iter().map(|node| node.resolve(basis)).collect()
        };
        match self {
            Self::Length(length) => length.value,
            Self::Percent(percent) => basis * percent / 100.0,
            Self::Product(node, factor) => node.resolve(basis) * factor,
            Self::Sum(nodes) => all(nodes).into_iter().sum(),
            Self::Min(nodes) => all(nodes).into_iter().fold(f32::INFINITY, f32::min),
            Self::Max(nodes) => all(nodes).into_iter().fold(f32::NEG_INFINITY, f32::max),
        }
    }
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// Parse a single math function.
pub(crate) fn parse_math(values: &[ComponentValue]) -> Option<MathValue> {
    let [ComponentValue::Function { name, arguments }] = trim_whitespace(values) else {
        return None;
    };
    let mut parser = Parser { operands: 0 };
    Some(match parser.function(name, arguments, 0)? {
        Operand::Number(number) => MathValue::Number(number),
        Operand::Length(node) => MathValue::Length(Calc(Arc::new(node))),
    })
}

/// A part of a calculation. Numbers are calculated right away.
enum Operand {
    Number(f64),
    Length(Node),
}

struct Parser {
    operands: usize,
}

impl Parser {
    fn function(
        &mut self,
        name: &str,
        arguments: &[ComponentValue],
        depth: usize,
    ) -> Option<Operand> {
        if depth > MAX_DEPTH {
            return None;
        }
        match name.to_ascii_lowercase().as_str() {
            "calc" | "-webkit-calc" | "-moz-calc" => self.sum(arguments, depth + 1),
            "min" => minimum(self.arguments(arguments, depth + 1)?),
            "max" => maximum(self.arguments(arguments, depth + 1)?),
            "clamp" => {
                let arguments = self.arguments(arguments, depth + 1)?;
                let [lowest, value, highest] = <[Operand; 3]>::try_from(arguments).ok()?;
                // The lower limit wins.
                maximum(vec![lowest, minimum(vec![value, highest])?])
            }
            _ => None,
        }
    }

    fn arguments(&mut self, values: &[ComponentValue], depth: usize) -> Option<Vec<Operand>> {
        values
            .split(|value| matches!(value, ComponentValue::Token(Token::Comma)))
            .map(|argument| self.sum(argument, depth))
            .collect()
    }

    fn sum(&mut self, values: &[ComponentValue], depth: usize) -> Option<Operand> {
        let is_space =
            |index: usize| values.get(index).is_some_and(ComponentValue::is_whitespace);
        let mut terms = Vec::new();
        let mut start = 0;
        let mut sign = 1.0;
        for (index, value) in values.iter().enumerate() {
            let next_sign = match value {
                ComponentValue::Token(Token::Delim('+')) => 1.0,
                ComponentValue::Token(Token::Delim('-')) => -1.0,
                _ => continue,
            };
            // Without spaces, the sign would belong to a number.
            if index == 0 || !is_space(index - 1) || !is_space(index + 1) {
                return None;
            }
            terms.push(scale(self.product(&values[start..index], depth)?, sign)?);
            start = index + 1;
            sign = next_sign;
        }
        terms.push(scale(self.product(&values[start..], depth)?, sign)?);
        if terms.len() == 1 {
            return terms.pop();
        }
        combine(terms, |numbers| numbers.iter().sum(), Node::Sum)
    }

    fn product(&mut self, values: &[ComponentValue], depth: usize) -> Option<Operand> {
        let mut result = None;
        let mut start = 0;
        let mut divides = false;
        for index in 0..=values.len() {
            let next_divides = match values.get(index) {
                None => false,
                Some(ComponentValue::Token(Token::Delim('*'))) => false,
                Some(ComponentValue::Token(Token::Delim('/'))) => true,
                Some(_) => continue,
            };
            let operand = self.operand(&values[start..index], depth)?;
            result = Some(match (result, operand) {
                (None, operand) => operand,
                (Some(left), Operand::Number(right)) if divides => {
                    if right == 0.0 {
                        return None;
                    }
                    scale(left, 1.0 / right)?
                }
                (Some(left), Operand::Number(right)) => scale(left, right)?,
                (Some(Operand::Number(left)), right) if !divides => scale(right, left)?,
                _ => return None,
            });
            start = index + 1;
            divides = next_divides;
        }
        result
    }

    fn operand(&mut self, values: &[ComponentValue], depth: usize) -> Option<Operand> {
        self.operands += 1;
        if depth > MAX_DEPTH || self.operands > MAX_OPERANDS {
            return None;
        }
        let values = trim_whitespace(values);
        let [value] = values else {
            return None;
        };
        match value {
            ComponentValue::Token(Token::Number { value, .. }) => Some(Operand::Number(*value)),
            ComponentValue::Token(Token::Percentage(value)) if value.is_finite() => {
                Some(Operand::Length(Node::Percent(*value as f32)))
            }
            ComponentValue::Token(Token::Dimension { .. }) => {
                Length::parse(values).map(|length| Operand::Length(Node::Length(length)))
            }
            ComponentValue::Block {
                kind: BlockKind::Paren,
                values,
            } => self.sum(values, depth + 1),
            ComponentValue::Function { name, arguments } => {
                self.function(name, arguments, depth + 1)
            }
            _ => None,
        }
    }
}

fn scale(operand: Operand, factor: f64) -> Option<Operand> {
    if !factor.is_finite() {
        return None;
    }
    Some(match operand {
        Operand::Number(number) => Operand::Number(number * factor),
        Operand::Length(node) if factor == 1.0 => Operand::Length(node),
        Operand::Length(node) => Operand::Length(Node::Product(Box::new(node), factor as f32)),
    })
}

fn minimum(operands: Vec<Operand>) -> Option<Operand> {
    let smallest = |numbers: &[f64]| numbers.iter().copied().fold(f64::INFINITY, f64::min);
    combine(operands, smallest, Node::Min)
}

fn maximum(operands: Vec<Operand>) -> Option<Operand> {
    let largest = |numbers: &[f64]| numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    combine(operands, largest, Node::Max)
}

/// Numbers and lengths cannot be mixed.
fn combine(
    operands: Vec<Operand>,
    calculate: impl Fn(&[f64]) -> f64,
    node: impl Fn(Vec<Node>) -> Node,
) -> Option<Operand> {
    let mut numbers = Vec::new();
    let mut nodes = Vec::new();
    for operand in operands {
        match operand {
            Operand::Number(number) => numbers.push(number),
            Operand::Length(node) => nodes.push(node),
        }
    }
    if nodes.is_empty() {
        let result = calculate(&numbers);
        result.is_finite().then_some(Operand::Number(result))
    } else {
        numbers.is_empty().then(|| Operand::Length(node(nodes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_component_values;

    const CONTEXT: LengthContext = LengthContext {
        font_size: 20.0,
        root_font_size: 10.0,
        viewport_width: 1000.0,
        viewport_height: 500.0,
    };

    fn length(css: &str) -> Option<f32> {
        match parse_math(&parse_component_values(css))? {
            MathValue::Length(calc) => Some(calc.to_px(&CONTEXT, 300.0)),
            MathValue::Number(_) => None,
        }
    }

    fn number(css: &str) -> Option<f64> {
        match parse_math(&parse_component_values(css))? {
            MathValue::Number(number) => Some(number),
            MathValue::Length(_) => None,
        }
    }

    #[test]
    fn calculates_lengths() {
        for (css, expected) in [
            ("calc(100% - 20px)", 280.0),
            ("calc(1em + 2rem)", 40.0),
            ("calc(100% / 3 - 2 * 1em - 2 * 5px)", 50.0),
            ("calc((100% - 10px) * 0.5)", 145.0),
            ("calc(-1 * (10px - 4px))", -6.0),
            ("calc(10px - -4px)", 14.0),
            ("min(100%, 200px)", 200.0),
            ("max(10px, 5vw, 2em)", 50.0),
            ("clamp(1rem, 50%, 100px)", 100.0),
            ("clamp(1rem, 1%, 100px)", 10.0),
            ("clamp(200px, 50%, 100px)", 200.0),
            ("calc(100% - min(50%, 20px + 1em))", 260.0),
            ("CALC(10px*2)", 20.0),
        ] {
            let actual = length(css).unwrap_or(f32::NAN);
            assert!((actual - expected).abs() < 0.01, "{css}: {actual}");
        }
    }

    #[test]
    fn calculates_numbers() {
        assert_eq!(number("calc(1 + 2 * 3)"), Some(7.0));
        assert_eq!(number("calc((1 + 2) / 4)"), Some(0.75));
        assert_eq!(number("max(1, 5, 3)"), Some(5.0));
        assert_eq!(number("calc(10px)"), None);
    }

    #[test]
    fn rejects_invalid_calculations() {
        for css in [
            "calc()",
            "calc(1px+2px)",
            "calc(1px + )",
            "calc(+ 1px)",
            "calc(1px 2px)",
            "calc(1px + 2)",
            "calc(1px * 2px)",
            "calc(2 / 1px)",
            "calc(1px / 0)",
            "calc(1px + 2foo)",
            "clamp(1px, 2px)",
            "min(1px,)",
            "round(1px, 2px)",
            "10px",
        ] {
            assert_eq!(parse_math(&parse_component_values(css)), None, "{css}");
        }
    }

    #[test]
    fn huge_calculations_are_rejected() {
        let deep = format!("{}1px{}", "calc(".repeat(2000), ")".repeat(2000));
        assert_eq!(parse_math(&parse_component_values(&deep)), None);
        let long = format!("calc(1px{})", " + 1px".repeat(5000));
        assert_eq!(parse_math(&parse_component_values(&long)), None);
    }
}
