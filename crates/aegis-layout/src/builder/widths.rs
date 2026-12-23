//! Narrowest and preferred widths of content, independent of its container.

use aegis_dom::{NodeId, NodeKind};
use aegis_style::{
    ComputedStyle, Display, FlexDirection, FlexWrap, GridTemplate, Position, Size, TrackSize,
};

use super::breaks::segments;
use super::{Builder, finite_nonneg, is_css_space, is_inline_display, resolve_padding_value};
use crate::error::LayoutError;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ContentWidths {
    /// Width at which only single words and unbreakable boxes fit on a line.
    pub(super) min: f32,
    /// Width at which no line has to wrap.
    pub(super) max: f32,
}

impl ContentWidths {
    fn include(&mut self, other: Self) {
        self.min = self.min.max(other.min);
        self.max = self.max.max(other.max);
    }
}

/// Widths of a sequence of blocks and lines. Adds up a line exactly like inline
/// layout does, so that content fits its own preferred width.
#[derive(Default)]
struct FlowMeasure {
    widths: ContentWidths,
    line: f32,
    /// Whether there is text or an atomic box on the line.
    has_items: bool,
    /// White space in front of the next item.
    space: Option<f32>,
    /// Whether the space in front of the next item is part of the line already.
    collapsed: bool,
    /// Edges of inline elements that start at the next item.
    opening: f32,
    /// Width of the last item with the edges attached to it.
    last_item: f32,
}

impl FlowMeasure {
    fn add_space(&mut self, width: f32) {
        if self.has_items && !self.collapsed && self.space.is_none() {
            self.space = Some(width);
        }
    }

    fn push(&mut self, item: ContentWidths) {
        self.line += self.space.take().unwrap_or_default() + self.opening + item.max;
        self.last_item = self.opening + item.min;
        self.widths.min = self.widths.min.max(self.last_item);
        self.opening = 0.0;
        self.collapsed = false;
        self.has_items = true;
    }

    fn start_element(&mut self, left: f32) {
        if let Some(space) = self.space.take() {
            self.line += space;
            self.collapsed = true;
        }
        self.opening += left;
    }

    fn end_element(&mut self, right: f32) {
        self.line += self.opening + right;
        self.last_item += self.opening + right;
        self.widths.min = self.widths.min.max(self.last_item);
        self.opening = 0.0;
    }

    fn end_line(&mut self) {
        self.widths.max = self.widths.max.max(self.line + self.opening);
        *self = Self {
            widths: self.widths,
            ..Self::default()
        };
    }
}

impl Builder<'_> {
    /// Widths of the contents of an element, without its own size, padding,
    /// and border. Percentages inside count as `auto`.
    pub(super) fn content_widths(
        &mut self,
        element: NodeId,
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        if let Some(widths) = self.content_widths.get(&element) {
            return Ok(*widths);
        }
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("content width depth"));
        }
        let style = self.element_style(element)?;
        let children = self.document.node(element)?.children();
        let widths = match style.display {
            Display::Table | Display::InlineTable => {
                let table = self.build_table(element, &style)?;
                self.table_content_widths(&table, depth + 1)?
            }
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid => {
                self.item_widths(element, &style, children, depth + 1)?
            }
            _ => self.flow_widths(element, children, depth + 1)?,
        };
        self.content_widths.insert(element, widths);
        Ok(widths)
    }

    pub(super) fn flow_widths(
        &mut self,
        parent: NodeId,
        children: &[NodeId],
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        let mut measure = FlowMeasure::default();
        self.measure_flow(parent, children, false, &mut measure, depth)?;
        measure.end_line();
        Ok(measure.widths)
    }

    fn measure_flow(
        &mut self,
        parent: NodeId,
        children: &[NodeId],
        inside_inline: bool,
        measure: &mut FlowMeasure,
        depth: usize,
    ) -> Result<(), LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("content width depth"));
        }
        let style = self.element_style(parent)?;
        let space = self.measure(" ", &style).width;
        for &child in children {
            match self.document.node(child)?.kind() {
                NodeKind::Text(text) => {
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        let word = rest.trim_start_matches(is_css_space);
                        if word.len() < rest.len() {
                            measure.add_space(space);
                        }
                        let end = word.find(is_css_space).unwrap_or(word.len());
                        if end > 0 {
                            let mut widths = ContentWidths::default();
                            for part in segments(&word[..end]) {
                                let width = self.measure(part, &style).width;
                                widths.min = widths.min.max(width);
                                widths.max += width;
                            }
                            measure.push(widths);
                        }
                        rest = &word[end..];
                    }
                }
                NodeKind::Element(_) => {
                    let child_style = self.element_style(child)?;
                    if child_style.display == Display::None
                        || matches!(child_style.position, Position::Absolute | Position::Fixed)
                    {
                        continue;
                    }
                    if self.tag_name(child)? == "br" {
                        measure.end_line();
                        continue;
                    }
                    let replaced = self.is_replaced(&child_style, child)?;
                    let is_inline = child_style.display == Display::Inline && !replaced;
                    if is_inline || child_style.display == Display::Contents {
                        let children = self.document.node(child)?.children();
                        let inside_inline = inside_inline || is_inline;
                        let has_edges = is_inline && self.has_inline_edges(&child_style);
                        let edges = self.resolve_edges(&child_style, 0.0);
                        if has_edges {
                            measure.start_element(edges.left_outer());
                        }
                        self.measure_flow(child, children, inside_inline, measure, depth + 1)?;
                        if has_edges {
                            measure.end_element(edges.right_outer());
                        }
                        continue;
                    }
                    let widths = self.outer_widths(child, depth + 1)?;
                    if inside_inline || is_inline_display(child_style.display) {
                        measure.push(widths);
                    } else {
                        measure.end_line();
                        measure.widths.include(widths);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Flex items next to or below each other, or grid items in equal columns.
    fn item_widths(
        &mut self,
        element: NodeId,
        style: &ComputedStyle,
        children: &[NodeId],
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        let mut largest = ContentWidths::default();
        let mut total = ContentWidths::default();
        let mut count = 0_usize;
        for child in children {
            let widths = match self.document.node(*child)?.kind() {
                NodeKind::Text(_) => {
                    self.flow_widths(element, std::slice::from_ref(child), depth)?
                }
                NodeKind::Element(_) => {
                    let child_style = self.element_style(*child)?;
                    if child_style.display == Display::None
                        || matches!(child_style.position, Position::Absolute | Position::Fixed)
                    {
                        continue;
                    }
                    self.outer_widths(*child, depth)?
                }
                _ => continue,
            };
            if widths.max > 0.0 {
                count += 1;
            }
            largest.include(widths);
            total.min += widths.min;
            total.max += widths.max;
        }
        let gap = resolve_padding_value(style.column_gap, 0.0);
        let gaps = |count: usize| gap * count.saturating_sub(1) as f32;
        if matches!(style.display, Display::Grid | Display::InlineGrid) {
            let GridTemplate::Tracks(tracks) = &style.grid_template_columns else {
                return Ok(largest);
            };
            let mut widths = ContentWidths {
                min: gaps(tracks.len()),
                max: gaps(tracks.len()),
            };
            for track in tracks {
                let (min, max) = match track {
                    TrackSize::Px(width) => (*width, *width),
                    _ => (largest.min, largest.max),
                };
                widths.min += min;
                widths.max += max;
            }
            return Ok(widths);
        }
        let is_row = matches!(
            style.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
        if !is_row {
            return Ok(largest);
        }
        Ok(ContentWidths {
            min: if style.flex_wrap == FlexWrap::NoWrap {
                total.min + gaps(count)
            } else {
                largest.min
            },
            max: total.max + gaps(count),
        })
    }

    /// Widths that a box asks of its container, up to its margin edges.
    pub(super) fn outer_widths(
        &mut self,
        element: NodeId,
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        let mut style = self.element_style(element)?;
        let edges = self.resolve_edges(&style, 0.0);
        let extra = edges.horizontal_outer();
        let mut widths = if self.is_replaced(&style, element)? {
            // An image sized in percent can shrink to nothing.
            let mut shrinks = false;
            for size in [&mut style.width, &mut style.max_width, &mut style.min_width] {
                if matches!(size, Size::Percent(_)) {
                    *size = Size::Auto;
                    shrinks = true;
                }
            }
            let (width, _) = self.replaced_size(element, &style, 0.0, None, None);
            ContentWidths {
                min: if shrinks { 0.0 } else { width },
                max: width,
            }
        } else {
            let is_table = matches!(style.display, Display::Table | Display::InlineTable);
            if matches!(style.width, Size::Px(_)) {
                let mut width = self
                    .specified_width(element, &style, 0.0)?
                    .unwrap_or_default();
                if is_table {
                    width = width.max(self.content_widths(element, depth)?.min);
                }
                ContentWidths {
                    min: width,
                    max: width,
                }
            } else {
                self.content_widths(element, depth)?
            }
        };
        if let Size::Px(limit) = style.max_width {
            widths.min = widths.min.min(limit);
            widths.max = widths.max.min(limit);
        }
        if let Size::Px(limit) = style.min_width {
            widths.min = widths.min.max(limit);
            widths.max = widths.max.max(limit);
        }
        Ok(ContentWidths {
            min: finite_nonneg(widths.min + extra),
            max: finite_nonneg(widths.max + extra),
        })
    }
}
