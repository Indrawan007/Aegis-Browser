//! What the browser can find out about a page that is rendered.

use std::collections::HashMap;

use aegis_core::Url;
use aegis_dom::{Document, NodeId};
use aegis_ipc::page::PageView;
use aegis_renderer::Renderer;

use crate::data_url::percent_decode;

/// Longest title that is sent to the browser.
const MAX_TITLE_CHARS: usize = 300;

/// The state of a page as of its last frame.
pub(crate) fn view_of(renderer: &Renderer) -> PageView {
    let title = renderer.document().and_then(title_of).unwrap_or_default();
    let Some(layout) = renderer.layout() else {
        return PageView {
            title,
            ..PageView::default()
        };
    };
    let scroll = layout.viewport_scroll();
    PageView {
        title,
        scroll_x: scroll.x.round() as u32,
        scroll_y: scroll.y.round() as u32,
        width: layout.document_width().ceil() as u32,
        height: layout.document_height().ceil() as u32,
    }
}

fn title_of(document: &Document) -> Option<String> {
    let title = elements(document).find(|&(_, name)| name == "title")?.0;
    let text = document.text_content(title).ok()?;
    let words: Vec<_> = text.split_whitespace().collect();
    Some(words.join(" ").chars().take(MAX_TITLE_CHARS).collect())
}

/// Where the link at a point of the viewport leads.
pub(crate) fn find_link(renderer: &Renderer, page_url: &Url, x: f32, y: f32) -> Option<Url> {
    let document = renderer.document()?;
    let node = renderer.element_at(x, y)?;
    let link = std::iter::once(node)
        .chain(document.ancestors(node).ok()?)
        .find(|&node| {
            document.tag_name(node).is_ok_and(|name| name == "a")
                && matches!(document.attribute(node, "href"), Ok(Some(_)))
        })?;
    let href = document.attribute(link, "href").ok()??;
    page_url.join(href.trim()).ok()
}

/// Show the element that `fragment`, the part of an address after `#`, names.
/// Nothing happens if there is none.
pub(crate) fn scroll_to_fragment(renderer: &mut Renderer, fragment: &str) {
    let name = String::from_utf8_lossy(&percent_decode(fragment)).into_owned();
    let position = renderer
        .document()
        .and_then(|document| {
            let target = [fragment, name.as_str()]
                .into_iter()
                .find_map(|name| find_target(document, name))?;
            position_of(renderer, document, target)
        })
        .or_else(|| (name.is_empty() || name.eq_ignore_ascii_case("top")).then_some(0.0));
    if let Some(y) = position {
        renderer.scroll_viewport_to(0.0, y);
    }
}

/// Show the upper edge of an element.
pub(crate) fn scroll_to_node(renderer: &mut Renderer, node: NodeId) {
    let document = renderer.document();
    if let Some(y) = document.and_then(|document| position_of(renderer, document, node)) {
        renderer.scroll_viewport_to(0.0, y);
    }
}

fn find_target(document: &Document, name: &str) -> Option<NodeId> {
    if name.is_empty() {
        return None;
    }
    document.get_element_by_id(name).or_else(|| {
        elements(document)
            .find(|&(node, tag)| {
                tag == "a" && document.attribute(node, "name").ok().flatten() == Some(name)
            })
            .map(|(node, _)| node)
    })
}

/// The upper edge of an element. One without a box, such as an empty `<a>`, is
/// where the next element with a box is.
fn position_of(renderer: &Renderer, document: &Document, target: NodeId) -> Option<f32> {
    let mut edges = HashMap::new();
    for layout_box in renderer.layout()?.boxes() {
        if let Some(node) = layout_box.node {
            // An inline element has a box for each of its words.
            edges.entry(node).or_insert(layout_box.rect.y);
        }
    }
    let root = document.document_element()?;
    document
        .descendants(root)
        .ok()?
        .skip_while(|&node| node != target)
        .find_map(|node| edges.get(&node).copied())
}

fn elements(document: &Document) -> impl Iterator<Item = (NodeId, &str)> {
    document
        .descendants(document.root())
        .into_iter()
        .flatten()
        .filter_map(|node| Some((node, document.tag_name(node).ok()?)))
}
