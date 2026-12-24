//! Form controls that show their own state: text fields, checkboxes, and lists.

use aegis_core::Rect;
use aegis_dom::{ControlKind, NodeId};
use aegis_style::{ComputedStyle, Overflow, VerticalAlign};

use super::Builder;
use crate::error::LayoutError;
use crate::tree::{BoxKind, LayoutBoxId};

/// Options that are measured for the width of a list.
const MAX_MEASURED_OPTIONS: usize = 1_000;
/// Space for the arrow of a list.
pub const SELECT_ARROW_WIDTH: f32 = 16.0;
const TOGGLE_SIDE: f32 = 13.0;
/// The height of a small letter, as a part of the font size.
const X_HEIGHT: f32 = 0.5;

/// Where a box is placed on a line.
#[derive(Clone, Copy)]
pub(super) enum LinePlace {
    /// Its height above the baseline.
    Baseline(f32),
    Top,
    /// Its height.
    Bottom(f32),
}

impl Builder<'_> {
    pub(super) fn control_kind(&self, element: NodeId) -> Option<ControlKind> {
        self.document.control_kind(element)
    }

    pub(super) fn is_button(&self, element: NodeId) -> Result<bool, LayoutError> {
        Ok(self.tag_name(element)? == "button")
    }

    /// Content size of a control whose styles do not tell it.
    pub(super) fn natural_control_size(
        &self,
        element: NodeId,
        kind: ControlKind,
        style: &ComputedStyle,
    ) -> (f32, f32) {
        let number = |name, default: f32| {
            let number = self.number_attribute(element, name);
            number
                .filter(|&number| number >= 1.0)
                .map_or(default, |number| number.min(1_000.0))
        };
        let digit = self.measure("0", style);
        let line = control_line_height(&digit);
        match kind {
            ControlKind::Text | ControlKind::Password => (number("size", 20.0) * digit.width, line),
            ControlKind::TextArea => (
                number("cols", 20.0) * digit.width,
                number("rows", 2.0) * line,
            ),
            ControlKind::Checkbox | ControlKind::Radio => (TOGGLE_SIDE, TOGGLE_SIDE),
            ControlKind::Button => {
                let label = self.document.control_text(element);
                (self.measure(&label, style).width, line)
            }
            ControlKind::Select => {
                let options = self.document.options(element).into_iter();
                let labels = options
                    .take(MAX_MEASURED_OPTIONS)
                    .map(|option| self.document.option_label(option));
                let width = labels
                    .map(|label| self.measure(&label, style).width)
                    .fold(0.0, f32::max);
                let arrow = if style.native_appearance {
                    SELECT_ARROW_WIDTH
                } else {
                    0.0
                };
                (width + arrow, line)
            }
            ControlKind::Hidden => (0.0, 0.0),
        }
    }

    /// Where the letters of a control stand, or its lower edge.
    pub(super) fn control_baseline(
        &self,
        element: NodeId,
        style: &ComputedStyle,
        content: Rect,
    ) -> f32 {
        match self.control_kind(element) {
            Some(ControlKind::TextArea | ControlKind::Checkbox | ControlKind::Radio) | None => {
                content.bottom()
            }
            Some(_) => {
                let metrics = self.measure("0", style);
                let line = control_line_height(&metrics);
                let half_leading = (line - metrics.content_ascent - metrics.content_descent) / 2.0;
                let top = content.y + (content.height - line) / 2.0;
                top + half_leading + metrics.content_ascent
            }
        }
    }

    /// How a box that was laid out at the top of the page is placed on a line,
    /// and how much of it is below the baseline there.
    pub(super) fn line_place(
        &self,
        id: LayoutBoxId,
        style: &ComputedStyle,
        parent_style: &ComputedStyle,
    ) -> Result<(LinePlace, f32), LayoutError> {
        let current = self.box_ref(id)?;
        let height = current.outer_height();
        let ascent = match style.vertical_align {
            VerticalAlign::Top => return Ok((LinePlace::Top, 0.0)),
            VerticalAlign::Bottom => return Ok((LinePlace::Bottom(height), 0.0)),
            VerticalAlign::Middle => (height + parent_style.font_size * X_HEIGHT) / 2.0,
            VerticalAlign::Baseline => {
                let hides = style.overflow_x != Overflow::Visible;
                let element = current
                    .node
                    .filter(|_| current.kind == BoxKind::InlineBlock);
                let is_button = element.map(|element| self.is_button(element)).transpose()?;
                let baseline = match current.kind {
                    BoxKind::Control => Some(current.baseline),
                    BoxKind::Replaced => None,
                    BoxKind::InlineBlock if hides && is_button != Some(true) => None,
                    BoxKind::InlineBlock => self.last_baseline(id)?,
                    _ => self.first_baseline(id)?,
                };
                let ascent = baseline.map(|it| it - current.margin_box().y);
                ascent.unwrap_or(height).clamp(0.0, height.max(0.0))
            }
        };
        Ok((LinePlace::Baseline(ascent), height - ascent))
    }

    /// The baseline of the last text inside a box.
    fn last_baseline(&self, id: LayoutBoxId) -> Result<Option<f32>, LayoutError> {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            let current = self.box_ref(id)?;
            if current.floating {
                continue;
            }
            if matches!(current.kind, BoxKind::Text | BoxKind::Control) {
                return Ok(Some(current.baseline));
            }
            stack.extend(current.children.iter());
        }
        Ok(None)
    }
}

/// Text in a control always fits into its line, unlike other text.
fn control_line_height(metrics: &crate::text::TextMetrics) -> f32 {
    metrics
        .line_height
        .max(metrics.content_ascent + metrics.content_descent)
}
