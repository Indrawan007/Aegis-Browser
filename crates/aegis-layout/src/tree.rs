use std::collections::HashMap;

use aegis_core::{Point, Rect};
use aegis_dom::NodeId;
use aegis_style::PseudoKind;

use crate::geometry::{Edges, Viewport};

/// Stable identifier for a box in a [`LayoutTree`] arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayoutBoxId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxKind {
    Block,
    InlineBlock,
    Flex,
    Grid,
    Table,
    TableRowGroup,
    TableRow,
    TableCell,
    Line,
    /// The part of an inline element on one line.
    Inline,
    Text,
    Replaced,
    /// A form control that shows its own state instead of its children.
    Control,
    AnonymousBlock,
}

impl BoxKind {
    #[must_use]
    pub const fn is_block_level(self) -> bool {
        matches!(
            self,
            Self::Block | Self::Flex | Self::Grid | Self::Table | Self::AnonymousBlock
        )
    }

    #[must_use]
    pub const fn is_text(self) -> bool {
        matches!(self, Self::Text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

/// Where the style and color of a collapsed table border come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderSource {
    pub node: NodeId,
    pub side: Side,
}

/// Insets of a sticky box that are not `auto`, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickyBox {
    pub top: Option<f32>,
    pub right: Option<f32>,
    pub bottom: Option<f32>,
    pub left: Option<f32>,
}

/// A layout box. `rect` is the border box; `content_rect` excludes border and
/// padding. Margins are stored separately because they lie outside `rect`.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutBox {
    pub id: LayoutBoxId,
    pub node: Option<NodeId>,
    pub kind: BoxKind,
    pub rect: Rect,
    pub content_rect: Rect,
    pub margin: Edges<f32>,
    pub border: Edges<f32>,
    pub padding: Edges<f32>,
    pub children: Vec<LayoutBoxId>,
    pub text: Option<String>,
    /// Whether `text` reads from right to left. All of it has the same direction.
    pub rtl: bool,
    /// Where the letters of a text or a [`BoxKind::Control`] stand.
    pub baseline: f32,
    /// Whether the box is taken out of the flow by `float`. It is a child of the
    /// block that it belongs to, next to the lines and blocks around it.
    pub floating: bool,
    /// Size of everything that can be scrolled to, from the inner edge of the
    /// border.
    pub scroll_width: f32,
    pub scroll_height: f32,
    pub scrollable_x: bool,
    pub scrollable_y: bool,
    /// Set for cells of a table with collapsed borders: the elements that define
    /// the top, right, bottom, and left border instead of `node`.
    pub border_sources: Option<Box<[BorderSource; 4]>>,
    /// Set for the `::before` or `::after` box of `node`.
    pub pseudo: Option<PseudoKind>,
    /// Set for a box with `position: sticky` and at least one inset. The box
    /// keeps this place in the layout; painting moves it by
    /// [`LayoutTree::sticky_shift`].
    pub sticky: Option<StickyBox>,
}

impl LayoutBox {
    #[must_use]
    pub fn padding_box(&self) -> Rect {
        Rect::new(
            self.rect.x + self.border.left,
            self.rect.y + self.border.top,
            (self.rect.width - self.border.horizontal()).max(0.0),
            (self.rect.height - self.border.vertical()).max(0.0),
        )
    }

    #[must_use]
    pub fn margin_box(&self) -> Rect {
        Rect::new(
            self.rect.x - self.margin.left,
            self.rect.y - self.margin.top,
            self.rect.width + self.margin.horizontal(),
            self.rect.height + self.margin.vertical(),
        )
    }

    #[must_use]
    pub fn outer_width(&self) -> f32 {
        self.rect.width + self.margin.horizontal()
    }

    #[must_use]
    pub fn outer_height(&self) -> f32 {
        self.rect.height + self.margin.vertical()
    }
}

/// Result of laying out a document. Scroll offsets are deliberately stored
/// outside box geometry so scrolling does not require a relayout.
#[derive(Clone, Debug)]
pub struct LayoutTree {
    pub viewport: Viewport,
    boxes: Vec<LayoutBox>,
    roots: Vec<LayoutBoxId>,
    node_boxes: HashMap<NodeId, LayoutBoxId>,
    /// The box around each box, by position.
    parents: Vec<Option<LayoutBoxId>>,
    /// All boxes of the inline elements that have several.
    parts: HashMap<NodeId, Vec<LayoutBoxId>>,
    scroll_offsets: HashMap<NodeId, Point>,
    viewport_scroll: Point,
}

impl LayoutTree {
    #[must_use]
    pub fn boxes(&self) -> &[LayoutBox] {
        &self.boxes
    }

    #[must_use]
    pub fn roots(&self) -> &[LayoutBoxId] {
        &self.roots
    }

    #[must_use]
    pub fn root(&self) -> Option<LayoutBoxId> {
        self.roots.first().copied()
    }

    #[must_use]
    pub fn get(&self, id: LayoutBoxId) -> Option<&LayoutBox> {
        self.boxes.get(id.0 as usize)
    }

    #[must_use]
    pub fn box_for_node(&self, node: NodeId) -> Option<&LayoutBox> {
        self.node_boxes
            .get(&node)
            .and_then(|id| self.boxes.get(id.0 as usize))
    }

    /// All boxes of an element: one, or those on each line for an inline element.
    pub fn boxes_for_node(&self, node: NodeId) -> impl Iterator<Item = &LayoutBox> {
        let parts = self.parts.get(&node).map_or(&[][..], Vec::as_slice);
        let single = self.box_for_node(node).filter(|_| parts.is_empty());
        parts.iter().filter_map(|&id| self.get(id)).chain(single)
    }

    /// The box around a box. `None` for roots.
    #[must_use]
    pub fn parent(&self, id: LayoutBoxId) -> Option<&LayoutBox> {
        self.get((*self.parents.get(id.0 as usize)?)?)
    }

    #[must_use]
    pub fn scroll_offset(&self, node: NodeId) -> Point {
        self.scroll_offsets.get(&node).copied().unwrap_or_default()
    }

    #[must_use]
    pub fn viewport_scroll(&self) -> Point {
        self.viewport_scroll
    }

    pub fn scroll_offsets(&self) -> impl Iterator<Item = (NodeId, Point)> + '_ {
        self.scroll_offsets
            .iter()
            .map(|(&node, &offset)| (node, offset))
    }

    /// Scroll a scroll container. Returns false if the node has no scrollable
    /// overflow or is not present in the layout tree.
    pub fn scroll_to(&mut self, node: NodeId, x: f32, y: f32) -> bool {
        let Some(id) = self.node_boxes.get(&node).copied() else {
            return false;
        };
        let Some(layout_box) = self.boxes.get(id.0 as usize) else {
            return false;
        };
        let inner = layout_box.padding_box();
        let max_x = (layout_box.scroll_width - inner.width).max(0.0);
        let max_y = (layout_box.scroll_height - inner.height).max(0.0);
        if !layout_box.scrollable_x && !layout_box.scrollable_y {
            return false;
        }
        let offset = Point {
            x: if layout_box.scrollable_x {
                x.clamp(0.0, max_x)
            } else {
                0.0
            },
            y: if layout_box.scrollable_y {
                y.clamp(0.0, max_y)
            } else {
                0.0
            },
        };
        if !offset.x.is_finite() || !offset.y.is_finite() {
            return false;
        }
        self.scroll_offsets.insert(node, offset);
        true
    }

    pub fn scroll_by(&mut self, node: NodeId, dx: f32, dy: f32) -> bool {
        let current = self.scroll_offset(node);
        self.scroll_to(node, current.x + dx, current.y + dy)
    }

    /// Scroll the root viewport. The root box height is used as the scrollable
    /// document extent.
    pub fn scroll_viewport_to(&mut self, x: f32, y: f32) -> bool {
        let Some(root) = self.root().and_then(|id| self.get(id)) else {
            return false;
        };
        let max_x = (root.scroll_width.max(root.rect.width) - self.viewport.width).max(0.0);
        let max_y = (root.scroll_height.max(root.rect.height) - self.viewport.height).max(0.0);
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        self.viewport_scroll = Point {
            x: x.clamp(0.0, max_x),
            y: y.clamp(0.0, max_y),
        };
        true
    }

    pub fn scroll_viewport_by(&mut self, dx: f32, dy: f32) -> bool {
        self.scroll_viewport_to(self.viewport_scroll.x + dx, self.viewport_scroll.y + dy)
    }

    #[must_use]
    pub fn document_height(&self) -> f32 {
        self.root()
            .and_then(|id| self.get(id))
            .map_or(0.0, |root| root.scroll_height.max(root.rect.height))
    }

    #[must_use]
    pub fn document_width(&self) -> f32 {
        self.root()
            .and_then(|id| self.get(id))
            .map_or(0.0, |root| root.scroll_width.max(root.rect.width))
    }

    /// How far a sticky box is moved from its place for the current scroll
    /// positions, so that it stays in sight. The box is kept inside the
    /// content of its parent.
    #[must_use]
    pub fn sticky_shift(&self, id: LayoutBoxId) -> Point {
        let Some(layout_box) = self.get(id) else {
            return Point::default();
        };
        let Some(sticky) = layout_box.sticky else {
            return Point::default();
        };
        let Some(parent) = self.parent(id) else {
            return Point::default();
        };
        let constraint = parent.content_rect;
        let margin_box = layout_box.margin_box();
        let (port_x, port_width) = self.scrollport(id, false);
        let (port_y, port_height) = self.scrollport(id, true);
        Point {
            x: sticky_axis(
                margin_box.x,
                margin_box.width,
                sticky.left,
                sticky.right,
                constraint.x,
                constraint.width,
                port_x,
                port_width,
            ),
            y: sticky_axis(
                margin_box.y,
                margin_box.height,
                sticky.top,
                sticky.bottom,
                constraint.y,
                constraint.height,
                port_y,
                port_height,
            ),
        }
    }

    /// The place and size of the scrollport that scrolling moves this box in:
    /// the content of the innermost ancestor that scrolls on this side, in
    /// document coordinates, or the viewport.
    fn scrollport(&self, id: LayoutBoxId, vertical: bool) -> (f32, f32) {
        let mut next = self.parent(id);
        while let Some(ancestor) = next {
            if if vertical {
                ancestor.scrollable_y
            } else {
                ancestor.scrollable_x
            } {
                let offset = ancestor
                    .node
                    .map_or(Point::default(), |node| self.scroll_offset(node));
                let port = ancestor.padding_box();
                return if vertical {
                    (port.y + offset.y, port.height)
                } else {
                    (port.x + offset.x, port.width)
                };
            }
            next = self.parent(ancestor.id);
        }
        if vertical {
            (self.viewport_scroll.y, self.viewport.height)
        } else {
            (self.viewport_scroll.x, self.viewport.width)
        }
    }

    pub(crate) fn new(
        viewport: Viewport,
        boxes: Vec<LayoutBox>,
        roots: Vec<LayoutBoxId>,
        node_boxes: HashMap<NodeId, LayoutBoxId>,
        scroll_offsets: HashMap<NodeId, Point>,
    ) -> Self {
        let mut parents = vec![None; boxes.len()];
        for parent in &boxes {
            for child in &parent.children {
                if let Some(place) = parents.get_mut(child.0 as usize) {
                    *place = Some(parent.id);
                }
            }
        }
        let mut parts: HashMap<NodeId, Vec<LayoutBoxId>> = HashMap::new();
        for part in boxes
            .iter()
            .filter(|it| it.kind == BoxKind::Inline && it.pseudo.is_none())
        {
            if let Some(node) = part.node {
                parts.entry(node).or_default().push(part.id);
            }
        }
        Self {
            viewport,
            boxes,
            roots,
            node_boxes,
            parents,
            parts,
            scroll_offsets,
            viewport_scroll: Point::default(),
        }
    }
}

/// How far a sticky box moves on one side: past the threshold of the
/// scrollport it follows the scrolling, and it never leaves the content of
/// its parent.
#[allow(clippy::too_many_arguments)]
fn sticky_axis(
    start: f32,
    size: f32,
    before: Option<f32>,
    after: Option<f32>,
    constraint_start: f32,
    constraint_size: f32,
    port_start: f32,
    port_size: f32,
) -> f32 {
    let mut moved = start;
    if let Some(threshold) = before {
        moved = moved.max(port_start + threshold);
    } else if let Some(threshold) = after {
        moved = moved.min(port_start + port_size - threshold - size);
    }
    let last = constraint_start + constraint_size - size;
    if last >= constraint_start {
        moved = moved.clamp(constraint_start, last);
    }
    moved - start
}
