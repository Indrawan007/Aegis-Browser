//! Where elements are and how they look, for scripts.

use aegis_core::{Point, Rect, Size};
use aegis_dom::NodeId;
use aegis_layout::{BoxKind, LayoutBox, LayoutTree};
use aegis_renderer::Renderer;
use aegis_style::{ComputedStyle, Display, Overflow, Position, PseudoKind, UsedSizes};
use aegis_webapi::ElementBox;

/// The state of an element as of the last layout. `None` if the page does not show
/// it.
pub(crate) fn element_box(renderer: &Renderer, node: NodeId) -> Option<ElementBox> {
    let measure = Measure::new(renderer)?;
    let boxes = measure.boxes(node);
    let first = *boxes.first()?;
    let outer = measure.around(first);
    let shift = measure.shift_inside(&outer, first);
    let areas = boxes.iter().map(|part| moved(part.rect, shift)).collect();
    let border = Point {
        x: first.border.left,
        y: first.border.top,
    };
    let place = place_of(&boxes);
    if first.kind == BoxKind::Inline {
        return Some(ElementBox {
            place,
            areas,
            border,
            ..ElementBox::default()
        });
    }
    let inner = first.padding_box();
    Some(ElementBox {
        place,
        areas,
        border,
        client: Size {
            width: inner.width,
            height: inner.height,
        },
        padding: Point {
            x: first.padding.left,
            y: first.padding.top,
        },
        content: Size {
            width: first.content_rect.width,
            height: first.content_rect.height,
        },
        scroll: measure.layout.scroll_offset(node),
        scroll_size: Size {
            width: first.scroll_width.max(inner.width),
            height: first.scroll_height.max(inner.height),
        },
    })
}

/// The part of an element in the viewport that nothing around it cuts off, up to
/// `container`. Its own overflow does not matter.
pub(crate) fn visible_area(
    renderer: &Renderer,
    node: NodeId,
    container: Option<NodeId>,
) -> Option<Rect> {
    let measure = Measure::new(renderer)?;
    let boxes = measure.boxes(node);
    let first = *boxes.first()?;
    let outer = measure.around(first);
    let mut area = moved(place_of(&boxes), measure.shift_inside(&outer, first));
    let end = match container {
        // One that does not contain the box does not show it either.
        Some(container) => outer.iter().position(|it| it.node == Some(container))?,
        None => outer.len(),
    };
    for (index, clip) in outer.iter().enumerate().take(end) {
        if measure.style(clip).is_some_and(clips_overflow) && clip.kind != BoxKind::Inline {
            let shift = measure.shift_inside(&outer[index + 1..], clip);
            area = overlap(area, moved(clip.padding_box(), shift))?;
        }
    }
    Some(area)
}

/// The value of a CSS property for an element of the page, or for its
/// `::before` or `::after` box when `pseudo` names one.
pub(crate) fn style_value(
    renderer: &Renderer,
    node: NodeId,
    property: &str,
    pseudo: Option<&str>,
) -> Option<String> {
    let styles = renderer.styles()?;
    let kind = match pseudo {
        None => None,
        Some("::before") => Some(PseudoKind::Before),
        Some("::after") => Some(PseudoKind::After),
        Some(_) => return None,
    };
    let style = match kind {
        Some(kind) => styles.pseudo_style(node, kind)?,
        None => styles.get(node)?,
    };
    let boxes = Measure::new(renderer).map(|measure| measure.boxes(node));
    let first = match kind {
        Some(kind) => renderer.layout().and_then(|layout| {
            layout
                .boxes()
                .iter()
                .find(|layout_box| layout_box.node == Some(node) && layout_box.pseudo == Some(kind))
        }),
        None => boxes.as_ref().and_then(|boxes| boxes.first().copied()),
    };
    let used = first.map(|first| UsedSizes {
        has_size: first.kind != BoxKind::Inline,
        content: [first.content_rect.width, first.content_rect.height],
        border_box: [first.rect.width, first.rect.height],
        margin: sides(first.margin),
        padding: sides(first.padding),
    });
    style.css_value(property, used.as_ref())
}

struct Measure<'a> {
    renderer: &'a Renderer,
    layout: &'a LayoutTree,
}

impl<'a> Measure<'a> {
    fn new(renderer: &'a Renderer) -> Option<Self> {
        let layout = renderer.layout()?;
        Some(Self { renderer, layout })
    }

    fn style(&self, layout_box: &LayoutBox) -> Option<&'a ComputedStyle> {
        self.renderer.styles()?.get(layout_box.node?)
    }

    /// The boxes of an element that is shown.
    fn boxes(&self, node: NodeId) -> Vec<&'a LayoutBox> {
        let styles = self.renderer.styles();
        let is_shown = styles
            .and_then(|styles| styles.get(node))
            .is_some_and(|style| style.display != Display::None);
        if is_shown {
            self.layout.boxes_for_node(node).collect()
        } else {
            Vec::new()
        }
    }

    /// The boxes around a box, starting with the innermost one.
    fn around(&self, layout_box: &LayoutBox) -> Vec<&'a LayoutBox> {
        std::iter::successors(self.layout.parent(layout_box.id), |outer| {
            self.layout.parent(outer.id)
        })
        .collect()
    }

    /// How far a box is moved from its place in the layout by scrolling the boxes
    /// around it, and the page.
    fn shift_inside(&self, outer: &[&LayoutBox], layout_box: &LayoutBox) -> Point {
        let root = outer.last().copied().unwrap_or(layout_box);
        let is_fixed = self
            .style(root)
            .is_some_and(|style| style.position == Position::Fixed);
        let mut scroll = if is_fixed {
            Point::default()
        } else {
            self.layout.viewport_scroll()
        };
        for outer in outer.iter().filter(|it| it.kind != BoxKind::Inline) {
            if let Some(node) = outer.node {
                let own = self.layout.scroll_offset(node);
                scroll.x += own.x;
                scroll.y += own.y;
            }
        }
        Point {
            x: -scroll.x,
            y: -scroll.y,
        }
    }
}

/// The smallest rectangle around all boxes.
fn place_of(boxes: &[&LayoutBox]) -> Rect {
    let rects = boxes.iter().map(|part| part.rect);
    rects
        .reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            let (right, bottom) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
            Rect::new(x, y, right - x, bottom - y)
        })
        .unwrap_or_default()
}

fn moved(rect: Rect, by: Point) -> Rect {
    Rect::new(rect.x + by.x, rect.y + by.y, rect.width, rect.height)
}

/// What two areas have in common. They can also only touch.
fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let width = a.right().min(b.right()) - x;
    let height = a.bottom().min(b.bottom()) - y;
    (width >= 0.0 && height >= 0.0).then(|| Rect::new(x, y, width, height))
}

fn clips_overflow(style: &ComputedStyle) -> bool {
    style.overflow_x != Overflow::Visible || style.overflow_y != Overflow::Visible
}

fn sides(edges: aegis_layout::Edges<f32>) -> [f32; 4] {
    [edges.top, edges.right, edges.bottom, edges.left]
}
