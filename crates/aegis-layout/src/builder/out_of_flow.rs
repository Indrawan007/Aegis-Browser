//! Elements with `position: absolute` or `fixed`. They are left out of the
//! layout around them, which only notes where they would have been.

use aegis_core::{Point, Rect};
use aegis_dom::NodeId;
use aegis_style::{AlignItems, ComputedStyle, Display, MarginValue, Position, Size};

use super::inline::line_alignment;
use super::{
    Builder, ContainingBlock, Shape, Source, content_height, is_inline_display, resolve_align,
    resolve_edges, resolve_inset,
};
use crate::error::LayoutError;
use crate::tree::LayoutBoxId;

/// The margins at the start and end that make up `free` space, if they are `auto`.
fn share_space(free: f32, start_is_auto: bool, end_is_auto: bool) -> (f32, f32) {
    match (start_is_auto, end_is_auto) {
        (true, true) => (free / 2.0, free / 2.0),
        (true, false) => (free, 0.0),
        (false, true) => (0.0, free),
        (false, false) => (0.0, 0.0),
    }
}

/// An element that waits until the rest is laid out.
#[derive(Clone, Copy, Debug)]
pub(super) struct OutOfFlow {
    source: Source,
    place: Option<StaticPlace>,
}

/// The place that an element would have without `position`. It counts where
/// neither of two opposite offsets is set.
#[derive(Clone, Copy, Debug)]
struct StaticPlace {
    /// The box around it, which can still move.
    parent: LayoutBoxId,
    /// Relative to the content of `parent`. A flex or grid container aligns the
    /// element in all of its content instead.
    point: Option<Point>,
    /// The part of the element that is left of and above the point, or the share
    /// of the free space there.
    to_right: f32,
    to_bottom: f32,
}

impl OutOfFlow {
    pub(super) const fn new(source: Source) -> Self {
        Self {
            source,
            place: None,
        }
    }
}

impl Builder<'_> {
    /// Leave an element out of the content of `parent`. It would start at `y`, in
    /// a line or as a block. Returns its index among the elements left out.
    pub(super) fn leave_out(
        &mut self,
        parent: LayoutBoxId,
        source: Source,
        content: ContainingBlock,
        container: &ComputedStyle,
        y: f32,
    ) -> Result<usize, LayoutError> {
        let rtl = container.direction.is_rtl();
        let rect = content.rect;
        let x = if is_inline_display(self.style_of(source)?.display) {
            let (left, right) = self.floats.bounds(y, 0.0, rect.x, rect.right());
            left - rect.x + (right - left).max(0.0) * line_alignment(container, rtl)
        } else if rtl {
            rect.width
        } else {
            0.0
        };
        self.pending_out_of_flow.push(OutOfFlow {
            source,
            place: Some(StaticPlace {
                parent,
                point: Some(Point { x, y: y - rect.y }),
                to_right: f32::from(u8::from(rtl)),
                to_bottom: 0.0,
            }),
        });
        Ok(self.pending_out_of_flow.len() - 1)
    }

    /// Correct the place of an element that was left out, in the content of its
    /// parent. `None` keeps a coordinate.
    pub(super) fn set_static_point(&mut self, index: usize, x: Option<f32>, y: f32) {
        if let Some(OutOfFlow {
            place: Some(StaticPlace {
                point: Some(point), ..
            }),
            ..
        }) = self.pending_out_of_flow.get_mut(index)
        {
            point.x = x.unwrap_or(point.x);
            point.y = y;
        }
    }

    /// Note that the content of `parent` moved down inside it. `first` is the
    /// number of elements that were left out before `parent`.
    pub(super) fn shift_static_points(&mut self, first: usize, parent: LayoutBoxId, shift: f32) {
        for item in self.pending_out_of_flow.iter_mut().skip(first) {
            if let Some(place) = &mut item.place
                && place.parent == parent
                && let Some(point) = &mut place.point
            {
                point.y += shift;
            }
        }
    }

    /// Align the elements that a flex or grid container left out, from index
    /// `first` on, as if each were the only one inside. `shares` turns the
    /// alignment on the cross axis into shares of the free space on the left and
    /// above.
    pub(super) fn align_left_out(
        &mut self,
        first: usize,
        parent: LayoutBoxId,
        align_items: AlignItems,
        shares: impl Fn(f32) -> (f32, f32),
    ) -> Result<(), LayoutError> {
        for index in first..self.pending_out_of_flow.len() {
            let style = self.style_of(self.pending_out_of_flow[index].source)?;
            let cross = match resolve_align(style.align_self, align_items) {
                AlignItems::Center => 0.5,
                AlignItems::FlexEnd | AlignItems::End => 1.0,
                _ => 0.0,
            };
            let (to_right, to_bottom) = shares(cross);
            self.pending_out_of_flow[index].place = Some(StaticPlace {
                parent,
                point: None,
                to_right,
                to_bottom,
            });
        }
        Ok(())
    }

    /// The point where an element would be without `position`, and the parts of
    /// the element that are left of it and above it.
    fn static_place(
        &self,
        item: &OutOfFlow,
        containing_block: Rect,
    ) -> Result<(Point, f32, f32), LayoutError> {
        let Some(place) = item.place else {
            let Rect { x, y, .. } = containing_block;
            return Ok((Point { x, y }, 0.0, 0.0));
        };
        let content = self.box_ref(place.parent)?.content_rect;
        let Point { x, y } = place.point.unwrap_or(Point {
            x: content.width * place.to_right,
            y: content.height * place.to_bottom,
        });
        let origin = Point {
            x: content.x + x,
            y: content.y + y,
        };
        Ok((origin, place.to_right, place.to_bottom))
    }

    /// Lay out the elements that were left out, and move each to its place.
    pub(super) fn process_out_of_flow(
        &mut self,
        roots: &mut Vec<LayoutBoxId>,
    ) -> Result<(), LayoutError> {
        let mut index = 0;
        while index < self.pending_out_of_flow.len() {
            if index > self.limits.max_boxes {
                return Err(LayoutError::LimitExceeded("out-of-flow queue"));
            }
            let item = self.pending_out_of_flow[index];
            let source = item.source;
            let element = source.node();
            index += 1;
            let style = self.style_of(source)?;
            if style.display == Display::None {
                continue;
            }
            let fixed = style.position == Position::Fixed;
            let mut containing_block = self.viewport.rect();
            let mut parent_box = None;
            let ancestors: Vec<NodeId> = self
                .document
                .ancestors(element)
                .map_or_else(|_| Vec::new(), Iterator::collect);
            // A generated box belongs to its element, so that element is its
            // first possible containing block.
            let chain: Vec<NodeId> = match source.pseudo() {
                Some(_) => std::iter::once(element).chain(ancestors).collect(),
                None => ancestors,
            };
            for ancestor in chain {
                if ancestor == element && source.pseudo().is_none() {
                    continue;
                }
                let Ok(ancestor_style) = self.element_style(ancestor) else {
                    continue;
                };
                let contains_element = if fixed {
                    ancestor_style.contains_fixed()
                } else {
                    ancestor_style.contains_absolute()
                };
                if contains_element
                    && let Some(box_id) = self.node_boxes.get(&ancestor).copied()
                    && let Ok(box_) = self.box_ref(box_id)
                {
                    containing_block = box_.padding_box();
                    parent_box = Some(box_id);
                    break;
                }
            }
            let edges = resolve_edges(&style, containing_block.width);
            let left = resolve_inset(&style.left, Some(containing_block.width));
            let right = resolve_inset(&style.right, Some(containing_block.width));
            let top = resolve_inset(&style.top, Some(containing_block.height));
            let bottom = resolve_inset(&style.bottom, Some(containing_block.height));

            // Where it would be without `position`, for a side without offsets.
            let (origin, to_right, to_bottom) = self.static_place(&item, containing_block)?;

            let is_replaced = self.is_replaced_source(&style, source)?;
            let shape = Shape::of(&style, containing_block.width).filter(|_| !is_replaced);
            let has_width = style.width != Size::Auto || left.is_some() && right.is_some();
            // Images keep their own size, and a shape follows from the width.
            let forced_height = match (top, bottom) {
                (Some(top), Some(bottom))
                    if style.height == Size::Auto
                        && !is_replaced
                        && (shape.is_none() || !has_width) =>
                {
                    Some((containing_block.height - top - bottom - edges.vertical_outer()).max(0.0))
                }
                _ => None,
            };
            let own_height = forced_height.or_else(|| {
                let basis = Some(containing_block.height);
                content_height(&style, &style.height, basis, containing_block.width)
            });

            let space = match (left, right) {
                (None, None) if to_right <= 0.0 => containing_block.right() - origin.x,
                (None, None) if to_right >= 1.0 => origin.x - containing_block.x,
                _ => containing_block.width - left.unwrap_or(0.0) - right.unwrap_or(0.0),
            };
            let available = (space - edges.horizontal_outer()).max(0.0);
            let forced_width = if style.width != Size::Auto {
                None
            } else if is_replaced {
                // A drawing without a size of its own fills the space.
                let fills = own_height.is_none() && self.view_box_size(element).is_some();
                if fills {
                    Some(self.intrinsic_width_source(source, available, 0)?)
                } else {
                    None
                }
            } else if has_width {
                Some(available)
            } else if let (Some(shape), Some(height)) = (shape, own_height) {
                Some(self.shaped_width_source(
                    source,
                    &style,
                    shape,
                    height,
                    Some(containing_block.height),
                    containing_block.width,
                    0,
                )?)
            } else {
                let widest = self.intrinsic_width_source(source, available, 0)?;
                // Its longest word fits even if there is no space.
                let narrowest = self.content_widths_source(source, 0)?.min;
                Some(widest.min(available.max(narrowest)))
            };

            let child = self.layout_subject(
                source,
                ContainingBlock::new(containing_block, Some(containing_block.height)),
                Point::default(),
                forced_width,
                forced_height,
                0,
            )?;
            self.apply_pending_relative()?;
            let child_box = self.box_ref(child)?;
            let outer_width = child_box.outer_width();
            let outer_height = child_box.outer_height();
            // Between two offsets, `auto` margins share the free space.
            let is_auto = |margin: &MarginValue| *margin == MarginValue::Auto;
            let (auto_left, auto_right) =
                (is_auto(&style.margin_left), is_auto(&style.margin_right));
            let free_x = match (left, right) {
                (Some(left), Some(right)) if auto_left || auto_right => {
                    containing_block.width - left - right - outer_width
                }
                _ => 0.0,
            };
            let margins_x = share_space(free_x.max(0.0), auto_left, auto_right);
            let (auto_top, auto_bottom) =
                (is_auto(&style.margin_top), is_auto(&style.margin_bottom));
            let margins_y = match (top, bottom) {
                (Some(top), Some(bottom)) => {
                    let free = containing_block.height - top - bottom - outer_height;
                    share_space(free, auto_top, auto_bottom)
                }
                _ => (0.0, 0.0),
            };
            {
                let child_box = self.box_mut(child)?;
                child_box.margin.left += margins_x.0;
                child_box.margin.right += margins_x.1;
                child_box.margin.top += margins_y.0;
                child_box.margin.bottom += margins_y.1;
            }
            // With both offsets, the one at the start of the text counts.
            let rtl = style.direction.is_rtl();
            let mx = if free_x > 0.0 {
                containing_block.x + left.unwrap_or(0.0) + margins_x.0
            } else if let Some(left) = left.filter(|_| !rtl || right.is_none()) {
                containing_block.x + left
            } else if let Some(right) = right {
                containing_block.right() - right - outer_width
            } else {
                origin.x - outer_width * to_right
            };
            let my = if let Some(top) = top {
                containing_block.y + top + margins_y.0
            } else if let Some(bottom) = bottom {
                containing_block.bottom() - bottom - outer_height
            } else {
                origin.y - outer_height * to_bottom
            };
            self.translate_box(child, mx, my)?;
            if let Some(parent_box) = parent_box {
                self.box_mut(parent_box)?.children.push(child);
            } else if fixed {
                roots.push(child);
            } else if let Some(root) = roots.first().copied() {
                self.box_mut(root)?.children.push(child);
            } else {
                roots.push(child);
            }
        }
        Ok(())
    }
}
