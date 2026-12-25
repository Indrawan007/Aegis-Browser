//! Selector matching against the arena DOM.

use aegis_css::{
    AttributeOperator, AttributeSelector, Combinator, ComplexSelector, CompoundSelector,
    NthPattern, PseudoClass, SelectorList, SimpleSelector,
};
use aegis_dom::{ControlKind, Document, NodeId, NodeKind};

use crate::StyleError;
use crate::computed::PseudoKind;

/// Evaluate a complex selector against `element`. `:scope` stands for `scope`, or
/// for the root element if there is none.
pub fn matches_selector(
    document: &Document,
    element: NodeId,
    selector: &ComplexSelector,
    scope: Option<NodeId>,
) -> Result<bool, StyleError> {
    if selector.has_pseudo_element() {
        return Ok(false);
    }
    matches_originating_element(document, element, selector, scope)
}

/// The pseudo-element a selector ends in, if it is `::before` or `::after`.
pub(crate) fn pseudo_target(selector: &ComplexSelector) -> Option<PseudoKind> {
    selector
        .compounds
        .last()?
        .simples
        .iter()
        .find_map(|simple| match simple {
            SimpleSelector::PseudoElement(name) => PseudoKind::parse(name),
            _ => None,
        })
}

/// Whether `selector` stands for the `kind` pseudo-element of `element`.
pub(crate) fn matches_pseudo_element(
    document: &Document,
    element: NodeId,
    selector: &ComplexSelector,
    kind: PseudoKind,
) -> Result<bool, StyleError> {
    let is_kind = selector.compounds.last().is_some_and(|compound| {
        compound.simples.iter().any(|simple| {
            matches!(
                simple,
                SimpleSelector::PseudoElement(name) if PseudoKind::parse(name) == Some(kind)
            )
        })
    });
    Ok(is_kind && matches_originating_element(document, element, selector, None)?)
}

fn matches_originating_element(
    document: &Document,
    element: NodeId,
    selector: &ComplexSelector,
    scope: Option<NodeId>,
) -> Result<bool, StyleError> {
    if selector.compounds.is_empty() || selector.compounds.len() != selector.combinators.len() + 1 {
        return Ok(false);
    }
    matches_at(
        document,
        element,
        selector,
        scope,
        selector.compounds.len() - 1,
    )
}

fn matches_at(
    document: &Document,
    element: NodeId,
    selector: &ComplexSelector,
    scope: Option<NodeId>,
    compound_index: usize,
) -> Result<bool, StyleError> {
    if !matches_compound(
        document,
        element,
        &selector.compounds[compound_index],
        scope,
    )? {
        return Ok(false);
    }
    if compound_index == 0 {
        return Ok(true);
    }
    let combinator = selector.combinators[compound_index - 1];
    match combinator {
        Combinator::Child => {
            if let Some(parent) = parent_element(document, element)? {
                matches_at(document, parent, selector, scope, compound_index - 1)
            } else {
                Ok(false)
            }
        }
        Combinator::Descendant => {
            let mut current = parent_element(document, element)?;
            while let Some(ancestor) = current {
                if matches_at(document, ancestor, selector, scope, compound_index - 1)? {
                    return Ok(true);
                }
                current = parent_element(document, ancestor)?;
            }
            Ok(false)
        }
        Combinator::NextSibling => {
            if let Some(sibling) = previous_element_sibling(document, element)? {
                matches_at(document, sibling, selector, scope, compound_index - 1)
            } else {
                Ok(false)
            }
        }
        Combinator::SubsequentSibling => {
            let mut current = previous_element_sibling(document, element)?;
            while let Some(sibling) = current {
                if matches_at(document, sibling, selector, scope, compound_index - 1)? {
                    return Ok(true);
                }
                current = previous_element_sibling(document, sibling)?;
            }
            Ok(false)
        }
    }
}

fn matches_compound(
    document: &Document,
    element: NodeId,
    compound: &CompoundSelector,
    scope: Option<NodeId>,
) -> Result<bool, StyleError> {
    for simple in &compound.simples {
        if !matches_simple(document, element, simple, scope)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn matches_simple(
    document: &Document,
    element: NodeId,
    simple: &SimpleSelector,
    scope: Option<NodeId>,
) -> Result<bool, StyleError> {
    match simple {
        SimpleSelector::Universal => Ok(true),
        SimpleSelector::Type(name) => Ok(document.tag_name(element)?.eq_ignore_ascii_case(name)),
        SimpleSelector::Id(id) => Ok(document
            .attribute(element, "id")?
            .is_some_and(|value| value == id)),
        SimpleSelector::Class(class) => Ok(document
            .attribute(element, "class")?
            .is_some_and(|value| value.split_ascii_whitespace().any(|token| token == class))),
        SimpleSelector::Attribute(attribute) => matches_attribute(document, element, attribute),
        SimpleSelector::PseudoClass(pseudo) => matches_pseudo(document, element, pseudo, scope),
        // The rest of the compound is about the element it belongs to.
        SimpleSelector::PseudoElement(_) => Ok(true),
    }
}

fn matches_attribute(
    document: &Document,
    element: NodeId,
    selector: &AttributeSelector,
) -> Result<bool, StyleError> {
    let Some(actual) = document.attribute(element, &selector.name)? else {
        return Ok(false);
    };
    let Some(operator) = selector.operator else {
        return Ok(true);
    };
    let Some(expected_raw) = selector.value.as_deref() else {
        return Ok(false);
    };
    let (actual_owned, expected_owned);
    let (actual, expected) = if selector.case_insensitive {
        actual_owned = actual.to_ascii_lowercase();
        expected_owned = expected_raw.to_ascii_lowercase();
        (actual_owned.as_str(), expected_owned.as_str())
    } else {
        (actual, expected_raw)
    };
    let matched = match operator {
        AttributeOperator::Equals => actual == expected,
        AttributeOperator::Includes => {
            !expected.is_empty()
                && !expected.contains(char::is_whitespace)
                && actual
                    .split_ascii_whitespace()
                    .any(|token| token == expected)
        }
        AttributeOperator::DashMatch => {
            actual == expected
                || (!expected.is_empty()
                    && actual.len() > expected.len()
                    && actual.starts_with(expected)
                    && actual.as_bytes().get(expected.len()) == Some(&b'-'))
        }
        AttributeOperator::Prefix => !expected.is_empty() && actual.starts_with(expected),
        AttributeOperator::Suffix => !expected.is_empty() && actual.ends_with(expected),
        AttributeOperator::Substring => !expected.is_empty() && actual.contains(expected),
    };
    Ok(matched)
}

fn matches_pseudo(
    document: &Document,
    element: NodeId,
    pseudo: &PseudoClass,
    scope: Option<NodeId>,
) -> Result<bool, StyleError> {
    let is_root = || -> Result<bool, StyleError> {
        Ok(document.node(element)?.parent() == Some(document.root()))
    };
    match pseudo {
        PseudoClass::Root => is_root(),
        PseudoClass::Scope => scope.map_or_else(is_root, |scope| Ok(scope == element)),
        PseudoClass::Empty => {
            for &child in document.node(element)?.children() {
                match document.node(child)?.kind() {
                    NodeKind::Element(_) => return Ok(false),
                    NodeKind::Text(text) if !text.is_empty() => return Ok(false),
                    _ => {}
                }
            }
            Ok(true)
        }
        PseudoClass::FirstChild => Ok(child_index(document, element, false, false) == Some(1)),
        PseudoClass::LastChild => Ok(child_index(document, element, true, false) == Some(1)),
        PseudoClass::OnlyChild => {
            let forward = child_index(document, element, false, false);
            let backward = child_index(document, element, true, false);
            Ok(forward == Some(1) && backward == Some(1))
        }
        PseudoClass::FirstOfType => Ok(child_index(document, element, false, true) == Some(1)),
        PseudoClass::LastOfType => Ok(child_index(document, element, true, true) == Some(1)),
        PseudoClass::OnlyOfType => {
            let forward = child_index(document, element, false, true);
            let backward = child_index(document, element, true, true);
            Ok(forward == Some(1) && backward == Some(1))
        }
        PseudoClass::NthChild(pattern) => Ok(pattern_matches_index(
            document, element, *pattern, false, false,
        )?),
        PseudoClass::NthLastChild(pattern) => Ok(pattern_matches_index(
            document, element, *pattern, true, false,
        )?),
        PseudoClass::NthOfType(pattern) => Ok(pattern_matches_index(
            document, element, *pattern, false, true,
        )?),
        PseudoClass::NthLastOfType(pattern) => Ok(pattern_matches_index(
            document, element, *pattern, true, true,
        )?),
        PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
            let matched = matches_selector_list(document, element, list, scope)?;
            Ok(if matches!(pseudo, PseudoClass::Not(_)) {
                !matched
            } else {
                matched
            })
        }
        PseudoClass::Link => {
            let tag = document.tag_name(element)?;
            Ok((tag == "a" || tag == "area") && document.attribute(element, "href")?.is_some())
        }
        PseudoClass::Checked => Ok(document.is_checked(element)),
        PseudoClass::Disabled => Ok(document.is_disabled(element)),
        PseudoClass::Enabled => {
            let can_be_disabled = matches!(
                document.tag_name(element)?,
                "button" | "input" | "select" | "textarea" | "option" | "optgroup" | "fieldset"
            );
            Ok(can_be_disabled && !document.is_disabled(element))
        }
        PseudoClass::Focus => Ok(document.focus().is_some_and(|it| it.node == element)),
        PseudoClass::FocusVisible => Ok(document.focus().is_some_and(|focus| {
            let has_text = document
                .control_kind(element)
                .is_some_and(ControlKind::has_text);
            focus.node == element && (focus.by_keyboard || has_text)
        })),
        PseudoClass::FocusWithin => {
            let Some(focus) = document.focus() else {
                return Ok(false);
            };
            let mut ancestors = document.ancestors(focus.node)?;
            Ok(focus.node == element || ancestors.any(|ancestor| ancestor == element))
        }
        PseudoClass::PlaceholderShown => Ok(document
            .control_kind(element)
            .is_some_and(ControlKind::has_text)
            && document
                .attribute(element, "placeholder")?
                .is_some_and(|text| !text.is_empty())
            && document.control_text(element).is_empty()),
        PseudoClass::ReadOnly => Ok(!document.is_editable(element)),
        PseudoClass::ReadWrite => Ok(document.is_editable(element)),
        PseudoClass::Required | PseudoClass::Optional => {
            let is_control = matches!(document.tag_name(element)?, "input" | "select" | "textarea");
            let is_required = document.attribute(element, "required")?.is_some();
            Ok(is_control && is_required == (*pseudo == PseudoClass::Required))
        }
        PseudoClass::Visited | PseudoClass::Hover | PseudoClass::Active | PseudoClass::Target => {
            Ok(false)
        }
    }
}

fn matches_selector_list(
    document: &Document,
    element: NodeId,
    list: &SelectorList,
    scope: Option<NodeId>,
) -> Result<bool, StyleError> {
    for selector in &list.0 {
        if matches_selector(document, element, selector, scope)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn child_index(document: &Document, element: NodeId, from_end: bool, of_type: bool) -> Option<i32> {
    let parent = document.node(element).ok()?.parent()?;
    let siblings = document.node(parent).ok()?.children();
    let tag = if of_type {
        Some(document.tag_name(element).ok()?)
    } else {
        None
    };
    let mut index = 0_i32;
    let iter: Box<dyn Iterator<Item = &NodeId>> = if from_end {
        Box::new(siblings.iter().rev())
    } else {
        Box::new(siblings.iter())
    };
    for &sibling in iter {
        let node = document.node(sibling).ok()?;
        if !node.is_element() {
            continue;
        }
        if let Some(tag) = tag {
            if !document.tag_name(sibling).ok()?.eq_ignore_ascii_case(tag) {
                continue;
            }
        }
        index += 1;
        if sibling == element {
            return Some(index);
        }
    }
    None
}

fn pattern_matches_index(
    document: &Document,
    element: NodeId,
    pattern: NthPattern,
    from_end: bool,
    of_type: bool,
) -> Result<bool, StyleError> {
    Ok(child_index(document, element, from_end, of_type)
        .is_some_and(|index| pattern.matches(index)))
}

fn parent_element(document: &Document, node: NodeId) -> Result<Option<NodeId>, StyleError> {
    let Some(parent) = document.node(node)?.parent() else {
        return Ok(None);
    };
    if document.node(parent)?.is_element() {
        Ok(Some(parent))
    } else {
        Ok(None)
    }
}

fn previous_element_sibling(
    document: &Document,
    node: NodeId,
) -> Result<Option<NodeId>, StyleError> {
    let Some(parent) = document.node(node)?.parent() else {
        return Ok(None);
    };
    let children = document.node(parent)?.children();
    let Some(position) = children.iter().position(|&child| child == node) else {
        return Ok(None);
    };
    for &sibling in children[..position].iter().rev() {
        if document.node(sibling)?.is_element() {
            return Ok(Some(sibling));
        }
    }
    Ok(None)
}
