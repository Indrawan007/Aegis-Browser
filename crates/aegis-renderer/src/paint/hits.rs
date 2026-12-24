//! Which element is below a point of the page.

use aegis_compositor::{DisplayItem, DisplayList, Transform};
use aegis_core::{Point, Rect};
use aegis_dom::NodeId;

/// The boxes of a page in the order in which they are painted.
#[derive(Debug, Default)]
pub(crate) struct Hits(Vec<Hit>);

#[derive(Debug)]
struct Hit {
    /// How many items were in the display list. The clips and transforms among
    /// them apply to the box as well.
    items: usize,
    rect: Rect,
    node: NodeId,
}

impl Hits {
    pub(super) fn add(&mut self, items: usize, rect: Rect, node: NodeId) {
        if !rect.is_empty() {
            self.0.push(Hit { items, rect, node });
        }
    }

    /// The element of the topmost box at `point`. `list` must be the display list
    /// that was painted together with the boxes.
    pub(crate) fn find(&self, list: &DisplayList, point: Point) -> Option<NodeId> {
        let mut found = None;
        let mut transforms = vec![Transform::default()];
        // Whether the point is inside of each clip, and those around it.
        let mut clips = vec![true];
        let mut hits = self.0.iter().peekable();
        for index in 0..=list.len() {
            let transform = transforms.last().copied().unwrap_or_default();
            let is_visible = clips.last().copied().unwrap_or(true);
            while let Some(hit) = hits.next_if(|hit| hit.items <= index) {
                if is_visible && contains(transform.apply_rect(hit.rect), point) {
                    found = Some(hit.node);
                }
            }
            match list.items().get(index) {
                Some(DisplayItem::PushClip { rect }) => {
                    clips.push(is_visible && contains(transform.apply_rect(*rect), point));
                }
                Some(DisplayItem::PopClip) => {
                    clips.pop();
                }
                Some(DisplayItem::PushTransform { transform: inner }) => {
                    transforms.push(transform.then(*inner));
                }
                Some(DisplayItem::PopTransform) => {
                    transforms.pop();
                }
                _ => {}
            }
        }
        found
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    (rect.x..rect.right()).contains(&point.x) && (rect.y..rect.bottom()).contains(&point.y)
}
