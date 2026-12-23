//! Size of a drawing once everything it refers to is filled in.
//!
//! A pattern can be painted with another pattern many times, and so on, so a
//! short file can stand for an enormous drawing. `usvg` limits this only for
//! `<use>`. The estimate here errs on the high side.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use resvg::usvg::roxmltree::{Document, Node, NodeId};

/// Deepest nesting of elements, including those shown by `<use>`.
pub(super) const MAX_DEPTH: u32 = 128;
/// Deepest nesting through references, such as a pattern filled with a pattern.
const MAX_LINKED_DEPTH: u32 = 2048;
/// Most elements, counted again every time something refers to them.
const MAX_ELEMENTS: f64 = 500_000.0;
/// Most references that are followed.
const MAX_REFERENCES: usize = 1_000_000;

/// A property whose value names another element.
#[derive(Clone, Copy)]
struct Reference<'a> {
    property: &'a str,
    id: &'a str,
}

/// Elements that an element leads to.
#[derive(Default)]
struct Links {
    /// Elements that show once, and how often if it is more.
    targets: Vec<(NodeId, f64)>,
    /// What a `<use>` element shows.
    shown: Vec<NodeId>,
    /// Paint that everything in `shown` can inherit.
    paint: Vec<NodeId>,
}

/// References in style sheets by simple selector, such as `.a`, `#a`, or `path`.
#[derive(Default)]
struct Sheet<'a> {
    simple: HashMap<&'a str, Vec<Reference<'a>>>,
    /// References whose selector is not understood. They apply to everything.
    other: Vec<Reference<'a>>,
}

/// Whether a drawing is too large or too deep, or refers to itself.
pub(super) fn is_too_complex(document: &Document<'_>) -> bool {
    let Some(links) = collect_links(document) else {
        return true;
    };
    // Size and depth of the elements that are done.
    let mut done: HashMap<NodeId, (f64, u32)> = HashMap::new();
    let mut entered: HashSet<NodeId> = HashSet::new();
    let mut stack = vec![(document.root_element().id(), false)];
    let nothing = Links::default();
    while let Some((element, is_left)) = stack.pop() {
        if done.contains_key(&element) {
            continue;
        }
        let links = links.get(&element).unwrap_or(&nothing);
        if !is_left {
            if !entered.insert(element) {
                return true;
            }
            stack.push((element, true));
            let targets = links.targets.iter().map(|(target, _)| target);
            for &next in targets.chain(&links.shown).chain(&links.paint) {
                if !done.contains_key(&next) {
                    if entered.contains(&next) {
                        return true;
                    }
                    stack.push((next, false));
                }
            }
            continue;
        }

        let mut depth = 0;
        let mut size_of = |target: &NodeId| {
            let (size, below) = done.get(target).copied().unwrap_or_default();
            depth = depth.max(below);
            size
        };
        let targets: f64 = links
            .targets
            .iter()
            .map(|(target, times)| size_of(target) * times)
            .sum();
        let shown: f64 = links.shown.iter().map(&mut size_of).sum();
        let paint: f64 = links.paint.iter().map(&mut size_of).sum();
        let size = 1.0 + targets + shown * (1.0 + paint);
        if size > MAX_ELEMENTS || depth >= MAX_LINKED_DEPTH {
            return true;
        }
        done.insert(element, (size, depth + 1));
        entered.remove(&element);
    }
    false
}

/// Returns `None` if there are too many links.
fn collect_links(document: &Document<'_>) -> Option<HashMap<NodeId, Links>> {
    let elements = || document.descendants().filter(Node::is_element);
    let mut sheet = Sheet::default();
    let mut ids: HashMap<&str, Vec<NodeId>> = HashMap::new();
    for element in elements() {
        if let Some(id) = element.attribute("id") {
            ids.entry(id).or_default().push(element.id());
        }
        if element.tag_name().name() == "style" {
            for text in element.children().filter_map(|child| child.text()) {
                sheet.add(text);
            }
        }
    }
    let find = |id: &str| ids.get(id).into_iter().flatten().copied();

    let mut all: HashMap<NodeId, Links> = HashMap::new();
    let mut inherited: HashMap<NodeId, Rc<Vec<Reference<'_>>>> = HashMap::new();
    let mut count = 0;
    // Parents come before their children.
    for element in elements() {
        let name = element.tag_name().name();
        let mut own = Vec::new();
        sheet.apply(element, &mut own);
        let mut replaced = Vec::new();
        for attribute in element.attributes() {
            if attribute.name() == "style" {
                for (property, value) in declarations(attribute.value()) {
                    replaced.push((property, value));
                }
            } else {
                replaced.push((attribute.name(), attribute.value()));
            }
        }
        for &(property, value) in &replaced {
            add_references(property, value, &mut own);
        }

        let parent = element.parent_element().map(|parent| parent.id());
        let from_parent = parent
            .and_then(|parent| inherited.get(&parent))
            .cloned()
            .unwrap_or_default();
        let is_replaced = |reference: &Reference<'_>| {
            matches!(reference.property, "fill" | "stroke")
                && replaced.iter().any(|(property, value)| {
                    *property == reference.property && value.trim() != "inherit"
                })
        };
        let (paint, effects): (Vec<_>, Vec<_>) = own
            .into_iter()
            .partition(|reference| is_paint(reference.property));
        let paint = if paint.is_empty() && !from_parent.iter().any(is_replaced) {
            from_parent
        } else {
            let kept = from_parent
                .iter()
                .filter(|reference| !is_replaced(reference));
            Rc::new(kept.copied().chain(paint).collect())
        };

        let mut links = Links::default();
        for effect in effects {
            links
                .targets
                .extend(find(effect.id).map(|target| (target, 1.0)));
        }
        if is_shape(name) {
            // Markers are repeated at every point, which takes two characters.
            let shape = element.attribute("d").or(element.attribute("points"));
            let points = shape.map_or(2, |shape| shape.len() / 2 + 2) as f64;
            for reference in paint.iter() {
                let is_marker = reference.property.starts_with("marker");
                let times = if is_marker { points } else { 1.0 };
                links
                    .targets
                    .extend(find(reference.id).map(|target| (target, times)));
            }
        }
        if name == "use" {
            links.paint = paint
                .iter()
                .flat_map(|reference| find(reference.id))
                .collect();
        }
        if can_link(name) {
            for attribute in element.attributes() {
                if attribute.name() == "href"
                    && let Some(id) = attribute.value().trim().strip_prefix('#')
                {
                    links.shown.extend(find(id));
                }
            }
        }
        count += links.targets.len() + links.shown.len() + links.paint.len() + paint.len();
        if count > MAX_REFERENCES {
            return None;
        }
        inherited.insert(element.id(), paint);
        all.insert(element.id(), links);

        if let Some(parent) = parent
            && !is_definition(name)
        {
            let siblings = all.entry(parent).or_default();
            siblings.targets.push((element.id(), 1.0));
        }
    }
    Some(all)
}

impl<'a> Sheet<'a> {
    fn add(&mut self, css: &'a str) {
        for rule in css.split('}') {
            let Some((selectors, body)) = rule.rsplit_once('{') else {
                continue;
            };
            let mut references = Vec::new();
            for (property, value) in declarations(body) {
                add_references(property, value, &mut references);
            }
            if references.is_empty() {
                continue;
            }
            for selector in selectors.split(',').map(str::trim) {
                let name = selector.strip_prefix(['.', '#']).unwrap_or(selector);
                let is_simple = !name.is_empty()
                    && name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'));
                let list = if is_simple {
                    self.simple.entry(selector).or_default()
                } else {
                    &mut self.other
                };
                list.extend(&references);
            }
        }
    }

    fn apply(&self, element: Node<'_, '_>, out: &mut Vec<Reference<'a>>) {
        out.extend(&self.other);
        if self.simple.is_empty() {
            return;
        }
        let classes = element.attribute("class").unwrap_or_default();
        let selectors = classes
            .split_ascii_whitespace()
            .map(|class| format!(".{class}"))
            .chain(element.attribute("id").map(|id| format!("#{id}")))
            .chain([element.tag_name().name().to_owned()]);
        for selector in selectors {
            out.extend(self.simple.get(selector.as_str()).into_iter().flatten());
        }
    }
}

fn declarations(css: &str) -> impl Iterator<Item = (&str, &str)> {
    css.split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(property, value)| (property.trim(), value))
}

/// Add the elements that `value` names as `url(#id)`.
fn add_references<'a>(property: &'a str, value: &'a str, out: &mut Vec<Reference<'a>>) {
    for part in value.split("url(").skip(1) {
        let id = part.split(')').next().unwrap_or_default();
        let id = id.trim().trim_matches(['\'', '"']).trim();
        if let Some(id) = id.strip_prefix('#') {
            out.push(Reference { property, id });
        }
    }
}

/// Whether a property is inherited and only matters for shapes.
fn is_paint(property: &str) -> bool {
    matches!(property, "fill" | "stroke") || property.starts_with("marker")
}

fn is_shape(name: &str) -> bool {
    matches!(
        name,
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
    )
}

/// Whether an element shows only where something refers to it.
fn is_definition(name: &str) -> bool {
    matches!(
        name,
        "defs"
            | "symbol"
            | "pattern"
            | "mask"
            | "clipPath"
            | "marker"
            | "filter"
            | "linearGradient"
            | "radialGradient"
    )
}

/// Whether `href` refers to another part of the drawing.
fn can_link(name: &str) -> bool {
    matches!(
        name,
        "use" | "feImage" | "pattern" | "filter" | "linearGradient" | "radialGradient"
    )
}
