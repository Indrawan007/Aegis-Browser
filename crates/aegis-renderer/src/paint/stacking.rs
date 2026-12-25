//! The order in which overlapping boxes are painted.
//!
//! Positioned elements appear above the content around them, wherever they are in
//! the tree, and `z-index` moves them further to the front or back. The order
//! applies within a stacking context, an element that is painted as a unit.

use std::collections::{HashMap, HashSet};

use aegis_compositor::RoundRect;
use aegis_core::{Point, Rect};
use aegis_dom::{Document, NodeId};
use aegis_layout::{BoxKind, LayoutBox, LayoutBoxId, LayoutTree};
use aegis_style::{BoxArea, ComputedStyle, Position, StyledDocument};

use super::clips_overflow;
use super::shapes::{area_shape, border_shape};

/// A box that is painted by its stacking context instead of its parent.
#[derive(Clone, Debug)]
pub(super) struct LayeredBox {
    pub id: LayoutBoxId,
    pub z: i32,
    /// The innermost element whose box contains this one.
    pub parent: Option<NodeId>,
    /// The visible part according to the boxes between this one and the
    /// context.
    pub clip: Option<Rect>,
    /// Round corners of the same boxes.
    pub round_clips: Vec<RoundRect>,
    /// How far those boxes are scrolled, as a distance for this one.
    pub offset: Point,
    /// Whether the box stays in place when the page is scrolled.
    pub fixed: bool,
}

#[derive(Debug, Default)]
pub(super) struct Stacking {
    layered: HashSet<LayoutBoxId>,
    /// The layered boxes of each stacking context in the order in which they are
    /// painted.
    contexts: HashMap<LayoutBoxId, Vec<LayeredBox>>,
}

/// A box to look at, with what applies to it if it is layered.
struct Visit {
    entry: LayeredBox,
    context: LayoutBoxId,
    /// Whether it is a layout root other than the first one.
    is_extra_root: bool,
    is_item: bool,
}

impl Stacking {
    pub(super) fn find(document: &Document, styles: &StyledDocument, layout: &LayoutTree) -> Self {
        let mut stacking = Self::default();
        let Some((&main, extra)) = layout.roots().split_first() else {
            return stacking;
        };
        let style_of = |layout_box: &LayoutBox| {
            layout_box.node.and_then(|node| match layout_box.pseudo {
                Some(kind) => styles.pseudo_style(node, kind),
                None => styles.get(node),
            })
        };
        let visit = |id, parent| Visit {
            entry: LayeredBox {
                id,
                z: 0,
                parent,
                clip: None,
                round_clips: Vec::new(),
                offset: Point::default(),
                fixed: false,
            },
            context: main,
            is_extra_root: false,
            is_item: false,
        };
        let main_node = layout.get(main).and_then(|root| root.node);
        let mut stack: Vec<Visit> = extra
            .iter()
            .rev()
            .map(|&id| Visit {
                is_extra_root: true,
                ..visit(id, main_node)
            })
            .collect();
        stack.push(visit(main, None));

        while let Some(Visit {
            mut entry,
            mut context,
            is_extra_root,
            is_item,
        }) = stack.pop()
        {
            let id = entry.id;
            let Some(layout_box) = layout.get(id) else {
                continue;
            };
            let style = style_of(layout_box);
            let kind = layout_box.kind;
            if layout_box.sticky.is_some() {
                let shift = layout.sticky_shift(id);
                entry.offset.x += shift.x;
                entry.offset.y += shift.y;
            }
            if id != main {
                if is_extra_root || style.is_some_and(|style| is_layered(style, kind, is_item)) {
                    entry.z = style.and_then(|style| style.z_index).unwrap_or(0);
                    entry.fixed =
                        is_extra_root && style.is_some_and(|it| it.position == Position::Fixed);
                    stacking.layered.insert(id);
                    let entries = stacking.contexts.entry(context).or_default();
                    entries.push(entry.clone());
                }
                if is_extra_root || style.is_some_and(|style| is_context(style, kind, is_item)) {
                    context = id;
                    entry.clip = None;
                    entry.round_clips.clear();
                    entry.offset = Point::default();
                }
            }

            // Inline elements neither clip nor scroll.
            if let Some(node) = layout_box.node.filter(|_| kind != BoxKind::Inline) {
                if let Some(style) = style.filter(|style| clips_overflow(style)) {
                    let border = border_shape(layout, layout_box, style);
                    let shape = area_shape(&border, layout_box, BoxArea::Padding);
                    let shape = shape.moved(entry.offset.x, entry.offset.y);
                    let own = shape.rect;
                    entry.clip = Some(entry.clip.map_or(own, |clip| intersect(clip, own)));
                    if shape.is_rounded() {
                        entry.round_clips.push(shape);
                    }
                }
                let scroll = layout.scroll_offset(node);
                entry.offset.x -= scroll.x;
                entry.offset.y -= scroll.y;
            }
            let is_item = matches!(kind, BoxKind::Flex | BoxKind::Grid);
            stack.extend(layout_box.children.iter().rev().map(|&child| Visit {
                entry: LayeredBox {
                    id: child,
                    parent: layout_box.node.or(entry.parent),
                    ..entry.clone()
                },
                context,
                is_extra_root: false,
                is_item,
            }));
        }
        stacking.sort(document, layout);
        stacking
    }

    /// Put boxes with the same `z-index` in the order of their elements. The
    /// layout tree has some of them in other places.
    fn sort(&mut self, document: &Document, layout: &LayoutTree) {
        if self.contexts.values().all(|entries| entries.len() < 2) {
            return;
        }
        let order: HashMap<NodeId, usize> = document
            .descendants(document.root())
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, node)| (node, index))
            .collect();
        for entries in self.contexts.values_mut() {
            entries.sort_by_cached_key(|entry| {
                let node = layout.get(entry.id).and_then(|it| it.node);
                (entry.z, node.and_then(|node| order.get(&node).copied()))
            });
        }
    }

    pub(super) fn is_layered(&self, id: LayoutBoxId) -> bool {
        self.layered.contains(&id)
    }

    /// The layered boxes behind and in front of the content of a stacking context.
    pub(super) fn around(&self, id: LayoutBoxId) -> (&[LayeredBox], &[LayeredBox]) {
        let entries = self.contexts.get(&id).map_or(&[][..], Vec::as_slice);
        entries.split_at(entries.partition_point(|entry| entry.z < 0))
    }
}

/// Whether a box is painted in turn with the positioned boxes. Inline elements
/// stay in their line.
fn is_layered(style: &ComputedStyle, kind: BoxKind, is_item: bool) -> bool {
    is_box_of_element(kind)
        && kind != BoxKind::Inline
        && (style.position != Position::Static
            || is_group(style)
            || style.has_transform()
            || (is_item && style.z_index.is_some()))
}

fn is_context(style: &ComputedStyle, kind: BoxKind, is_item: bool) -> bool {
    let is_positioned = style.position != Position::Static;
    is_box_of_element(kind)
        && (matches!(style.position, Position::Fixed | Position::Sticky)
            || is_group(style)
            || (style.has_transform() && kind != BoxKind::Inline)
            || (style.z_index.is_some() && (is_positioned || is_item)))
}

const fn is_box_of_element(kind: BoxKind) -> bool {
    !matches!(
        kind,
        BoxKind::Text | BoxKind::Line | BoxKind::AnonymousBlock
    )
}

fn is_group(style: &ComputedStyle) -> bool {
    style.opacity < 1.0 || style.mask.has_images()
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}
