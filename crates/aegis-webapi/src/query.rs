//! Element lookups for scripts.

use aegis_css::SelectorList;
use aegis_dom::{Document, NodeId};
use aegis_js::JsError;
use aegis_style::matches_selector;

use crate::state::WebState;

fn error(error: impl std::fmt::Display) -> JsError {
    JsError::host(error.to_string())
}

fn parse(selector: &str) -> Result<SelectorList, JsError> {
    let mut list = SelectorList::parse_str(selector)
        .ok_or_else(|| JsError::host(format!("`{selector}` is not a valid selector")))?;
    // Pseudo-elements are not in the document.
    list.0.retain(|selector| !selector.has_pseudo_element());
    Ok(list)
}

fn is_element(document: &Document, node: NodeId) -> bool {
    document.node(node).is_ok_and(|node| node.is_element())
}

/// Whether an element matches one of the selectors. `:scope` stands for `scope`,
/// or for the root element if that is the document.
fn matches_list(
    document: &Document,
    element: NodeId,
    list: &SelectorList,
    scope: NodeId,
) -> Result<bool, JsError> {
    let scope = (scope != document.root()).then_some(scope);
    for selector in &list.0 {
        if matches_selector(document, element, selector, scope).map_err(error)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Elements below `root`, in document order.
fn elements(document: &Document, root: NodeId) -> Result<impl Iterator<Item = NodeId>, JsError> {
    Ok(document
        .descendants(root)
        .map_err(error)?
        .filter(move |&node| node != root && is_element(document, node)))
}

pub(crate) fn select(
    state: &WebState,
    root: NodeId,
    selector: &str,
) -> Result<Vec<NodeId>, JsError> {
    let list = parse(selector)?;
    let mut found = Vec::new();
    for node in elements(&state.document, root)? {
        if matches_list(&state.document, node, &list, root)? {
            found.push(node);
        }
    }
    Ok(found)
}

pub(crate) fn select_first(
    state: &WebState,
    root: NodeId,
    selector: &str,
) -> Result<Option<NodeId>, JsError> {
    let list = parse(selector)?;
    for node in elements(&state.document, root)? {
        if matches_list(&state.document, node, &list, root)? {
            return Ok(Some(node));
        }
    }
    Ok(None)
}

pub(crate) fn matches(state: &WebState, node: NodeId, selector: &str) -> Result<bool, JsError> {
    let list = parse(selector)?;
    Ok(is_element(&state.document, node) && matches_list(&state.document, node, &list, node)?)
}

pub(crate) fn closest(
    state: &WebState,
    node: NodeId,
    selector: &str,
) -> Result<Option<NodeId>, JsError> {
    let list = parse(selector)?;
    let ancestors = state.document.ancestors(node).map_err(error)?;
    let scope = node;
    for node in std::iter::once(node).chain(ancestors) {
        let is_candidate = is_element(&state.document, node) && !state.roots.contains_key(&node);
        if is_candidate && matches_list(&state.document, node, &list, scope)? {
            return Ok(Some(node));
        }
    }
    Ok(None)
}

pub(crate) fn by_tag_name(
    state: &WebState,
    root: NodeId,
    name: &str,
) -> Result<Vec<NodeId>, JsError> {
    let document = &state.document;
    Ok(elements(document, root)?
        .filter(|&node| {
            name == "*"
                || document
                    .tag_name(node)
                    .is_ok_and(|tag| tag.eq_ignore_ascii_case(name))
        })
        .collect())
}

pub(crate) fn by_class_name(
    state: &WebState,
    root: NodeId,
    names: &str,
) -> Result<Vec<NodeId>, JsError> {
    let document = &state.document;
    let names: Vec<&str> = names.split_ascii_whitespace().collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    Ok(elements(document, root)?
        .filter(|&node| {
            let classes = document.attribute(node, "class").ok().flatten();
            classes.is_some_and(|classes| {
                names
                    .iter()
                    .all(|name| classes.split_ascii_whitespace().any(|class| class == *name))
            })
        })
        .collect())
}

pub(crate) fn by_id(state: &WebState, root: NodeId, id: &str) -> Result<Option<NodeId>, JsError> {
    let document = &state.document;
    Ok(elements(document, root)?.find(|&node| document.attribute(node, "id") == Ok(Some(id))))
}

pub(crate) fn child_elements(document: &Document, node: NodeId) -> Result<Vec<NodeId>, JsError> {
    let children = document.node(node).map_err(error)?.children();
    Ok(children
        .iter()
        .copied()
        .filter(|&child| is_element(document, child))
        .collect())
}

/// The closest element after (`step` 1) or before (`step` -1) a node.
pub(crate) fn sibling_element(
    document: &Document,
    node: NodeId,
    step: isize,
) -> Result<Option<NodeId>, JsError> {
    let Some(parent) = document.node(node).map_err(error)?.parent() else {
        return Ok(None);
    };
    let siblings = document.node(parent).map_err(error)?.children();
    let mut position = siblings.iter().position(|&sibling| sibling == node);
    while let Some(index) = position.and_then(|index| index.checked_add_signed(step)) {
        match siblings.get(index) {
            Some(&sibling) if is_element(document, sibling) => return Ok(Some(sibling)),
            Some(_) => position = Some(index),
            None => break,
        }
    }
    Ok(None)
}
