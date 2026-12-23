//! HTML text to nodes and back: `innerHTML`, `outerHTML`, and
//! `insertAdjacentHTML`.

use aegis_dom::{Document, NodeId, NodeKind};
use aegis_html::parse_document;
use aegis_js::JsError;

use crate::state::WebState;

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
        "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes"
    )
}

pub(crate) fn set_inner_html(
    state: &mut WebState,
    element: NodeId,
    html: &str,
) -> Result<(), JsError> {
    let nodes = parse_fragment(state, element, html)?;
    state
        .document
        .set_text_content(element, "")
        .map_err(error)?;
    insert(state, element, &nodes, None)
}

pub(crate) fn insert_adjacent_html(
    state: &mut WebState,
    element: NodeId,
    position: &str,
    html: &str,
) -> Result<(), JsError> {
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
    insert(state, parent, &nodes, before)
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

fn is_inside_svg(document: &Document, element: NodeId) -> bool {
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
        _ if is_inside_svg(&state.document, context) => &["svg"],
        _ => &[],
    };
    let mut source = String::from("<!doctype html><body>");
    for ancestor in ancestors {
        source.push_str(&format!("<{ancestor}>"));
    }
    source.push_str(html);
    let fragment = parse_document(&source).map_err(error)?;

    let mut container = fragment
        .document_element()
        .and_then(|root| fragment.node(root).ok()?.last_child());
    for _ in ancestors {
        container = container.and_then(|node| fragment.node(node).ok()?.first_child());
    }
    let container = container.ok_or_else(|| JsError::host("the HTML could not be parsed"))?;

    let mut roots = Vec::new();
    let mut pending = Vec::new();
    for &node in fragment.node(container).map_err(error)?.children() {
        if let Some(copy) = import(state, &fragment, node)? {
            roots.push(copy);
            pending.push((node, copy));
        }
    }
    while let Some((node, copy)) = pending.pop() {
        for &child in fragment.node(node).map_err(error)?.children() {
            if let Some(child_copy) = import(state, &fragment, child)? {
                state
                    .document
                    .append_child(copy, child_copy)
                    .map_err(error)?;
                pending.push((child, child_copy));
            }
        }
    }
    Ok(roots)
}

/// Copy a node, without its children, into the page's document.
fn import(
    state: &mut WebState,
    fragment: &Document,
    node: NodeId,
) -> Result<Option<NodeId>, JsError> {
    Ok(match fragment.node(node).map_err(error)?.kind() {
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
            if element.name() == "script" {
                // Scripts inserted as text never run.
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
pub(crate) fn to_html(document: &Document, node: NodeId, outer: bool) -> Result<String, JsError> {
    enum Step<'a> {
        Node(NodeId),
        End(&'a str),
    }
    let children = |node: NodeId| -> Result<Vec<Step<'_>>, JsError> {
        let children = document.node(node).map_err(error)?.children();
        Ok(children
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
