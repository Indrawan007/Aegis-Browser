//! Boxes with `float`, which the content after them flows around.

use aegis_core::{Point, Rect};
use aegis_style::{Clear, ComputedStyle, Display, Overflow, Size};

use super::{
    Builder, ContainingBlock, EPSILON, FlowItem, Shape, Source, content_height, content_width,
    finite_nonneg, limit_width, resolve_edges,
};
use crate::error::LayoutError;
use crate::tree::LayoutBoxId;

/// A box that has not found its place yet.
pub(super) struct FloatingBox {
    id: LayoutBoxId,
    on_left: bool,
    clear: Clear,
    /// Size with its margins.
    pub(super) width: f32,
    height: f32,
}

#[derive(Clone, Copy, Debug)]
struct PlacedFloat {
    on_left: bool,
    /// The margin box.
    rect: Rect,
    /// The lowest bottom edge of this box and all before it.
    lowest: f32,
}

/// The floating boxes of one block formatting context.
#[derive(Debug, Default)]
pub(super) struct Floats {
    placed: Vec<PlacedFloat>,
    /// The boxes that later ones can be next to.
    active: Vec<PlacedFloat>,
    left_bottom: Option<f32>,
    right_bottom: Option<f32>,
    /// The top edge of the last box; no later box is higher.
    last_top: Option<f32>,
}

impl Floats {
    /// Boxes with a part below `y`. Next to the last box, only a few can have one.
    fn below(&self, y: f32) -> impl Iterator<Item = &PlacedFloat> {
        let floats = if self.last_top.is_some_and(|last_top| y >= last_top) {
            &self.active
        } else {
            &self.placed
        };
        floats
            .iter()
            .rev()
            .take_while(move |float| float.lowest > y + EPSILON)
            .filter(move |float| float.rect.bottom() > y + EPSILON)
    }

    /// The part of the space from `left` to `right` that is free between `y` and
    /// `y + height`.
    pub(super) fn bounds(&self, y: f32, height: f32, left: f32, right: f32) -> (f32, f32) {
        let floats = self
            .below(y)
            .filter(|float| float.rect.y <= y || float.rect.y < y + height - EPSILON);
        narrow(floats, left, right)
    }

    /// The next place below `y` where a box ends.
    pub(super) fn next_bottom(&self, y: f32) -> Option<f32> {
        self.below(y)
            .map(|float| float.rect.bottom())
            .min_by(f32::total_cmp)
    }

    /// The bottom of the boxes that `clear` refers to. `container` is the style
    /// of the block around the element.
    pub(super) fn bottom(&self, clear: Clear, container: &ComputedStyle) -> Option<f32> {
        let (left, right) = clear.sides(container.direction.is_rtl());
        let left = self.left_bottom.filter(|_| left);
        let right = self.right_bottom.filter(|_| right);
        // `None` is less than any number.
        if left > right { left } else { right }
    }

    /// Height from `top` to the end of all boxes.
    pub(super) fn height_below(&self, top: f32) -> f32 {
        let bottom = self
            .left_bottom
            .into_iter()
            .chain(self.right_bottom)
            .fold(top, f32::max);
        finite_nonneg(bottom - top)
    }

    /// Whether a box starts below `y`.
    fn starts_below(&self, y: f32) -> bool {
        self.below(y).any(|float| float.rect.y > y)
    }

    /// Find the place for a box between `left` and `right`, at `y` or below.
    fn place(&mut self, float: &FloatingBox, y: f32, left: f32, right: f32) -> Point {
        let mut top = self.last_top.map_or(y, |last_top| y.max(last_top));
        let bounds = loop {
            self.active
                .retain(|active| active.rect.bottom() > top + EPSILON);
            let bounds = narrow(self.active.iter(), left, right);
            let is_narrowed = bounds.0 > left || bounds.1 < right;
            if !is_narrowed || float.width <= bounds.1 - bounds.0 + EPSILON {
                break bounds;
            }
            let bottoms = self.active.iter().map(|active| active.rect.bottom());
            match bottoms.min_by(f32::total_cmp) {
                Some(bottom) => top = bottom,
                None => break bounds,
            }
        };
        let x = if float.on_left {
            bounds.0
        } else {
            bounds.1 - float.width
        };

        let rect = Rect::new(x, top, float.width, float.height);
        let side = if float.on_left {
            &mut self.left_bottom
        } else {
            &mut self.right_bottom
        };
        *side = Some(side.map_or(rect.bottom(), |bottom| bottom.max(rect.bottom())));
        self.last_top = Some(top);
        let lowest = self
            .placed
            .last()
            .map_or(rect.bottom(), |last| last.lowest.max(rect.bottom()));
        let placed = PlacedFloat {
            on_left: float.on_left,
            rect,
            lowest,
        };
        self.placed.push(placed);
        if float.width > 0.0 {
            self.active.push(placed);
        }
        Point { x, y: top }
    }
}

/// The part of the space from `left` to `right` that `floats` leave.
fn narrow<'a>(floats: impl Iterator<Item = &'a PlacedFloat>, left: f32, right: f32) -> (f32, f32) {
    floats.fold((left, right), |(left, right), float| {
        if float.on_left {
            (left.max(float.rect.right()), right)
        } else {
            (left, right.min(float.rect.x))
        }
    })
}

impl Builder<'_> {
    /// Lay out content that floating boxes outside do not affect. Its height
    /// includes its own floating boxes.
    pub(super) fn with_own_floats(
        &mut self,
        top: f32,
        layout: impl FnOnce(&mut Self) -> Result<f32, LayoutError>,
    ) -> Result<f32, LayoutError> {
        let outer = std::mem::take(&mut self.floats);
        let height = layout(self)?;
        let own = std::mem::replace(&mut self.floats, outer);
        Ok(height.max(own.height_below(top)))
    }

    /// Whether an element in a block container keeps floating boxes inside and
    /// goes next to those outside, instead of only its lines.
    pub(super) fn encloses_floats(
        &self,
        source: Source,
        style: &ComputedStyle,
    ) -> Result<bool, LayoutError> {
        Ok(!matches!(style.display, Display::Block | Display::ListItem)
            || style.overflow_x != Overflow::Visible
            || style.overflow_y != Overflow::Visible
            || self.is_replaced_source(style, source)?)
    }

    /// Lay out a floating box. [`Self::place_float`] moves it to its place.
    pub(super) fn layout_float(
        &mut self,
        source: Source,
        content: ContainingBlock,
        container: &ComputedStyle,
        depth: usize,
    ) -> Result<FloatingBox, LayoutError> {
        let style = self.style_of(source)?;
        // Tables find their width on their own.
        let forced_width = if style.width == Size::Auto
            && style.display != Display::Table
            && !self.is_replaced_source(&style, source)?
        {
            let edges = resolve_edges(&style, content.rect.width);
            let space = content.rect.width - edges.horizontal_outer();
            let basis = content.rect.width;
            let height = content_height(&style, &style.height, content.definite_height, basis);
            Some(match (Shape::of(&style, basis), height) {
                (Some(shape), Some(height)) => {
                    let height_basis = content.definite_height;
                    let depth = depth + 1;
                    self.shaped_width_source(
                        source,
                        &style,
                        shape,
                        height,
                        height_basis,
                        basis,
                        depth,
                    )?
                }
                _ => {
                    let widths = self.content_widths_source(source, depth + 1)?;
                    finite_nonneg(widths.max.min(space.max(widths.min)))
                }
            })
        } else {
            None
        };
        let id = self.layout_subject(
            source,
            ContainingBlock {
                shares_floats: false,
                ..content
            },
            Point::default(),
            forced_width,
            None,
            depth + 1,
        )?;
        let layout_box = self.box_mut(id)?;
        layout_box.floating = true;
        Ok(FloatingBox {
            id,
            on_left: style.float.is_left(container.direction.is_rtl()),
            clear: style.clear,
            width: layout_box.outer_width(),
            height: layout_box.outer_height(),
        })
    }

    /// Put a floating box into `parent`, at `y` or below.
    pub(super) fn place_float(
        &mut self,
        parent: LayoutBoxId,
        content: ContainingBlock,
        container: &ComputedStyle,
        y: f32,
        float: FloatingBox,
    ) -> Result<(), LayoutError> {
        let y = self
            .floats
            .bottom(float.clear, container)
            .map_or(y, |bottom| y.max(bottom));
        let rect = content.rect;
        let place = self.floats.place(&float, y, rect.x, rect.right());
        self.translate_box(float.id, place.x, place.y)?;
        self.box_mut(parent)?.children.push(float.id);
        Ok(())
    }

    /// Place the floating boxes among items that need no line.
    pub(super) fn place_beside_lines(
        &mut self,
        parent: LayoutBoxId,
        content: ContainingBlock,
        container: &ComputedStyle,
        y: f32,
        items: &[FlowItem],
        depth: usize,
    ) -> Result<(), LayoutError> {
        for item in items {
            match item {
                FlowItem::Float { source } => {
                    let float = self.layout_float(*source, content, container, depth)?;
                    self.place_float(parent, content, container, y, float)?;
                }
                FlowItem::OutOfFlow { source } => {
                    self.leave_out(parent, *source, content, container, y)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Find the place for a box that floating boxes must not overlap. `top` is
    /// where its border box would start. Returns its new top, the space it has as
    /// a container, and its content width if that differs from its own.
    pub(super) fn avoid_floats(
        &mut self,
        source: Source,
        style: &ComputedStyle,
        container: Rect,
        top: f32,
        depth: usize,
    ) -> Result<(f32, Rect, Option<f32>), LayoutError> {
        if self.floats.next_bottom(top).is_none() {
            return Ok((top, container, None));
        }
        let edges = resolve_edges(style, container.width);
        let inner = edges.border.horizontal() + edges.padding.horizontal();
        // Percentages refer to the whole width of the container.
        let forced_width = match style.width {
            Size::Percent(_) | Size::Calc(_) => content_width(style, &style.width, container.width)
                .map(|width| limit_width(width, style, container.width)),
            _ => None,
        };
        let needed = if let Some(width) = forced_width {
            width + inner
        } else if style.display == Display::Table {
            self.outer_widths_source(source, depth + 1)?.min - edges.margin.horizontal()
        } else if style.width == Size::Auto && !self.is_replaced_source(style, source)? {
            limit_width(0.0, style, container.width) + inner
        } else {
            self.intrinsic_width_source(source, container.width, depth + 1)? + inner
        };

        let mut top = top;
        while let Some(next) = self.floats.next_bottom(top) {
            let mut height = 0.0;
            let mut place = None;
            for _ in 0..2 {
                let (left, right) = self
                    .floats
                    .bounds(top, height, container.x, container.right());
                if left <= container.x && right >= container.right() {
                    place = Some((container, None));
                } else if needed > right - left + EPSILON {
                    place = None;
                    break;
                } else {
                    // Margins can overlap the floating boxes.
                    let left = (left - edges.margin.left).max(container.x);
                    let right = (right + edges.margin.right).min(container.right());
                    let rect = Rect::new(left, container.y, finite_nonneg(right - left), 0.0);
                    place = Some((rect, forced_width));
                }
                if !self.floats.starts_below(top) {
                    break;
                }
                // The box could reach down to the next ones.
                let (rect, forced_width) = place.unwrap_or((container, None));
                height =
                    self.measured_height_source(source, rect.width, forced_width, depth + 1)?
                        + edges.border.vertical()
                        + edges.padding.vertical();
            }
            if let Some((rect, forced_width)) = place {
                return Ok((top, rect, forced_width));
            }
            top = next;
        }
        Ok((top, container, None))
    }
}
