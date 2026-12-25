//! Finds the rules that can apply to an element without trying all of them, and
//! keeps what they have in common for all elements.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::sync::Arc;

use aegis_css::{
    ComplexSelector, Declaration, MediaContext, Rule, SimpleSelector, StyleRule, Stylesheet,
};
use aegis_dom::{Document, NodeId};

use crate::StyleError;
use crate::engine::{Origin, contains_var_function};
use crate::logical::physical_declarations;
use crate::matching::pseudo_target;
use crate::parse::{Longhand, SpecifiedValue, parse_declaration_value};

/// The rules of all stylesheets that apply to a medium, in order. Selectors are
/// found by what the last element in them must have.
#[derive(Default)]
pub(crate) struct RuleIndex<'a> {
    rules: Vec<IndexedRule<'a>>,
    ids: HashMap<&'a str, Vec<SelectorPlace>>,
    classes: HashMap<&'a str, Vec<SelectorPlace>>,
    /// By name in lower case.
    types: HashMap<String, Vec<SelectorPlace>>,
    others: Vec<SelectorPlace>,
}

pub(crate) struct IndexedRule<'a> {
    pub(crate) origin: Origin,
    pub(crate) declarations: Vec<IndexedDeclaration<'a>>,
    rule: &'a StyleRule,
}

pub(crate) struct IndexedDeclaration<'a> {
    pub(crate) declaration: &'a Declaration,
    /// Address of the stylesheet, if it differs from the document.
    pub(crate) base: Option<&'a Arc<str>>,
    values: OnceCell<Option<LonghandValues>>,
}

pub(crate) type LonghandValues = Vec<(Longhand, SpecifiedValue)>;

/// A selector by the number of its rule and its number in there.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SelectorPlace {
    rule: usize,
    selector: usize,
}

impl<'a> RuleIndex<'a> {
    pub(crate) fn add(
        &mut self,
        stylesheet: &'a Stylesheet,
        origin: Origin,
        base: Option<&'a Arc<str>>,
        media: &MediaContext,
    ) {
        self.add_rules(&stylesheet.rules, origin, base, media);
    }

    fn add_rules(
        &mut self,
        rules: &'a [Rule],
        origin: Origin,
        base: Option<&'a Arc<str>>,
        media: &MediaContext,
    ) {
        for rule in rules {
            match rule {
                Rule::Style(rule) => self.add_rule(rule, origin, base),
                Rule::Media(rule) if rule.query.matches(media) => {
                    self.add_rules(&rule.rules, origin, base, media);
                }
                Rule::Media(_) => {}
            }
        }
    }

    fn add_rule(&mut self, rule: &'a StyleRule, origin: Origin, base: Option<&'a Arc<str>>) {
        for (number, selector) in rule.selectors.0.iter().enumerate() {
            // Other pseudo-elements never match, and one without declarations
            // has no effect.
            if selector.has_pseudo_element()
                && (pseudo_target(selector).is_none() || rule.declarations.is_empty())
            {
                continue;
            }
            let Some(last) = selector.compounds.last() else {
                continue;
            };
            let place = SelectorPlace {
                rule: self.rules.len(),
                selector: number,
            };
            let (mut class, mut name, mut id) = (None, None, None);
            for simple in &last.simples {
                match simple {
                    SimpleSelector::Id(value) => id = Some(value.as_str()),
                    SimpleSelector::Class(value) => class = Some(value.as_str()),
                    SimpleSelector::Type(value) => name = Some(value.to_ascii_lowercase()),
                    _ => {}
                }
            }
            let places = match (id, class, name) {
                (Some(id), ..) => self.ids.entry(id).or_default(),
                (_, Some(class), _) => self.classes.entry(class).or_default(),
                (.., Some(name)) => self.types.entry(name).or_default(),
                _ => &mut self.others,
            };
            places.push(place);
        }
        let declarations = rule.declarations.iter().map(|declaration| {
            let values = OnceCell::new();
            IndexedDeclaration {
                declaration,
                base,
                values,
            }
        });
        self.rules.push(IndexedRule {
            origin,
            declarations: declarations.collect(),
            rule,
        });
    }

    /// The rules that can apply to an element, in order, each with the selectors
    /// that can be the reason.
    pub(crate) fn candidates(
        &self,
        document: &Document,
        element: NodeId,
    ) -> Result<Vec<(&IndexedRule<'a>, Vec<&'a ComplexSelector>)>, StyleError> {
        let mut places = self.others.clone();
        let mut add = |found: Option<&Vec<SelectorPlace>>| {
            places.extend(found.into_iter().flatten().copied());
        };
        let name = document.tag_name(element)?;
        if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
            add(self.types.get(&name.to_ascii_lowercase()));
        } else {
            add(self.types.get(name));
        }
        if let Some(id) = document.attribute(element, "id")? {
            add(self.ids.get(id));
        }
        let classes = document.attribute(element, "class")?.unwrap_or_default();
        for class in classes.split_ascii_whitespace() {
            add(self.classes.get(class));
        }
        places.sort_unstable();
        // An element can name a class twice.
        places.dedup();
        let groups = places.chunk_by(|a, b| a.rule == b.rule);
        Ok(groups
            .map(|group| {
                let rule = &self.rules[group[0].rule];
                let selectors = &rule.rule.selectors.0;
                let selectors = group.iter().map(|place| &selectors[place.selector]);
                (rule, selectors.collect())
            })
            .collect())
    }
}

impl IndexedDeclaration<'_> {
    /// What the declaration means if that is the same for all elements. It is not
    /// if it uses variables or depends on the direction of text.
    pub(crate) fn common_values(&self) -> Option<&LonghandValues> {
        let values = self.values.get_or_init(|| {
            let Declaration { name, value, .. } = self.declaration;
            let depends =
                contains_var_function(value) || physical_declarations(name, value, false).is_some();
            (!depends).then(|| longhand_values(name, value, self.base).unwrap_or_default())
        });
        values.as_ref()
    }
}

/// The longhands that a declaration without variables sets. `None` if it is not
/// valid.
pub(crate) fn longhand_values(
    name: &str,
    value: &[aegis_css::ComponentValue],
    base: Option<&Arc<str>>,
) -> Option<LonghandValues> {
    let mut values = parse_declaration_value(name, value)?;
    if let Some(base) = base {
        for (_, value) in &mut values {
            if let SpecifiedValue::Layers(layers) = value {
                layers.set_base(base);
            }
        }
    }
    Some(values)
}
