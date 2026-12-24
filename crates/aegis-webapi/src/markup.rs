//! HTML text to nodes and back: `innerHTML`, `outerHTML`, and
//! `insertAdjacentHTML`. Also copies of nodes.

use aegis_dom::{Document, NodeId, NodeKind};
use aegis_html::{parse_document, parse_document_with_scripts};
use aegis_js::JsError;

use crate::state::{RootKind, WebState};

const VOID_ELEMENTS: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

fn error(error: impl std::fmt::Display) -> JsError {
    JsError::host(error.to_string())
}

/// Elements whose text is not markup.
fn holds_raw_text(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript"
    )
}

pub(crate) fn set_inner_html(
    state: &mut WebState,
    element: NodeId,
    html: &str,
) -> Result<Vec<NodeId>, JsError> {
    let nodes = parse_fragment(state, element, html)?;
    let container = state.container_mut(element)?;
    state
        .document
        .set_text_content(container, "")
        .map_err(error)?;
    insert(state, container, &nodes, None)?;
    Ok(nodes)
}

pub(crate) fn insert_adjacent_html(
    state: &mut WebState,
    element: NodeId,
    position: &str,
    html: &str,
) -> Result<Vec<NodeId>, JsError> {
    let document = &state.document;
    let node = document.node(element).map_err(error)?;
    let (parent, before) = match position.to_ascii_lowercase().as_str() {
        "beforebegin" => (node.parent(), Some(element)),
        "afterbegin" => (Some(element), node.first_child()),
        "beforeend" => (Some(element), None),
        "afterend" => (
            node.parent(),
            document.next_sibling(element).map_err(error)?,
        ),
        _ => return Err(JsError::host(format!("`{position}` is not a position"))),
    };
    let parent = parent
        .filter(|&parent| parent != document.root())
        .ok_or_else(|| JsError::host("the element has no parent element"))?;
    let nodes = parse_fragment(state, parent, html)?;
    insert(state, parent, &nodes, before)?;
    Ok(nodes)
}

fn insert(
    state: &mut WebState,
    parent: NodeId,
    nodes: &[NodeId],
    before: Option<NodeId>,
) -> Result<(), JsError> {
    for &node in nodes {
        state
            .document
            .insert_before(parent, node, before)
            .map_err(error)?;
    }
    Ok(())
}

pub(crate) fn is_inside_svg(document: &Document, element: NodeId) -> bool {
    std::iter::successors(Some(element), |&node| document.node(node).ok()?.parent())
        .filter_map(|node| document.tag_name(node).ok())
        .find(|name| matches!(*name, "svg" | "foreignobject"))
        .is_some_and(|name| name == "svg")
}

/// Parse HTML as the content of `context`. Returns nodes without a parent.
fn parse_fragment(
    state: &mut WebState,
    context: NodeId,
    html: &str,
) -> Result<Vec<NodeId>, JsError> {
    let tag = state.document.tag_name(context).map_err(error)?;
    if html.is_empty() {
        return Ok(Vec::new());
    }
    if holds_raw_text(tag) || matches!(tag, "title" | "textarea") {
        return Ok(vec![state.document.create_text(html)]);
    }
    // The parser only accepts rows and cells inside a table.
    let ancestors: &[&str] = match tag {
        "table" => &["table"],
        "thead" | "tbody" | "tfoot" => &["table", "tbody"],
        "tr" => &["table", "tbody", "tr"],
        "select" => &["select"],
        "template" => &["template"],
        _ if is_inside_svg(&state.document, context) => &["svg"],
        _ => &[],
    };
    let mut source = String::from("<!doctype html><body>");
    for ancestor in ancestors {
        source.push_str(&format!("<{ancestor}>"));
    }
    source.push_str(html);
    let parse = if state.runs_scripts {
        parse_document_with_scripts
    } else {
        parse_document
    };
    let fragment = parse(&source).map_err(error)?;

    let mut container = fragment
        .document_element()
        .and_then(|root| fragment.node(root).ok()?.last_child());
    for _ in ancestors {
        container = container.and_then(|node| fragment.node(node).ok()?.first_child());
    }
    let container = container.ok_or_else(|| JsError::host("the HTML could not be parsed"))?;

    let mut roots = Vec::new();
    for &node in fragment.node(container).map_err(error)?.children() {
        roots.extend(import(state, &fragment, node)?);
    }
    Ok(roots)
}

/// Parse HTML as a page of its own. Returns the node that stands for it.
pub(crate) fn parse_page(state: &mut WebState, html: &str) -> Result<NodeId, JsError> {
    let page = parse_document(html).map_err(error)?;
    let root = state.create_root(RootKind::Document)?;
    for &node in page.node(page.root()).map_err(error)?.children() {
        if let Some(copy) = import(state, &page, node)? {
            state.document.append_child(root, copy).map_err(error)?;
        }
    }
    Ok(root)
}

/// Copy a node with everything below it into the page's document.
fn import(
    state: &mut WebState,
    source: &Document,
    node: NodeId,
) -> Result<Option<NodeId>, JsError> {
    let node = source.node(node).map_err(error)?;
    let Some(root) = copy_node(state, node.kind(), true)? else {
        return Ok(None);
    };
    let mut pending = vec![(node, root)];
    while let Some((node, copy)) = pending.pop() {
        let container = state.container_mut(copy)?;
        for &child in node.children() {
            let child = source.node(child).map_err(error)?;
            if let Some(child_copy) = copy_node(state, child.kind(), true)? {
                state
                    .document
                    .append_child(container, child_copy)
                    .map_err(error)?;
                pending.push((child, child_copy));
            }
        }
    }
    Ok(Some(root))
}

/// Copy a node of the page.
pub(crate) fn clone_node(
    state: &mut WebState,
    node: NodeId,
    deep: bool,
) -> Result<NodeId, JsError> {
    let root = match state.roots.get(&node) {
        Some(&kind) => state.create_root(kind)?,
        None => clone_one(state, node)?
            .ok_or_else(|| JsError::host("this kind of node cannot be copied"))?,
    };
    let mut pending = vec![(node, root)];
    while let Some((node, copy)) = pending.pop() {
        if !deep {
            break;
        }
        let container = state.container_mut(copy)?;
        let source = state.document.node(state.container(node));
        let children = source.map_err(error)?.children().to_vec();
        for child in children {
            if let Some(child_copy) = clone_one(state, child)? {
                state
                    .document
                    .append_child(container, child_copy)
                    .map_err(error)?;
                pending.push((child, child_copy));
            }
        }
    }
    Ok(root)
}

fn clone_one(state: &mut WebState, node: NodeId) -> Result<Option<NodeId>, JsError> {
    let kind = state.document.node(node).map_err(error)?.kind().clone();
    let is_done = state.executed_scripts.contains(&node);
    let copy = copy_node(state, &kind, is_done)?;
    if let Some(copy) = copy {
        state.document.copy_control(node, copy);
    }
    Ok(copy)
}

/// Create a node like another one, without its children. If it is a script,
/// `is_done` tells that it must not run.
fn copy_node(
    state: &mut WebState,
    kind: &NodeKind,
    is_done: bool,
) -> Result<Option<NodeId>, JsError> {
    Ok(match kind {
        NodeKind::Element(element) => {
            let copy = state
                .document
                .create_element(element.name())
                .map_err(error)?;
            for attribute in element.attributes() {
                state
                    .document
                    .set_attribute(copy, &attribute.name, &attribute.value)
                    .map_err(error)?;
            }
            if element.name() == "script" && is_done {
                state.executed_scripts.insert(copy);
            }
            Some(copy)
        }
        NodeKind::Text(text) => Some(state.document.create_text(text.as_str())),
        NodeKind::Comment(text) => Some(state.document.create_comment(text.as_str())),
        NodeKind::Document | NodeKind::Doctype(_) => None,
    })
}

/// Write the children of a node as HTML, or the node itself if `outer` is set.
pub(crate) fn to_html(state: &WebState, node: NodeId, outer: bool) -> Result<String, JsError> {
    let document = &state.document;
    enum Step<'a> {
        Node(NodeId),
        End(&'a str),
    }
    let children = |node: NodeId| -> Result<Vec<Step<'_>>, JsError> {
        let container = document.node(state.container(node)).map_err(error)?;
        Ok(container
            .children()
            .iter()
            .rev()
            .map(|&child| Step::Node(child))
            .collect())
    };
    let mut html = String::new();
    let mut steps = if outer {
        vec![Step::Node(node)]
    } else {
        children(node)?
    };
    while let Some(step) = steps.pop() {
        let node = match step {
            Step::Node(node) => node,
            Step::End(tag) => {
                html.push_str(&format!("</{tag}>"));
                continue;
            }
        };
        let current = document.node(node).map_err(error)?;
        match current.kind() {
            NodeKind::Element(element) => {
                html.push('<');
                html.push_str(element.name());
                for attribute in element.attributes() {
                    html.push_str(&format!(
                        " {}=\"{}\"",
                        attribute.name,
                        escape(&attribute.value).replace('"', "&quot;")
                    ));
                }
                html.push('>');
                if !VOID_ELEMENTS.contains(&element.name()) {
                    steps.push(Step::End(element.name()));
                    steps.extend(children(node)?);
                }
            }
            NodeKind::Text(text) => {
                let is_raw = current
                    .parent()
                    .is_some_and(|parent| document.tag_name(parent).is_ok_and(holds_raw_text));
                if is_raw {
                    html.push_str(text);
                } else {
                    html.push_str(&escape(text));
                }
            }
            NodeKind::Comment(text) => html.push_str(&format!("<!--{text}-->")),
            NodeKind::Doctype(doctype) => {
                html.push_str(&format!("<!DOCTYPE {}>", doctype.name));
            }
            NodeKind::Document => steps.extend(children(node)?),
        }
    }
    Ok(html)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('\u{a0}', "&nbsp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
