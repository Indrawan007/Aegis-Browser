//! Narrowest and preferred widths of content, independent of its container.

use aegis_dom::{NodeId, NodeKind};
use aegis_style::{
    Clear, ComputedStyle, ContentSize, Display, FlexDirection, FlexWrap, Float, GridTemplate,
    Position, PseudoKind, Size, TrackSize,
};

use super::breaks::{BreakState, OBJECT};
use super::inline::ends;
use super::white_space::{Piece, expand_tabs, lines, pieces};
use super::{
    Builder, Shape, Source, box_sizing_extra, content_height, content_width, finite_nonneg,
    is_inline_display, resolve_edges, resolve_padding_value,
};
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
    /// Width of the items since the last place where a line can end.
    unit: f32,
    breaks: BreakState,
    /// Number of characters on the line.
    column: usize,
    /// Preferred width of the floating boxes next to the current content.
    floats: f32,
}

impl FlowMeasure {
    fn add_space(&mut self, width: f32, wraps: bool) {
        if self.has_items && !self.collapsed && self.space.is_none() {
            self.space = Some(width);
        }
        self.breaks.add_space(wraps);
    }

    /// Add text or a box that starts and ends with the given characters.
    fn push(&mut self, item: ContentWidths, (first, last): (char, char), wraps: bool) {
        let space = self.space.take().unwrap_or_default();
        if self.breaks.allows(first, wraps) {
            self.unit = 0.0;
        } else {
            self.unit += space;
        }
        self.unit += self.opening + item.min;
        self.widths.min = self.widths.min.max(self.unit);
        self.line += space + self.opening + item.max;
        self.breaks.add_text(last, wraps);
        self.opening = 0.0;
        self.collapsed = false;
        self.has_items = true;
    }

    /// Add white space that is kept. It can stick out at the end of a line.
    fn push_kept_space(&mut self, width: f32) {
        self.line += self.space.take().unwrap_or_default() + self.opening + width;
        self.unit += self.opening;
        self.widths.min = self.widths.min.max(self.unit);
        self.breaks.add_space(true);
        self.opening = 0.0;
        self.collapsed = false;
        self.has_items = true;
    }

    fn start_element(&mut self, left: f32) {
        if let Some(space) = self.space.take() {
            self.line += space;
            self.unit += space;
            self.collapsed = true;
        }
        self.opening += left;
    }

    fn end_element(&mut self, right: f32) {
        self.line += self.opening + right;
        self.unit += self.opening + right;
        self.widths.min = self.widths.min.max(self.unit);
        self.opening = 0.0;
    }

    /// Add a floating box, which leaves the current line as it is.
    fn push_float(&mut self, item: ContentWidths) {
        self.widths.min = self.widths.min.max(item.min);
        self.floats += item.max;
    }

    fn end_line(&mut self) {
        self.widths.max = self.widths.max.max(self.line + self.opening + self.floats);
        *self = Self {
            widths: self.widths,
            floats: self.floats,
            ..Self::default()
        };
    }
}

impl Builder<'_> {
    /// Replace the widths that depend on the content of a box.
    pub(super) fn resolve_content_sizes(&mut self) -> Result<(), LayoutError> {
        let is_content = |size: &Size| matches!(size, Size::Content(_));
        let nodes: Vec<NodeId> = self
            .document
            .descendants(self.document.root())?
            .filter(|node| {
                self.styles.get(*node).is_some_and(|style| {
                    style.display != Display::None
                        && [&style.width, &style.min_width, &style.max_width]
                            .into_iter()
                            .any(is_content)
                })
            })
            .collect();
        // Boxes can contain others of this kind, whose widths come first.
        for node in nodes.into_iter().rev() {
            let mut style = self.element_style(node)?;
            // The widths of images and tables depend on their content anyway, and
            // columns have none.
            let has_own_width = matches!(
                style.display,
                Display::Table
                    | Display::InlineTable
                    | Display::TableColumn
                    | Display::TableColumnGroup
            ) || self.is_replaced(&style, node)?;
            let widths = if has_own_width {
                None
            } else {
                // Contents that are nested too deeply count as `auto`.
                self.content_widths(node, 0).ok()
            };
            // Boxes in the flow would fill their container.
            let fills = !is_inline_display(style.display)
                && style.float == Float::None
                && !matches!(style.position, Position::Absolute | Position::Fixed);
            if style.width == Size::Content(ContentSize::Fit)
                && widths.is_some()
                && fills
                && style.max_width == Size::Auto
            {
                style.max_width = Size::Percent(100.0);
            }
            let extra = box_sizing_extra(&style, 0.0).horizontal();
            let resolve = |size: &mut Size, fits: bool| {
                let Size::Content(kind) = size else {
                    return;
                };
                *size = match (kind, widths) {
                    (ContentSize::Min, Some(widths)) => Size::Px(widths.min + extra),
                    (ContentSize::Max, Some(widths)) => Size::Px(widths.max + extra),
                    (ContentSize::Fit, Some(widths)) if fits => Size::Px(widths.max + extra),
                    _ => Size::Auto,
                };
            };
            resolve(&mut style.width, fills);
            resolve(&mut style.min_width, false);
            resolve(&mut style.max_width, false);
            self.sized_styles.insert(node, style);
        }
        Ok(())
    }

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
        let mut widths = match style.display {
            Display::Table | Display::InlineTable => {
                let table = self.build_table(element, &style)?;
                self.table_content_widths(&table, depth + 1)?
            }
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid => {
                self.item_widths(element, &style, children, depth + 1)?
            }
            _ => self.flow_widths(element, children, depth + 1)?,
        };
        // Generated boxes are part of the flow. In a flex or grid container
        // they are items, which `item_widths` already counts.
        if !matches!(
            style.display,
            Display::Table
                | Display::InlineTable
                | Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
        ) {
            for kind in PseudoKind::ALL {
                let Some(pseudo_widths) = self.pseudo_outer_widths(element, kind, depth + 1)?
                else {
                    continue;
                };
                let pseudo_inline = self
                    .styles
                    .pseudo_style(element, kind)
                    .is_some_and(|style| {
                        matches!(style.display, Display::Inline | Display::Contents)
                    });
                if pseudo_inline {
                    widths.min = widths.min.max(pseudo_widths.min);
                    widths.max += pseudo_widths.max;
                } else {
                    widths.include(pseudo_widths);
                }
            }
        }
        self.content_widths.insert(element, widths);
        Ok(widths)
    }

    /// Widths of the contents of an element or of its generated box.
    pub(super) fn content_widths_source(
        &mut self,
        source: Source,
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        match source {
            Source::Element(node) => self.content_widths(node, depth),
            Source::Pseudo { owner, kind } => {
                let style = self.style_of(source)?;
                Ok(match content_width(&style, &style.width, 0.0) {
                    Some(width) => ContentWidths {
                        min: width,
                        max: width,
                    },
                    None => self.pseudo_text_widths(owner, kind, &style),
                })
            }
        }
    }

    /// Widths that an element or generated box asks of its container, up to
    /// its margin edges.
    pub(super) fn outer_widths_source(
        &mut self,
        source: Source,
        depth: usize,
    ) -> Result<ContentWidths, LayoutError> {
        match source {
            Source::Element(node) => self.outer_widths(node, depth),
            Source::Pseudo { owner, kind } => self
                .pseudo_outer_widths(owner, kind, depth)
                .map(Option::unwrap_or_default),
        }
    }

    /// Widths of a generated box up to its margin edges, if it has one.
    fn pseudo_outer_widths(
        &mut self,
        owner: NodeId,
        kind: PseudoKind,
        depth: usize,
    ) -> Result<Option<ContentWidths>, LayoutError> {
        let Some(style) = self.pseudo_style_of(owner, kind) else {
            return Ok(None);
        };
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            return Ok(None);
        }
        let source = Source::Pseudo { owner, kind };
        let mut widths = self.content_widths_source(source, depth)?;
        let limit = |size: &Size| {
            let is_fixed = matches!(size, Size::Px(_));
            is_fixed.then(|| content_width(&style, size, 0.0)).flatten()
        };
        if let Some(limit) = limit(&style.max_width) {
            widths.min = widths.min.min(limit);
            widths.max = widths.max.min(limit);
        }
        if let Some(limit) = limit(&style.min_width) {
            widths.min = widths.min.max(limit);
            widths.max = widths.max.max(limit);
        }
        let extra = resolve_edges(&style, 0.0).horizontal_outer();
        Ok(Some(ContentWidths {
            min: finite_nonneg(widths.min + extra),
            max: finite_nonneg(widths.max + extra),
        }))
    }

    /// Narrowest and preferred widths of generated text.
    fn pseudo_text_widths(
        &mut self,
        owner: NodeId,
        kind: PseudoKind,
        style: &ComputedStyle,
    ) -> ContentWidths {
        let text = self.pseudo_text(owner, kind);
        let white_space = style.white_space;
        let space = self.measure(" ", style).width;
        let mut widths = ContentWidths::default();
        let mut column = 0;
        for line in lines(&text, white_space) {
            let line = expand_tabs(&line, white_space, &mut column);
            let mut line_width = 0.0;
            for (_, piece) in pieces(&line, white_space) {
                match piece {
                    Piece::Space => line_width += space,
                    Piece::KeptSpace(text) => line_width += self.measure(text, style).width,
                    Piece::Word(text) => {
                        let width = self.measure(text, style).width;
                        widths.min = widths.min.max(width);
                        line_width += width;
                    }
                }
            }
            widths.max = widths.max.max(line_width);
        }
        widths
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
        let white_space = style.white_space;
        for &child in children {
            match self.document.node(child)?.kind() {
                NodeKind::Text(text) => {
                    for (index, line) in lines(text, white_space).iter().enumerate() {
                        if index > 0 {
                            measure.end_line();
                        }
                        let line = expand_tabs(line, white_space, &mut measure.column);
                        for (_, piece) in pieces(&line, white_space) {
                            match piece {
                                Piece::Space => measure.add_space(space, white_space.wraps()),
                                Piece::KeptSpace(text) => {
                                    measure.push_kept_space(self.measure(text, &style).width);
                                }
                                Piece::Word(text) => {
                                    let width = self.measure(text, &style).width;
                                    let widths = ContentWidths {
                                        min: width,
                                        max: width,
                                    };
                                    measure.push(widths, ends(text), white_space.wraps());
                                }
                            }
                        }
                    }
                }
                NodeKind::Element(_) => {
                    let child_style = self.element_style(child)?;
                    if child_style.display == Display::None
                        || matches!(child_style.position, Position::Absolute | Position::Fixed)
                    {
                        continue;
                    }
                    if child_style.float != Float::None {
                        let widths = self.outer_widths(child, depth + 1)?;
                        if child_style.clear != Clear::None {
                            // It goes below the others.
                            measure.widths.max = measure.widths.max.max(measure.floats);
                            measure.floats = 0.0;
                        }
                        measure.push_float(widths);
                        continue;
                    }
                    match self.tag_name(child)? {
                        "br" => {
                            measure.end_line();
                            if child_style.clear != Clear::None {
                                measure.floats = 0.0;
                            }
                            continue;
                        }
                        "wbr" => {
                            measure.breaks.add_space(true);
                            continue;
                        }
                        _ => {}
                    }
                    let replaced = self.is_replaced(&child_style, child)?;
                    let is_inline = child_style.display == Display::Inline && !replaced;
                    if is_inline || child_style.display == Display::Contents {
                        let children = self.document.node(child)?.children();
                        let inside_inline = inside_inline || is_inline;
                        let has_edges = is_inline && self.has_inline_edges(&child_style);
                        let edges = resolve_edges(&child_style, 0.0);
                        if has_edges {
                            measure.start_element(edges.left_outer());
                        }
                        self.measure_pseudo_text(child, PseudoKind::Before, measure)?;
                        self.measure_flow(child, children, inside_inline, measure, depth + 1)?;
                        self.measure_pseudo_text(child, PseudoKind::After, measure)?;
                        if has_edges {
                            measure.end_element(edges.right_outer());
                        }
                        continue;
                    }
                    let widths = self.outer_widths(child, depth + 1)?;
                    if inside_inline || is_inline_display(child_style.display) {
                        measure.push(widths, (OBJECT, OBJECT), white_space.wraps());
                    } else {
                        measure.end_line();
                        if child_style.clear != Clear::None {
                            measure.floats = 0.0;
                        }
                        measure.widths.include(ContentWidths {
                            min: widths.min,
                            max: widths.max + measure.floats,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Generated text of an inline element, measured like its own text.
    fn measure_pseudo_text(
        &mut self,
        owner: NodeId,
        kind: PseudoKind,
        measure: &mut FlowMeasure,
    ) -> Result<(), LayoutError> {
        let Some(style) = self.pseudo_style_of(owner, kind) else {
            return Ok(());
        };
        if !matches!(style.display, Display::Inline | Display::Contents) {
            return Ok(());
        }
        let text = self.pseudo_text(owner, kind);
        let space = self.measure(" ", &style).width;
        for (index, line) in lines(&text, style.white_space).iter().enumerate() {
            if index > 0 {
                measure.end_line();
            }
            let line = expand_tabs(line, style.white_space, &mut measure.column);
            for (_, piece) in pieces(&line, style.white_space) {
                match piece {
                    Piece::Space => measure.add_space(space, style.white_space.wraps()),
                    Piece::KeptSpace(text) => {
                        measure.push_kept_space(self.measure(text, &style).width);
                    }
                    Piece::Word(text) => {
                        let width = self.measure(text, &style).width;
                        measure.push(
                            ContentWidths {
                                min: width,
                                max: width,
                            },
                            ends(text),
                            style.white_space.wraps(),
                        );
                    }
                }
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
        let mut all: Vec<ContentWidths> = Vec::new();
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
            all.push(widths);
        }
        for kind in PseudoKind::ALL {
            if let Some(widths) = self.pseudo_outer_widths(element, kind, depth + 1)? {
                all.push(widths);
            }
        }
        let mut largest = ContentWidths::default();
        let mut total = ContentWidths::default();
        let mut count = 0_usize;
        for widths in all {
            if widths.max > 0.0 {
                count += 1;
            }
            largest.include(widths);
            total.min += widths.min;
            total.max += widths.max;
        }
        let gap = resolve_padding_value(&style.column_gap, 0.0);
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
        let edges = resolve_edges(&style, 0.0);
        let extra = edges.horizontal_outer();
        let mut widths = if self.is_replaced(&style, element)? {
            // An image sized in percent can shrink to nothing.
            let mut shrinks = false;
            for size in [&mut style.width, &mut style.max_width, &mut style.min_width] {
                if matches!(size, Size::Percent(_) | Size::Calc(_)) {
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
                let mut width = content_width(&style, &style.width, 0.0).unwrap_or_default();
                if is_table {
                    width = width.max(self.content_widths(element, depth)?.min);
                }
                ContentWidths {
                    min: width,
                    max: width,
                }
            } else {
                let shape = Shape::of(&style, 0.0).filter(|_| style.width == Size::Auto);
                let height = content_height(&style, &style.height, None, 0.0);
                match (shape, height) {
                    (Some(shape), Some(height)) => {
                        let width =
                            self.shaped_width(element, &style, shape, height, None, 0.0, depth)?;
                        ContentWidths {
                            min: width,
                            max: width,
                        }
                    }
                    _ => self.content_widths(element, depth)?,
                }
            }
        };
        let limit = |size: &Size| {
            let is_fixed = matches!(size, Size::Px(_));
            is_fixed.then(|| content_width(&style, size, 0.0)).flatten()
        };
        if let Some(limit) = limit(&style.max_width) {
            widths.min = widths.min.min(limit);
            widths.max = widths.max.min(limit);
        }
        if let Some(limit) = limit(&style.min_width) {
            widths.min = widths.min.max(limit);
            widths.max = widths.max.max(limit);
        }
        Ok(ContentWidths {
            min: finite_nonneg(widths.min + extra),
            max: finite_nonneg(widths.max + extra),
        })
    }
}
