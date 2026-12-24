//! What form controls show: marks, texts, the text cursor, and the frame around
//! the element that has the focus.

use aegis_compositor::{BorderStyle, DisplayList, PaintBorder, Rgba, TextPaint};
use aegis_core::{Point, Rect};
use aegis_dom::{ControlKind, NodeId};
use aegis_layout::{LayoutBox, SELECT_ARROW_WIDTH};
use aegis_style::ComputedStyle;

use super::{Painter, to_rgba};
use crate::field::FieldText;
use crate::text::{is_italic, typeface};

const ACCENT: Rgba = Rgba::new(0, 95, 204, 255);
const FRAME: Rgba = Rgba::new(118, 118, 118, 255);
const DISABLED: Rgba = Rgba::new(197, 197, 197, 255);
const PLACEHOLDER: Rgba = Rgba::new(117, 117, 117, 255);
const SELECTION: Rgba = Rgba::new(172, 206, 247, 255);
const FOCUS_WIDTH: f32 = 2.0;
/// Largest checkbox or radio button. Larger boxes have it in their middle.
const MAX_TOGGLE_SIDE: f32 = 64.0;

impl Painter<'_> {
    /// Draw a checkbox or a radio button. Returns `false` for other controls, and
    /// for those that the stylesheet draws.
    pub(super) fn paint_toggle(
        &self,
        list: &mut DisplayList,
        layout_box: &LayoutBox,
        node: NodeId,
        style: &ComputedStyle,
    ) -> bool {
        let kind = self.document.control_kind(node);
        let Some(kind) = kind.filter(|kind| kind.is_toggle() && style.native_appearance) else {
            return false;
        };
        let rect = layout_box.rect;
        let side = rect.width.min(rect.height).min(MAX_TOGGLE_SIDE).round();
        let left = (rect.x + (rect.width - side) / 2.0).round();
        let top = (rect.y + (rect.height - side) / 2.0).round();
        let is_disabled = self.document.is_disabled(node);
        let is_checked = self.document.is_checked(node);
        let color = match (is_disabled, is_checked) {
            (true, _) => DISABLED,
            (false, true) => ACCENT,
            (false, false) => FRAME,
        };
        let center = Point {
            x: left + side / 2.0,
            y: top + side / 2.0,
        };
        let radius = side / 2.0;
        if kind == ControlKind::Radio {
            let line = if is_checked { side * 0.12 } else { 1.0 };
            fill_disc(list, center, radius, color);
            fill_disc(list, center, radius - line, Rgba::WHITE);
            if is_checked {
                fill_disc(list, center, radius * 0.55, color);
            }
            return true;
        }
        let square = Rect::new(left, top, side, side);
        list.fill_rect(square, color);
        if is_checked {
            // A check mark of small squares.
            let unit = side / 13.0;
            let pen = (2.0 * unit).round().max(1.0);
            let points = [(2.5, 6.0), (5.0, 8.5), (9.5, 3.5)];
            for line in points.windows(2) {
                let (from, to) = (line[0], line[1]);
                let steps = ((to.0 - from.0) * unit).ceil().max(1.0);
                for step in 0..=steps as u32 {
                    let part = step as f32 / steps;
                    let x = left + (from.0 + (to.0 - from.0) * part) * unit;
                    let y = top + (from.1 + (to.1 - from.1) * part) * unit;
                    let dot = Rect::new(x.round(), y.round(), pen, pen);
                    list.fill_rect(dot, Rgba::WHITE);
                }
            }
        } else {
            let inside = Rect::new(left + 1.0, top + 1.0, side - 2.0, side - 2.0);
            if !inside.is_empty() {
                list.fill_rect(inside, Rgba::WHITE);
            }
        }
        true
    }

    /// Draw the text of a control, with the selection and the text cursor if it
    /// has the focus.
    pub(super) fn paint_control_text(
        &self,
        list: &mut DisplayList,
        layout_box: &LayoutBox,
        node: NodeId,
        style: &ComputedStyle,
    ) {
        let Some(kind) = self.document.control_kind(node) else {
            return;
        };
        let has_arrow = kind == ControlKind::Select && style.native_appearance;
        let mut area = layout_box.content_rect;
        if has_arrow {
            area.width = (area.width - SELECT_ARROW_WIDTH).max(0.0);
            paint_arrow(list, layout_box.content_rect, to_rgba(style.color));
        }
        if kind.is_toggle() || area.is_empty() {
            return;
        }
        let Some(field) = FieldText::new(self.document, style, layout_box, node) else {
            return;
        };
        let focus = self.document.focus();
        let has_cursor = kind.has_text() && focus.is_some_and(|focus| focus.node == node);
        // The cursor can stand right behind the content.
        let clip = Rect::new(area.x - 1.0, area.y, area.width + 2.0, area.height);
        let clip = if kind == ControlKind::TextArea {
            clip
        } else {
            // Letters can be higher than the control.
            let whole = layout_box.padding_box();
            Rect::new(clip.x, whole.y, clip.width, whole.height)
        };
        list.push_clip(clip);
        if field.is_empty() {
            let placeholder = self.document.attribute(node, "placeholder");
            if let Some(text) = placeholder.ok().flatten().filter(|_| kind.has_text()) {
                let kind = if kind == ControlKind::Password {
                    // This is no secret.
                    ControlKind::Text
                } else {
                    kind
                };
                let hint = FieldText::with_text(style, layout_box, kind, text.to_owned());
                paint_field(list, &hint, style, PLACEHOLDER, clip);
            }
        }
        if has_cursor {
            for rect in field.selected_areas() {
                list.fill_rect(rect, SELECTION);
            }
        }
        paint_field(list, &field, style, to_rgba(style.color), clip);
        if has_cursor {
            list.fill_rect(field.cursor(), to_rgba(style.color));
        }
        list.pop_clip();
    }

    /// Draw a frame around the element that gets the keys, if the user has to see
    /// which one that is.
    pub(super) fn paint_focus(
        &self,
        list: &mut DisplayList,
        layout_box: &LayoutBox,
        node: NodeId,
        style: &ComputedStyle,
    ) {
        let focus = self.document.focus().filter(|focus| focus.node == node);
        let kind = self.document.control_kind(node);
        let is_needed = |by_keyboard| by_keyboard || kind.is_some_and(ControlKind::has_text);
        if !style.shows_focus || !focus.is_some_and(|focus| is_needed(focus.by_keyboard)) {
            return;
        }
        let rect = layout_box.rect;
        list.border(PaintBorder {
            rect: Rect::new(
                rect.x - FOCUS_WIDTH,
                rect.y - FOCUS_WIDTH,
                rect.width + 2.0 * FOCUS_WIDTH,
                rect.height + 2.0 * FOCUS_WIDTH,
            ),
            radii: [aegis_core::Size::default(); 4],
            widths: [FOCUS_WIDTH; 4],
            colors: [ACCENT; 4],
            styles: [BorderStyle::Solid; 4],
        });
    }
}

fn paint_field(
    list: &mut DisplayList,
    field: &FieldText,
    style: &ComputedStyle,
    color: Rgba,
    clip: Rect,
) {
    for part in field.parts(clip) {
        list.text(TextPaint {
            origin: part.origin,
            text: part.text,
            rtl: part.rtl,
            font_family: typeface(style).family().css_name().to_owned(),
            font_size: style.font_size.max(0.0),
            font_weight: style.font_weight,
            italic: is_italic(style),
            color,
        });
    }
}

/// A triangle that points down, at the right end of a list.
fn paint_arrow(list: &mut DisplayList, content: Rect, color: Rgba) {
    const ROWS: u8 = 5;
    let middle = (content.right() - SELECT_ARROW_WIDTH / 2.0).round();
    let top = (content.y + (content.height - f32::from(ROWS)) / 2.0).round();
    for row in 0..ROWS {
        let half = f32::from(ROWS - row);
        let rect = Rect::new(middle - half, top + f32::from(row), 2.0 * half, 1.0);
        list.fill_rect(rect, color);
    }
}

/// Fill a circle with smooth edges.
fn fill_disc(list: &mut DisplayList, center: Point, radius: f32, color: Rgba) {
    const SAMPLES: u8 = 4;
    if radius <= 0.0 {
        return;
    }
    let (left, right) = ((center.x - radius).floor(), (center.x + radius).ceil());
    let (top, bottom) = ((center.y - radius).floor(), (center.y + radius).ceil());
    let coverage = |x: f32, y: f32| {
        let place = |sample: u8| (f32::from(sample) + 0.5) / f32::from(SAMPLES);
        let samples = (0..SAMPLES).flat_map(|row| (0..SAMPLES).map(move |column| (column, row)));
        let inside = samples.filter(|&(column, row)| {
            let (dx, dy) = (x + place(column) - center.x, y + place(row) - center.y);
            dx * dx + dy * dy <= radius * radius
        });
        inside.count() as f32 / (f32::from(SAMPLES) * f32::from(SAMPLES))
    };
    for row in 0..(bottom - top) as u32 {
        let y = top + row as f32;
        let mut solid: Option<Rect> = None;
        for column in 0..(right - left) as u32 {
            let x = left + column as f32;
            let part = coverage(x, y);
            if part >= 1.0 {
                let start = solid.map_or(x, |solid| solid.x);
                solid = Some(Rect::new(start, y, x + 1.0 - start, 1.0));
            } else if part > 0.0 {
                let alpha = (f32::from(color.a) * part).round() as u8;
                let color = Rgba::new(color.r, color.g, color.b, alpha);
                list.fill_rect(Rect::new(x, y, 1.0, 1.0), color);
            }
        }
        if let Some(solid) = solid {
            list.fill_rect(solid, color);
        }
    }
}
