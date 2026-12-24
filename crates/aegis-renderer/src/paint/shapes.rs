//! Round corners and shadows of boxes.

use aegis_compositor::{BorderStyle, DisplayList, PaintBorder, PaintShadow, RoundRect};
use aegis_core::{Rect, Size};
use aegis_layout::{BoxKind, LayoutBox, LayoutTree};
use aegis_style::{BoxArea, ComputedStyle, PaddingValue};

use super::images::box_area;
use super::to_rgba;

/// The outline of the border of a box.
pub(super) fn border_shape(
    layout: &LayoutTree,
    layout_box: &LayoutBox,
    style: &ComputedStyle,
) -> RoundRect {
    let rect = layout_box.rect;
    let is_square = |[x, y]: &[PaddingValue; 2]| {
        matches!(
            (x, y),
            (PaddingValue::Px(0.0), _) | (_, PaddingValue::Px(0.0))
        )
    };
    // Cells with collapsed borders share them with their neighbors.
    if style.border_radii.iter().all(is_square) || layout_box.border_sources.is_some() {
        return RoundRect::from(rect);
    }
    let mut radii = style.border_radii.each_ref().map(|[x, y]| Size {
        width: resolve(x, rect.width),
        height: resolve(y, rect.height),
    });
    // An inline element on several lines is only round at its ends.
    if layout_box.kind == BoxKind::Inline
        && let Some(node) = layout_box.node
    {
        let mut parts = layout.boxes_for_node(node);
        let first = parts.next().map(|part| part.id);
        let last = parts.last().map(|part| part.id).or(first);
        let (left, right) = if layout_box.rtl {
            (last, first)
        } else {
            (first, last)
        };
        if left != Some(layout_box.id) {
            radii[0] = Size::default();
            radii[3] = Size::default();
        }
        if right != Some(layout_box.id) {
            radii[1] = Size::default();
            radii[2] = Size::default();
        }
    }
    RoundRect::new(rect, radii)
}

fn resolve(radius: &PaddingValue, side: f32) -> f32 {
    match radius {
        PaddingValue::Px(value) => *value,
        PaddingValue::Percent(percent) => side * percent / 100.0,
        PaddingValue::Calc(calc) => calc.resolve(side).max(0.0),
    }
}

/// The shape of another area of a box whose border has the shape `outer`.
pub(super) fn area_shape(outer: &RoundRect, layout_box: &LayoutBox, area: BoxArea) -> RoundRect {
    let inner = box_area(layout_box, area);
    if !outer.is_rounded() {
        return RoundRect::from(inner);
    }
    let Rect { x, y, .. } = outer.rect;
    outer.inset([
        inner.y - y,
        outer.rect.right() - inner.right(),
        outer.rect.bottom() - inner.bottom(),
        inner.x - x,
    ])
}

/// Move the edge of a background below a border that hides it. Otherwise, its
/// color would shine through at the smooth edges of the corners.
pub(super) fn below_border(shape: RoundRect, border: &PaintBorder) -> RoundRect {
    let is_hidden = shape.is_rounded()
        && (0..4).all(|side| {
            border.styles[side] == BorderStyle::Solid
                && border.colors[side].a == u8::MAX
                && border.widths[side] >= 1.0
        });
    if is_hidden {
        shape.inset([0.5; 4])
    } else {
        shape
    }
}

/// Paint the shadows outside of a box or those inside of its border.
pub(super) fn paint_shadows(
    list: &mut DisplayList,
    layout_box: &LayoutBox,
    style: &ComputedStyle,
    border: &RoundRect,
    inset: bool,
) {
    let mut outline = *border;
    if inset {
        outline = area_shape(border, layout_box, BoxArea::Padding);
    }
    for shadow in style.box_shadow.iter().rev() {
        if shadow.inset != inset {
            continue;
        }
        let growth = if inset { shadow.spread } else { -shadow.spread };
        let shape = outline.inset([growth; 4]).moved(shadow.x, shadow.y);
        let numbers = [
            shape.rect.x,
            shape.rect.y,
            shape.rect.width,
            shape.rect.height,
        ];
        if numbers.iter().all(|number| number.is_finite()) {
            list.shadow(PaintShadow {
                outline,
                shape,
                // CSS counts both sides of the edge.
                blur: shadow.blur / 2.0,
                color: to_rgba(shadow.color),
                inset,
            });
        }
    }
}
