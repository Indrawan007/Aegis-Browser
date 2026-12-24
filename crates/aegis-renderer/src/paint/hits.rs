//! Which element is below a point of the page.

use aegis_compositor::{DisplayItem, DisplayList, RoundRect, Transform};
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
    shape: RoundRect,
    node: NodeId,
}

impl Hits {
    pub(super) fn add(&mut self, items: usize, shape: RoundRect, node: NodeId) {
        if !shape.rect.is_empty() {
            self.0.push(Hit { items, shape, node });
        }
    }

    /// The first box of an element, and how it is moved on the way to the
    /// viewport.
    pub(crate) fn place(&self, list: &DisplayList, node: NodeId) -> Option<(Transform, Rect)> {
        let hit = self.0.iter().find(|hit| hit.node == node)?;
        let mut transforms = vec![Transform::default()];
        for item in list.items().iter().take(hit.items) {
            match item {
                DisplayItem::PushTransform { transform } => {
                    let outer = transforms.last().copied().unwrap_or_default();
                    transforms.push(outer.then(*transform));
                }
                DisplayItem::PopTransform => {
                    transforms.pop();
                }
                _ => {}
            }
        }
        Some((transforms.pop().unwrap_or_default(), hit.shape.rect))
    }

    /// The elements of the boxes at `point`, the topmost one last. `list` must be
    /// the display list that was painted together with the boxes.
    pub(crate) fn find(&self, list: &DisplayList, point: Point) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut transforms = vec![Transform::default()];
        // Whether the point is inside of each clip, and those around it.
        let mut clips = vec![true];
        let mut hits = self.0.iter().peekable();
        for index in 0..=list.len() {
            let transform = transforms.last().copied().unwrap_or_default();
            let is_visible = clips.last().copied().unwrap_or(true);
            while let Some(hit) = hits.next_if(|hit| hit.items <= index) {
                if is_visible && hit.shape.transformed(transform).contains(point) {
                    found.push(hit.node);
                }
            }
            match list.items().get(index) {
                Some(DisplayItem::PushClip { rect }) => {
                    let shape = RoundRect::from(transform.apply_rect(*rect));
                    clips.push(is_visible && shape.contains(point));
                }
                Some(DisplayItem::PushRoundClip { shape }) => {
                    let shape = shape.transformed(transform);
                    clips.push(is_visible && shape.contains(point));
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
