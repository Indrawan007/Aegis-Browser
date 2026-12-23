mod lists;
mod table;
mod widths;

use std::collections::HashMap;

use aegis_core::{Point, Rect};
use aegis_dom::{Document, NodeId, NodeKind};
use aegis_style::{
    AlignItems, AlignSelf, BorderCollapse, ComputedStyle, Display, FlexBasis, FlexDirection, FlexWrap,
    GridAutoFlow, GridTemplate, JustifyContent, MarginValue, Overflow, PaddingValue, Position,
    Size, TextAlign, TrackSize,
};

use crate::ImageSizes;
use crate::error::LayoutError;
use crate::geometry::{Edges, Viewport, sanitize_extent};
use crate::limits::LayoutLimits;
use crate::text::{TextMetrics, TextShaper};
use crate::tree::{BoxKind, LayoutBox, LayoutBoxId, LayoutTree};

use table::Table;
use widths::ContentWidths;

const EPSILON: f32 = 0.01;

#[derive(Clone, Copy, Debug)]
struct ContainingBlock {
    /// Content box of the containing block. `height` is not used for
    /// percentage resolution; `definite_height` carries that explicitly.
    rect: Rect,
    definite_height: Option<f32>,
}

impl ContainingBlock {
    fn new(rect: Rect, definite_height: Option<f32>) -> Self {
        Self {
            rect,
            definite_height,
        }
    }
}

#[derive(Clone, Debug)]
enum FlowItem {
    Text { owner: NodeId, text: String },
    Atomic { element: NodeId },
    Break,
    Element { element: NodeId },
}

#[derive(Clone, Debug)]
enum InlineFrag {
    Text {
        owner: NodeId,
        text: String,
        rel_x: f32,
        width: f32,
        height: f32,
        ascent: f32,
    },
    Atomic {
        box_id: LayoutBoxId,
    },
}

#[derive(Clone, Debug)]
struct InlineLine {
    y: f32,
    used: f32,
    height: f32,
    ascent: f32,
    frags: Vec<InlineFrag>,
    force: bool,
}

impl InlineLine {
    fn new(y: f32, base_height: f32, base_ascent: f32) -> Self {
        Self {
            y,
            used: 0.0,
            height: base_height,
            ascent: base_ascent,
            frags: Vec::new(),
            force: false,
        }
    }

    fn reset(&mut self, y: f32, base_height: f32, base_ascent: f32) {
        self.y = y;
        self.used = 0.0;
        self.height = base_height;
        self.ascent = base_ascent;
        self.frags.clear();
        self.force = false;
    }
}

#[derive(Clone, Copy, Debug)]
struct ResolvedEdges {
    margin: Edges<f32>,
    border: Edges<f32>,
    padding: Edges<f32>,
}

impl ResolvedEdges {
    fn horizontal_outer(self) -> f32 {
        self.margin.horizontal() + self.border.horizontal() + self.padding.horizontal()
    }

    fn vertical_outer(self) -> f32 {
        self.margin.vertical() + self.border.vertical() + self.padding.vertical()
    }
}

#[derive(Clone, Debug)]
enum ItemSource {
    Element(NodeId),
    /// Bare text inside a flex/grid container becomes an anonymous item.
    Text {
        owner: NodeId,
        text: String,
    },
}

impl ItemSource {
    const fn is_anonymous_text(&self) -> bool {
        matches!(self, Self::Text { .. })
    }
}

#[derive(Clone, Debug)]
struct FlexItem {
    source: ItemSource,
    /// DOM order used as a stable tiebreaker after `order`.
    dom_order: usize,
    style: ComputedStyle,
    base_main: f32,
    final_main: f32,
    grow: f32,
    shrink: f32,
    order: i32,
    align_self: AlignSelf,
    main_edges: f32,
    cross_edges: f32,
    estimated_cross: f32,
}

#[derive(Clone, Debug)]
struct GridItem {
    source: ItemSource,
    style: ComputedStyle,
    row: usize,
    column: usize,
}

/// The vertical margins of an element after collapsing them with those of its
/// first and last children.
#[derive(Clone, Copy, Debug)]
struct CollapsedMargins {
    top: f32,
    bottom: f32,
    /// The element is empty, so that its own top and bottom margins meet. Both
    /// fields then hold the combined margin.
    through: bool,
}

/// In-flow content of a block container, as far as margins are concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlowChild {
    Inline,
    Block(NodeId),
}

pub(crate) struct Builder<'a> {
    document: &'a Document,
    styles: &'a aegis_style::StyledDocument,
    shaper: &'a dyn TextShaper,
    images: &'a ImageSizes,
    viewport: Viewport,
    limits: LayoutLimits,
    boxes: Vec<LayoutBox>,
    node_boxes: HashMap<NodeId, LayoutBoxId>,
    collapsed_margins: HashMap<NodeId, CollapsedMargins>,
    content_widths: HashMap<NodeId, ContentWidths>,
    /// Heights of tables, by the available width.
    measured_heights: HashMap<(NodeId, u32), f32>,
    /// Numbers of list items.
    ordinals: HashMap<NodeId, i32>,
    pending_out_of_flow: Vec<NodeId>,
    relative_offsets: Vec<(LayoutBoxId, (f32, f32))>,
    relative_applied: usize,
    text_fragments: usize,
    inline_items: usize,
}

impl<'a> Builder<'a> {
    pub(crate) fn new(
        document: &'a Document,
        styles: &'a aegis_style::StyledDocument,
        shaper: &'a dyn TextShaper,
        images: &'a ImageSizes,
        viewport: Viewport,
        limits: LayoutLimits,
    ) -> Self {
        Self {
            document,
            styles,
            shaper,
            images,
            viewport,
            limits,
            boxes: Vec::new(),
            node_boxes: HashMap::new(),
            collapsed_margins: HashMap::new(),
            content_widths: HashMap::new(),
            measured_heights: HashMap::new(),
            ordinals: HashMap::new(),
            pending_out_of_flow: Vec::new(),
            relative_offsets: Vec::new(),
            relative_applied: 0,
            text_fragments: 0,
            inline_items: 0,
        }
    }

    pub(crate) fn build(mut self) -> Result<LayoutTree, LayoutError> {
        let mut roots = Vec::new();
        let viewport_rect = self.viewport.rect();
        let root_context = ContainingBlock::new(viewport_rect, Some(self.viewport.height));
        if let Some(root_element) = self.document.document_element() {
            let style = self.element_style(root_element)?;
            if style.display != Display::None {
                let id = self.layout_element(
                    root_element,
                    root_context,
                    Point::default(),
                    None,
                    None,
                    0,
                )?;
                roots.push(id);
            }
        }
        if roots.is_empty() {
            let id = self.alloc_box(BoxKind::AnonymousBlock, None)?;
            let root = self.box_mut(id)?;
            root.rect = viewport_rect;
            root.content_rect = viewport_rect;
            root.scroll_width = viewport_rect.width;
            root.scroll_height = viewport_rect.height;
            roots.push(id);
        }

        self.apply_pending_relative()?;
        self.process_out_of_flow(&mut roots)?;
        self.apply_pending_relative()?;
        self.refresh_scroll_metrics(&roots);

        Ok(LayoutTree::new(
            self.viewport,
            self.boxes,
            roots,
            self.node_boxes,
            HashMap::new(),
        ))
    }

    fn alloc_box(
        &mut self,
        kind: BoxKind,
        node: Option<NodeId>,
    ) -> Result<LayoutBoxId, LayoutError> {
        if self.boxes.len() >= self.limits.max_boxes {
            return Err(LayoutError::LimitExceeded("layout box count"));
        }
        let id = LayoutBoxId(self.boxes.len() as u32);
        self.boxes.push(LayoutBox {
            id,
            node,
            kind,
            rect: Rect::default(),
            content_rect: Rect::default(),
            margin: Edges::default(),
            border: Edges::default(),
            padding: Edges::default(),
            children: Vec::new(),
            text: None,
            baseline: 0.0,
            scroll_width: 0.0,
            scroll_height: 0.0,
            scrollable_x: false,
            scrollable_y: false,
            border_sources: None,
        });
        Ok(id)
    }

    fn box_mut(&mut self, id: LayoutBoxId) -> Result<&mut LayoutBox, LayoutError> {
        self.boxes
            .get_mut(id.0 as usize)
            .ok_or(LayoutError::InvalidGeometry)
    }

    fn box_ref(&self, id: LayoutBoxId) -> Result<&LayoutBox, LayoutError> {
        self.boxes
            .get(id.0 as usize)
            .ok_or(LayoutError::InvalidGeometry)
    }

    fn element_style(&self, node: NodeId) -> Result<ComputedStyle, LayoutError> {
        self.styles
            .get(node)
            .cloned()
            .ok_or(LayoutError::MissingStyle(node))
    }

    fn tag_name(&self, node: NodeId) -> Result<&str, LayoutError> {
        let node = self.document.node(node)?;
        match node.kind() {
            NodeKind::Element(data) => Ok(data.name()),
            _ => Err(LayoutError::MissingStyle(node.id())),
        }
    }

    fn measure(&self, text: &str, style: &ComputedStyle) -> TextMetrics {
        let metrics = self.shaper.measure(text, style);
        TextMetrics {
            width: finite_nonneg(metrics.width),
            ascent: finite_nonneg(metrics.ascent),
            descent: finite_nonneg(metrics.descent),
            line_height: finite_nonneg(metrics.line_height),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_element(
        &mut self,
        element: NodeId,
        containing: ContainingBlock,
        margin_origin: Point,
        forced_content_width: Option<f32>,
        forced_content_height: Option<f32>,
        depth: usize,
    ) -> Result<LayoutBoxId, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("layout depth"));
        }
        let style = self.element_style(element)?;
        if style.display == Display::None {
            let id = self.alloc_box(BoxKind::Block, Some(element))?;
            self.node_boxes.entry(element).or_insert(id);
            return Ok(id);
        }
        let replaced = self.is_replaced(&style, element)?;
        let edges = self.resolve_edges(&style, containing.rect.width);
        let mut margin = edges.margin;

        let replaced_size = replaced.then(|| {
            self.replaced_size(
                element,
                &style,
                containing.rect.width,
                forced_content_width,
                forced_content_height
                    .or_else(|| resolve_size_height(style.height, containing.definite_height)),
            )
        });
        let table = if !replaced
            && matches!(style.display, Display::Table | Display::InlineTable)
        {
            Some(self.build_table(element, &style)?)
        } else {
            None
        };
        let unlimited_width = if let Some((width, _)) = replaced_size {
            finite_extent(width)
        } else if table.is_some() {
            // Whether the table is narrower than this decides on its alignment.
            (containing.rect.width - edges.horizontal_outer()).max(0.0)
        } else if let Some(width) = forced_content_width {
            finite_extent(width)
        } else if let Some(width) = resolve_size_width(style.width, containing.rect.width) {
            finite_extent(width)
        } else if is_block_level_display(style.display) {
            (containing.rect.width
                - margin.horizontal()
                - edges.border.horizontal()
                - edges.padding.horizontal())
            .max(0.0)
        } else {
            (containing.rect.width - edges.border.horizontal() - edges.padding.horizontal())
                .max(0.0)
        };
        let content_width = finite_extent(if let Some(table) = &table {
            let width = match forced_content_width {
                Some(width) => Some(width),
                None => self.specified_width(element, &style, containing.rect.width)?,
            };
            self.table_width(
                table,
                &style,
                width,
                unlimited_width,
                containing.rect.width,
                depth + 1,
            )?
        } else {
            limit_width(unlimited_width, &style, containing.rect.width)
        });

        // A block narrower than its container is placed by `auto` margins.
        let fills_container =
            !replaced && style.width == Size::Auto && content_width >= unlimited_width;
        let mut shift = 0.0;
        if forced_content_width.is_none()
            && !fills_container
            && is_block_level_display(style.display)
        {
            let auto_left = matches!(style.margin_left, MarginValue::Auto);
            let auto_right = matches!(style.margin_right, MarginValue::Auto);
            let auto_count = usize::from(auto_left) + usize::from(auto_right);
            let fixed = if auto_left { 0.0 } else { margin.left }
                + if auto_right { 0.0 } else { margin.right };
            let available = (containing.rect.width
                - content_width
                - edges.border.horizontal()
                - edges.padding.horizontal()
                - fixed)
                .max(0.0);
            if auto_count == 0 {
                shift = match self.legacy_block_alignment(element, &style)? {
                    Some(TextAlign::LegacyCenter) => available / 2.0,
                    Some(TextAlign::LegacyRight) => available,
                    _ => 0.0,
                };
            } else {
                let share = available / auto_count as f32;
                if auto_left {
                    margin.left = share;
                }
                if auto_right {
                    margin.right = share;
                }
            }
        }

        let border_x = margin_origin.x + margin.left + shift;
        let border_y = margin_origin.y + margin.top;
        let content_x = border_x + edges.border.left + edges.padding.left;
        let content_y = border_y + edges.border.top + edges.padding.top;

        let kind = if replaced {
            BoxKind::Replaced
        } else if table.is_some() {
            BoxKind::Table
        } else {
            match style.display {
                Display::Flex | Display::InlineFlex => BoxKind::Flex,
                Display::Grid | Display::InlineGrid => BoxKind::Grid,
                Display::InlineBlock => BoxKind::InlineBlock,
                _ => BoxKind::Block,
            }
        };
        let id = self.alloc_box(kind, Some(element))?;
        self.node_boxes.entry(element).or_insert(id);

        let mut specified_height = forced_content_height
            .or_else(|| resolve_size_height(style.height, containing.definite_height));
        let child_content = ContainingBlock::new(
            Rect::new(content_x, content_y, content_width, 0.0),
            specified_height.map(finite_extent),
        );

        let mut layout_height = match kind {
            BoxKind::Replaced => replaced_size.map_or(0.0, |(_, height)| finite_extent(height)),
            BoxKind::Flex => {
                self.layout_flex_children(id, element, &style, child_content, depth + 1)?
            }
            BoxKind::Grid => {
                self.layout_grid_children(id, element, &style, child_content, depth + 1)?
            }
            _ => match &table {
                Some(table) => {
                    // The specified height is a minimum.
                    specified_height = None;
                    self.layout_table(id, table, &style, child_content, depth + 1)?
                }
                None => {
                    self.layout_block_children(id, element, &style, child_content, depth + 1)?
                }
            },
        };
        if style.display == Display::ListItem && !replaced {
            let content = child_content.rect;
            layout_height = self.add_list_marker(id, element, &style, content, layout_height)?;
        }
        let content_height = specified_height
            .map(finite_extent)
            .unwrap_or_else(|| finite_extent(layout_height));

        let rect = Rect::new(
            border_x,
            border_y,
            finite_extent(content_width + edges.padding.horizontal() + edges.border.horizontal()),
            finite_extent(content_height + edges.padding.vertical() + edges.border.vertical()),
        );
        let content_rect = Rect::new(content_x, content_y, content_width, content_height);
        {
            let layout_box = self.box_mut(id)?;
            layout_box.rect = rect;
            layout_box.content_rect = content_rect;
            layout_box.margin = margin;
            layout_box.border = edges.border;
            layout_box.padding = edges.padding;
        }
        let id = match &table {
            Some(table) if !table.captions.is_empty() => {
                self.add_captions(id, &table.captions, depth + 1)?
            }
            _ => id,
        };
        if matches!(style.position, Position::Relative | Position::Sticky) {
            let (dx, dy) = self.relative_offset(&style, containing);
            if dx != 0.0 || dy != 0.0 {
                self.relative_offsets.push((id, (dx, dy)));
            }
        }
        Ok(id)
    }

    /// How a parent with an `align` attribute, or `<center>`, places a block
    /// that is narrower than itself.
    fn legacy_block_alignment(
        &self,
        element: NodeId,
        style: &ComputedStyle,
    ) -> Result<Option<TextAlign>, LayoutError> {
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            return Ok(None);
        }
        let parent = self.document.node(element)?.parent();
        Ok(parent
            .and_then(|parent| self.styles.get(parent))
            .filter(|parent| {
                matches!(
                    parent.display,
                    Display::Block
                        | Display::FlowRoot
                        | Display::ListItem
                        | Display::InlineBlock
                        | Display::TableCell
                        | Display::TableCaption
                )
            })
            .map(|parent| parent.text_align))
    }

    fn layout_block_children(
        &mut self,
        parent: LayoutBoxId,
        parent_element: NodeId,
        style: &ComputedStyle,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let items = self.collect_flow_items(parent_element, depth)?;
        let open_edges = self.open_edges(parent_element, style, content.rect.width)?;
        self.layout_flow(parent, items, open_edges, style, content, depth)
    }

    /// Lay out blocks and lines inside `parent`. `open_edges` tells whether the
    /// top and bottom margins of the content belong to the parent.
    fn layout_flow(
        &mut self,
        parent: LayoutBoxId,
        items: Vec<FlowItem>,
        (top_open, bottom_open): (bool, bool),
        style: &ComputedStyle,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let mut inline_run: Vec<FlowItem> = Vec::new();
        let mut cursor_y = content.rect.y;
        // Bottom margin of the content above `cursor_y`, not yet applied.
        let mut pending_margin = 0.0_f32;
        // Margins met here already moved the parent; see `collapsed_margins`.
        let mut at_open_top = top_open;

        for item in items {
            let element = match item {
                FlowItem::Element { element } => element,
                _ => {
                    inline_run.push(item);
                    continue;
                }
            };
            if !is_blank_run(&inline_run) {
                cursor_y = self.layout_inline_run(
                    parent,
                    content,
                    style,
                    cursor_y + pending_margin,
                    &inline_run,
                    depth + 1,
                )?;
                pending_margin = 0.0;
                at_open_top = false;
            }
            inline_run.clear();

            let margins = self.collapsed_margins(element, content.rect.width, depth + 1)?;
            let gap = if at_open_top {
                0.0
            } else {
                collapse_margins(pending_margin, margins.top)
            };
            // `layout_element` adds the element's own margin.
            let own_top =
                resolve_margin_value(self.element_style(element)?.margin_top, content.rect.width);
            let child = self.layout_element(
                element,
                content,
                Point {
                    x: content.rect.x,
                    y: cursor_y + gap - own_top,
                },
                None,
                None,
                depth + 1,
            )?;
            self.box_mut(parent)?.children.push(child);
            if margins.through {
                pending_margin = gap;
            } else {
                cursor_y = self.box_ref(child)?.rect.bottom();
                pending_margin = margins.bottom;
                at_open_top = false;
            }
        }

        if !is_blank_run(&inline_run) {
            cursor_y = self.layout_inline_run(
                parent,
                content,
                style,
                cursor_y + pending_margin,
                &inline_run,
                depth + 1,
            )?;
        } else if !bottom_open {
            cursor_y += pending_margin;
        }
        Ok(finite_nonneg(cursor_y - content.rect.y))
    }

    fn bump_inline_items(&mut self, count: usize) -> Result<(), LayoutError> {
        self.inline_items = self.inline_items.saturating_add(count);
        if self.inline_items > self.limits.max_inline_items {
            return Err(LayoutError::LimitExceeded("inline item count"));
        }
        Ok(())
    }

    fn collect_flow_items(
        &mut self,
        parent: NodeId,
        depth: usize,
    ) -> Result<Vec<FlowItem>, LayoutError> {
        let children = self.document.node(parent)?.children();
        self.collect_flow_items_of(parent, children, depth)
    }

    fn collect_flow_items_of(
        &mut self,
        parent: NodeId,
        children: &[NodeId],
        depth: usize,
    ) -> Result<Vec<FlowItem>, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("inline collection depth"));
        }
        let mut out = Vec::new();
        for &child in children {
            let node = self.document.node(child)?;
            match node.kind() {
                NodeKind::Text(text) => {
                    if !text.is_empty() {
                        out.push(FlowItem::Text {
                            owner: parent,
                            text: text.clone(),
                        });
                    }
                }
                NodeKind::Element(_) => {
                    let style = self.element_style(child)?;
                    if style.display == Display::None {
                        continue;
                    }
                    if matches!(style.position, Position::Absolute | Position::Fixed) {
                        self.pending_out_of_flow.push(child);
                        continue;
                    }
                    if self.tag_name(child)? == "br" {
                        out.push(FlowItem::Break);
                        continue;
                    }
                    let replaced = self.is_replaced(&style, child)?;
                    match style.display {
                        Display::Inline if !replaced => {
                            out.extend(self.collect_inline_items(child, depth + 1)?);
                        }
                        Display::Contents => {
                            out.extend(self.collect_flow_items(child, depth + 1)?);
                        }
                        Display::InlineBlock
                        | Display::InlineFlex
                        | Display::InlineGrid
                        | Display::InlineTable => {
                            out.push(FlowItem::Atomic { element: child });
                        }
                        _ if replaced && is_inline_display(style.display) => {
                            out.push(FlowItem::Atomic { element: child });
                        }
                        _ => out.push(FlowItem::Element { element: child }),
                    }
                }
                _ => {}
            }
        }
        self.bump_inline_items(out.len())?;
        Ok(out)
    }

    fn collect_inline_items(
        &mut self,
        element: NodeId,
        depth: usize,
    ) -> Result<Vec<FlowItem>, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("inline collection depth"));
        }
        let children: Vec<NodeId> = self.document.node(element)?.children().to_vec();
        let mut out = Vec::new();
        for child in children {
            let node = self.document.node(child)?;
            match node.kind() {
                NodeKind::Text(text) => {
                    if !text.is_empty() {
                        out.push(FlowItem::Text {
                            owner: element,
                            text: text.clone(),
                        });
                    }
                }
                NodeKind::Element(_) => {
                    let style = self.element_style(child)?;
                    if style.display == Display::None {
                        continue;
                    }
                    if matches!(style.position, Position::Absolute | Position::Fixed) {
                        self.pending_out_of_flow.push(child);
                        continue;
                    }
                    if self.tag_name(child)? == "br" {
                        out.push(FlowItem::Break);
                        continue;
                    }
                    let replaced = self.is_replaced(&style, child)?;
                    match style.display {
                        Display::Contents => {
                            out.extend(self.collect_inline_items(child, depth + 1)?);
                        }
                        Display::Inline if !replaced => {
                            out.extend(self.collect_inline_items(child, depth + 1)?);
                        }
                        _ => out.push(FlowItem::Atomic { element: child }),
                    }
                }
                _ => {}
            }
        }
        self.bump_inline_items(out.len())?;
        Ok(out)
    }

    fn layout_inline_run(
        &mut self,
        parent: LayoutBoxId,
        content: ContainingBlock,
        parent_style: &ComputedStyle,
        start_y: f32,
        items: &[FlowItem],
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("inline layout depth"));
        }
        let base_metrics = self.measure("", parent_style);
        let base_height = base_metrics
            .line_height
            .max(parent_style.font_size.max(0.0));
        let base_ascent = base_metrics
            .ascent
            .max(parent_style.font_size.max(0.0) * 0.8);
        let mut line = InlineLine::new(start_y, base_height, base_ascent);
        let mut pending_space = false;
        let available = content.rect.width.max(0.0);

        for item in items {
            match item {
                FlowItem::Text { owner, text } => {
                    let style = self.element_style(*owner)?;
                    let mut word = String::new();
                    for ch in text.chars() {
                        if is_css_space(ch) {
                            if !word.is_empty() {
                                self.push_inline_word(
                                    parent,
                                    content,
                                    parent_style,
                                    &mut line,
                                    *owner,
                                    &style,
                                    &word,
                                    &mut pending_space,
                                    available,
                                    base_height,
                                    base_ascent,
                                )?;
                                word.clear();
                            }
                            pending_space = true;
                        } else {
                            word.push(ch);
                        }
                    }
                    if !word.is_empty() {
                        self.push_inline_word(
                            parent,
                            content,
                            parent_style,
                            &mut line,
                            *owner,
                            &style,
                            &word,
                            &mut pending_space,
                            available,
                            base_height,
                            base_ascent,
                        )?;
                    }
                }
                FlowItem::Break => {
                    line.force = true;
                    self.finish_inline_line(
                        parent,
                        &mut line,
                        content,
                        parent_style,
                        available,
                        base_height,
                        base_ascent,
                    )?;
                    pending_space = false;
                }
                FlowItem::Atomic { element } | FlowItem::Element { element } => {
                    let style = self.element_style(*element)?;
                    let replaced = self.is_replaced(&style, *element)?;
                    let forced_width = if style.width == Size::Auto && !replaced {
                        Some(
                            self.intrinsic_width(*element, available, depth + 1)?
                                .min(available),
                        )
                    } else {
                        None
                    };
                    let child = self.layout_element(
                        *element,
                        content,
                        Point::default(),
                        forced_width,
                        None,
                        depth + 1,
                    )?;
                    let child_box = self.box_ref(child)?;
                    let outer_width = child_box.outer_width();
                    let outer_height = child_box.outer_height();

                    let space_width = if pending_space && line.used > 0.0 {
                        self.measure(" ", parent_style).width
                    } else {
                        0.0
                    };
                    if !line.frags.is_empty()
                        && line.used + space_width + outer_width > available + EPSILON
                    {
                        self.finish_inline_line(
                            parent,
                            &mut line,
                            content,
                            parent_style,
                            available,
                            base_height,
                            base_ascent,
                        )?;
                    }
                    if pending_space && line.used > 0.0 {
                        let space = self.measure(" ", parent_style).width;
                        line.used += space;
                    }
                    pending_space = false;
                    self.translate_box(child, content.rect.x + line.used, line.y)?;
                    line.frags.push(InlineFrag::Atomic { box_id: child });
                    line.used += outer_width;
                    line.height = line.height.max(outer_height);
                    line.ascent = line.ascent.max(outer_height);
                }
            }
        }

        if !line.frags.is_empty() {
            self.finish_inline_line(
                parent,
                &mut line,
                content,
                parent_style,
                available,
                base_height,
                base_ascent,
            )?;
        }
        Ok(line.y)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_inline_word(
        &mut self,
        parent: LayoutBoxId,
        content: ContainingBlock,
        parent_style: &ComputedStyle,
        line: &mut InlineLine,
        owner: NodeId,
        style: &ComputedStyle,
        word: &str,
        pending_space: &mut bool,
        available: f32,
        base_height: f32,
        base_ascent: f32,
    ) -> Result<(), LayoutError> {
        let metrics = self.measure(word, style);
        let space_width = if *pending_space && line.used > 0.0 {
            self.measure(" ", style).width
        } else {
            0.0
        };
        if !line.frags.is_empty() && line.used + space_width + metrics.width > available + EPSILON {
            self.finish_inline_line(
                parent,
                line,
                content,
                parent_style,
                available,
                base_height,
                base_ascent,
            )?;
        }
        if *pending_space && line.used > 0.0 {
            let space = self.measure(" ", style).width;
            line.used += space;
        }
        *pending_space = false;

        if metrics.width <= available + EPSILON || line.used <= EPSILON {
            if line.frags.is_empty() && metrics.width > available + EPSILON {
                return self.push_split_word(
                    parent,
                    content,
                    parent_style,
                    line,
                    owner,
                    style,
                    word,
                    &metrics,
                    available,
                    base_height,
                    base_ascent,
                );
            }
            self.push_text_frag(line, owner, word.to_owned(), metrics, style);
            return Ok(());
        }
        self.push_split_word(
            parent,
            content,
            parent_style,
            line,
            owner,
            style,
            word,
            &metrics,
            available,
            base_height,
            base_ascent,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn push_split_word(
        &mut self,
        parent: LayoutBoxId,
        content: ContainingBlock,
        parent_style: &ComputedStyle,
        line: &mut InlineLine,
        owner: NodeId,
        style: &ComputedStyle,
        word: &str,
        metrics: &TextMetrics,
        available: f32,
        base_height: f32,
        base_ascent: f32,
    ) -> Result<(), LayoutError> {
        let chars: Vec<char> = word.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            let mut chunk = String::new();
            let mut chunk_width = 0.0;
            while index < chars.len() {
                let ch = chars[index];
                let width = self.measure(&ch.to_string(), style).width;
                let limit = (available - line.used).max(0.0);
                if !chunk.is_empty() && chunk_width + width > limit + EPSILON {
                    break;
                }
                chunk.push(ch);
                chunk_width += width;
                index += 1;
            }
            if chunk.is_empty() {
                break;
            }
            let mut chunk_metrics = *metrics;
            chunk_metrics.width = chunk_width;
            self.push_text_frag(line, owner, chunk, chunk_metrics, style);
            if index < chars.len() {
                self.finish_inline_line(
                    parent,
                    line,
                    content,
                    parent_style,
                    available,
                    base_height,
                    base_ascent,
                )?;
            }
        }
        Ok(())
    }

    fn push_text_frag(
        &self,
        line: &mut InlineLine,
        owner: NodeId,
        text: String,
        metrics: TextMetrics,
        style: &ComputedStyle,
    ) {
        let height = metrics
            .line_height
            .max(metrics.ascent + metrics.descent)
            .max(style.font_size.max(0.0));
        line.frags.push(InlineFrag::Text {
            owner,
            text,
            rel_x: line.used,
            width: metrics.width,
            height,
            ascent: metrics.ascent,
        });
        line.used += metrics.width;
        line.height = line.height.max(height);
        line.ascent = line.ascent.max(metrics.ascent);
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_inline_line(
        &mut self,
        parent: LayoutBoxId,
        line: &mut InlineLine,
        content: ContainingBlock,
        parent_style: &ComputedStyle,
        available: f32,
        base_height: f32,
        base_ascent: f32,
    ) -> Result<(), LayoutError> {
        if line.frags.is_empty() && !line.force {
            return Ok(());
        }
        let offset = match parent_style.text_align {
            TextAlign::Center | TextAlign::LegacyCenter => ((available - line.used) / 2.0).max(0.0),
            TextAlign::Right | TextAlign::End | TextAlign::LegacyRight => {
                (available - line.used).max(0.0)
            }
            TextAlign::Left | TextAlign::LegacyLeft | TextAlign::Start | TextAlign::Justify => 0.0,
        };
        let line_id = self.alloc_box(BoxKind::Line, None)?;
        let line_height = line.height.max(base_height).max(0.0);
        let baseline = line.y + line.ascent.max(base_ascent);
        let frags = std::mem::take(&mut line.frags);
        for frag in frags {
            match frag {
                InlineFrag::Text {
                    owner,
                    text,
                    rel_x,
                    width,
                    height,
                    ascent,
                } => {
                    if self.text_fragments >= self.limits.max_text_fragments {
                        return Err(LayoutError::LimitExceeded("text fragment count"));
                    }
                    self.text_fragments += 1;
                    let text_id = self.alloc_box(BoxKind::Text, Some(owner))?;
                    let rect = Rect::new(
                        content.rect.x + offset + rel_x,
                        baseline - ascent,
                        finite_nonneg(width),
                        finite_nonneg(height),
                    );
                    let text_box = self.box_mut(text_id)?;
                    text_box.rect = rect;
                    text_box.content_rect = rect;
                    text_box.text = Some(text);
                    text_box.baseline = baseline;
                    text_box.scroll_width = rect.width;
                    text_box.scroll_height = rect.height;
                    self.box_mut(line_id)?.children.push(text_id);
                }
                InlineFrag::Atomic { box_id } => {
                    self.translate_box(box_id, offset, 0.0)?;
                    self.box_mut(line_id)?.children.push(box_id);
                }
            }
        }
        let rect = Rect::new(
            content.rect.x,
            line.y,
            finite_nonneg(content.rect.width),
            line_height,
        );
        {
            let line_box = self.box_mut(line_id)?;
            line_box.rect = rect;
            line_box.content_rect = rect;
            line_box.scroll_width = rect.width;
            line_box.scroll_height = rect.height;
        }
        self.box_mut(parent)?.children.push(line_id);
        line.reset(line.y + line_height, base_height, base_ascent);
        Ok(())
    }

    /// Lay out bare text as an anonymous block box with inline line boxes.
    /// Used for CSS anonymous flex and grid items.
    fn layout_anonymous_text(
        &mut self,
        owner: NodeId,
        text: &str,
        width: f32,
        style: &ComputedStyle,
        depth: usize,
    ) -> Result<LayoutBoxId, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("anonymous text layout depth"));
        }
        let width = finite_nonneg(width);
        let id = self.alloc_box(BoxKind::AnonymousBlock, None)?;
        let content = ContainingBlock::new(Rect::new(0.0, 0.0, width, 0.0), None);
        let items = [FlowItem::Text {
            owner,
            text: text.to_owned(),
        }];
        let height = self.layout_inline_run(id, content, style, 0.0, &items, depth + 1)?;
        let rect = Rect::new(0.0, 0.0, width, finite_nonneg(height));
        let anonymous = self.box_mut(id)?;
        anonymous.rect = rect;
        anonymous.content_rect = rect;
        anonymous.scroll_width = rect.width;
        anonymous.scroll_height = rect.height;
        Ok(id)
    }

    fn layout_flex_children(
        &mut self,
        parent: LayoutBoxId,
        parent_element: NodeId,
        style: &ComputedStyle,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("flex layout depth"));
        }
        let row = matches!(
            style.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
        let main_reverse = matches!(
            style.flex_direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        );
        let cross_reverse = style.flex_wrap == FlexWrap::WrapReverse;
        let wrap = style.flex_wrap != FlexWrap::NoWrap;
        let available_main = if row {
            Some(content.rect.width)
        } else {
            content.definite_height
        };
        let main_gap = if row {
            resolve_padding_value(style.column_gap, content.rect.width)
        } else {
            resolve_padding_value(style.row_gap, content.definite_height.unwrap_or(0.0))
        };
        let cross_gap = if row {
            resolve_padding_value(style.row_gap, content.definite_height.unwrap_or(0.0))
        } else {
            resolve_padding_value(style.column_gap, content.rect.width)
        };

        let mut items = self.collect_flex_items(parent_element, style, content, row, depth + 1)?;
        if items.is_empty() {
            return Ok(0.0);
        }
        items.sort_by_key(|item| (item.order, item.dom_order));

        let mut lines: Vec<Vec<usize>> = Vec::new();
        let mut current = Vec::new();
        let mut used = 0.0_f32;
        for (index, item) in items.iter().enumerate() {
            let outer = item.base_main + item.main_edges;
            if wrap && !current.is_empty() {
                if let Some(available) = available_main {
                    if used + main_gap + outer > available + EPSILON {
                        lines.push(std::mem::take(&mut current));
                        used = 0.0;
                    }
                }
            }
            used += if current.is_empty() {
                outer
            } else {
                main_gap + outer
            };
            current.push(index);
        }
        if !current.is_empty() {
            lines.push(current);
        }

        for line in &lines {
            let count = line.len();
            let gaps = main_gap * count.saturating_sub(1) as f32;
            let sum_base: f32 = line
                .iter()
                .map(|&index| items[index].base_main + items[index].main_edges)
                .sum();
            let free = available_main.map_or(0.0, |available| available - gaps - sum_base);
            let grow_sum: f32 = line.iter().map(|&index| items[index].grow).sum();
            let shrink_sum: f32 = line
                .iter()
                .map(|&index| items[index].shrink * items[index].base_main)
                .sum();
            for &index in line {
                let item = &mut items[index];
                let mut main = item.base_main;
                if free > 0.0 && grow_sum > 0.0 {
                    main += free * item.grow / grow_sum;
                } else if free < 0.0 && shrink_sum > 0.0 {
                    main += free * item.shrink * item.base_main / shrink_sum;
                }
                if row {
                    main = limit_width(main, &item.style, content.rect.width);
                }
                item.final_main = finite_extent(main.max(0.0));
            }
        }

        // An image that grew or shrank changes its height as well.
        for item in &mut items {
            let ItemSource::Element(element) = &item.source else {
                continue;
            };
            if row && item.style.height == Size::Auto && self.is_replaced(&item.style, *element)? {
                let (_, height) = self.replaced_size(
                    *element,
                    &item.style,
                    content.rect.width,
                    Some(item.final_main),
                    None,
                );
                item.estimated_cross = height + item.cross_edges;
            }
        }

        let mut line_cross: Vec<f32> = lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|&index| items[index].estimated_cross)
                    .fold(0.0_f32, f32::max)
            })
            .collect();
        let cross_available = if row {
            content.definite_height
        } else {
            Some(content.rect.width)
        };
        let cross_gap_total = cross_gap * lines.len().saturating_sub(1) as f32;
        let natural_cross: f32 = line_cross.iter().sum::<f32>() + cross_gap_total;
        if let Some(available) = cross_available {
            if natural_cross < available && !line_cross.is_empty() {
                let share = (available - natural_cross) / line_cross.len() as f32;
                for cross in &mut line_cross {
                    *cross += share;
                }
            }
        }
        let cross_extent: f32 = line_cross.iter().sum::<f32>() + cross_gap_total;

        let line_main_extent: Vec<f32> = lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|&index| items[index].final_main + items[index].main_edges)
                    .sum::<f32>()
                    + main_gap * line.len().saturating_sub(1) as f32
            })
            .collect();
        let cross_base = if row { content.rect.y } else { content.rect.x };
        let mut cross_cursor = 0.0_f32;
        let mut max_line_main = 0.0_f32;

        for (line_index, line) in lines.iter().enumerate() {
            let line_cross_size = line_cross[line_index];
            let line_main_size = line_main_extent[line_index];
            max_line_main = max_line_main.max(line_main_size);
            let count = line.len();
            let gaps = main_gap * count.saturating_sub(1) as f32;
            let sum_final: f32 = line
                .iter()
                .map(|&index| items[index].final_main + items[index].main_edges)
                .sum();
            let leftover =
                available_main.map_or(0.0, |available| (available - gaps - sum_final).max(0.0));
            let (justify_start, extra_gap) =
                justify_offsets(style.justify_content, leftover, count);
            let line_cross_start = if cross_reverse {
                cross_base + cross_extent - cross_cursor - line_cross_size
            } else {
                cross_base + cross_cursor
            };
            let main_extent_for_line = available_main.unwrap_or(line_main_size);
            let mut logical_pos = justify_start;

            for &index in line {
                let item = &items[index];
                let align = resolve_align(item.align_self, style.align_items);
                let anonymous_text = item.source.is_anonymous_text();
                let cross_is_auto = if row {
                    item.style.height == Size::Auto
                } else {
                    item.style.width == Size::Auto
                };
                let stretch = align == AlignItems::Stretch && (cross_is_auto || anonymous_text);

                let child = if let ItemSource::Text { owner, text } = &item.source {
                    let width = if row {
                        item.final_main
                    } else if stretch {
                        (line_cross_size - item.cross_edges).max(0.0)
                    } else {
                        item.estimated_cross
                            .min((line_cross_size - item.cross_edges).max(0.0))
                    };
                    let child =
                        self.layout_anonymous_text(*owner, text, width, &item.style, depth + 1)?;
                    let target_height = if row {
                        if stretch {
                            Some((line_cross_size - item.cross_edges).max(0.0))
                        } else {
                            None
                        }
                    } else {
                        Some(item.final_main)
                    };
                    if let Some(height) = target_height {
                        let child_box = self.box_mut(child)?;
                        child_box.rect.height = finite_extent(height);
                        child_box.content_rect.height = finite_extent(height);
                    }
                    child
                } else {
                    let ItemSource::Element(element) = &item.source else {
                        return Err(LayoutError::InvalidGeometry);
                    };
                    let forced_width = if row {
                        Some(item.final_main)
                    } else if stretch {
                        Some((line_cross_size - item.cross_edges).max(0.0))
                    } else if cross_is_auto {
                        Some(
                            self.intrinsic_width(*element, content.rect.width, depth + 1)?
                                .min((line_cross_size - item.cross_edges).max(0.0)),
                        )
                    } else {
                        None
                    };
                    let forced_height = if row {
                        if stretch {
                            Some((line_cross_size - item.cross_edges).max(0.0))
                        } else {
                            None
                        }
                    } else {
                        Some(item.final_main)
                    };
                    self.layout_element(
                        *element,
                        content,
                        Point::default(),
                        forced_width,
                        forced_height,
                        depth + 1,
                    )?
                };
                let child_box = self.box_ref(child)?;
                let outer_main = if row {
                    child_box.outer_width()
                } else {
                    child_box.outer_height()
                };
                let outer_cross = if row {
                    child_box.outer_height()
                } else {
                    child_box.outer_width()
                };
                let cross_offset = match align {
                    AlignItems::FlexEnd | AlignItems::End => {
                        (line_cross_size - outer_cross).max(0.0)
                    }
                    AlignItems::Center => ((line_cross_size - outer_cross) / 2.0).max(0.0),
                    _ => 0.0,
                };
                let within_line_cross = if cross_reverse {
                    line_cross_size - cross_offset - outer_cross
                } else {
                    cross_offset
                };
                let cross_position = line_cross_start + within_line_cross;
                let main_position = if main_reverse {
                    content.rect.x_or_y(row) + main_extent_for_line - logical_pos - outer_main
                } else {
                    content.rect.x_or_y(row) + logical_pos
                };
                let (mx, my) = if row {
                    (main_position, cross_position)
                } else {
                    (cross_position, main_position)
                };
                self.translate_box(child, mx, my)?;
                self.box_mut(parent)?.children.push(child);
                logical_pos += outer_main + main_gap + extra_gap;
            }
            cross_cursor += line_cross_size + cross_gap;
        }

        let consumed_height = if row { cross_extent } else { max_line_main };
        Ok(finite_nonneg(consumed_height))
    }

    fn collect_flex_items(
        &mut self,
        parent_element: NodeId,
        container_style: &ComputedStyle,
        content: ContainingBlock,
        row: bool,
        depth: usize,
    ) -> Result<Vec<FlexItem>, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("flex collection depth"));
        }
        let children: Vec<NodeId> = self.document.node(parent_element)?.children().to_vec();
        let mut out = Vec::new();
        let mut dom_order = 0_usize;
        for child in children {
            let node = self.document.node(child)?;
            if let NodeKind::Text(text) = node.kind() {
                if text.chars().all(is_css_space) {
                    continue;
                }
                let text_metrics = self.measure(text, container_style);
                let line_height = text_metrics
                    .line_height
                    .max(text_metrics.ascent + text_metrics.descent)
                    .max(container_style.font_size.max(0.0));
                let (base_main, estimated_cross) = if row {
                    (text_metrics.width, line_height)
                } else {
                    (line_height, text_metrics.width)
                };
                out.push(FlexItem {
                    source: ItemSource::Text {
                        owner: parent_element,
                        text: text.clone(),
                    },
                    dom_order,
                    style: container_style.clone(),
                    base_main: finite_extent(base_main),
                    final_main: finite_extent(base_main),
                    grow: 0.0,
                    shrink: 1.0,
                    order: 0,
                    align_self: AlignSelf::Auto,
                    main_edges: 0.0,
                    cross_edges: 0.0,
                    estimated_cross: finite_nonneg(estimated_cross),
                });
                dom_order += 1;
                continue;
            }
            if !node.kind().is_element() {
                continue;
            }
            let style = self.element_style(child)?;
            if style.display == Display::None {
                continue;
            }
            if matches!(style.position, Position::Absolute | Position::Fixed) {
                self.pending_out_of_flow.push(child);
                continue;
            }
            let edges = self.resolve_edges(&style, content.rect.width);
            let main_edges = if row {
                edges.horizontal_outer()
            } else {
                edges.vertical_outer()
            };
            let cross_edges = if row {
                edges.vertical_outer()
            } else {
                edges.horizontal_outer()
            };
            let replaced = self.is_replaced(&style, child)?;
            let base_main = match style.flex_basis {
                FlexBasis::Px(value) => finite_extent(value),
                FlexBasis::Percent(percent) => finite_extent(if row {
                    content.rect.width * percent / 100.0
                } else {
                    content.definite_height.unwrap_or(0.0) * percent / 100.0
                }),
                FlexBasis::Content => {
                    if row {
                        self.intrinsic_width(child, content.rect.width, depth + 1)?
                    } else {
                        self.intrinsic_height(child, content.rect.width, depth + 1)?
                    }
                }
                FlexBasis::Auto => {
                    if row {
                        if let Some(width) = resolve_size_width(style.width, content.rect.width) {
                            finite_extent(width)
                        } else {
                            self.intrinsic_width(child, content.rect.width, depth + 1)?
                        }
                    } else if let Some(height) =
                        resolve_size_height(style.height, content.definite_height)
                    {
                        finite_extent(height)
                    } else if replaced
                        && style.width == Size::Auto
                        && resolve_align(style.align_self, container_style.align_items)
                            == AlignItems::Stretch
                    {
                        // The width will be stretched; keep the aspect ratio.
                        let width = (content.rect.width - cross_edges).max(0.0);
                        self.replaced_size(child, &style, content.rect.width, Some(width), None)
                            .1
                    } else {
                        self.intrinsic_height(child, content.rect.width, depth + 1)?
                    }
                }
            };
            let estimated_cross = if row {
                if let Some(height) = resolve_size_height(style.height, content.definite_height) {
                    finite_nonneg(height) + cross_edges
                } else if replaced {
                    self.replaced_size(child, &style, content.rect.width, Some(base_main), None)
                        .1
                        + cross_edges
                } else {
                    let width_basis = if base_main > EPSILON {
                        base_main
                    } else {
                        let intrinsic =
                            self.intrinsic_width(child, content.rect.width, depth + 1)?;
                        if intrinsic > EPSILON {
                            finite_nonneg(intrinsic).min(finite_nonneg(content.rect.width))
                        } else {
                            0.0
                        }
                    };
                    finite_nonneg(self.intrinsic_height(child, width_basis, depth + 1)?)
                        + cross_edges
                }
            } else if let Some(width) = resolve_size_width(style.width, content.rect.width) {
                finite_nonneg(width) + cross_edges
            } else if replaced {
                self.replaced_size(child, &style, content.rect.width, None, Some(base_main))
                    .0
                    + cross_edges
            } else {
                finite_nonneg(self.intrinsic_width(child, content.rect.width, depth + 1)?)
                    + cross_edges
            };
            out.push(FlexItem {
                source: ItemSource::Element(child),
                dom_order,
                base_main: finite_extent(base_main),
                final_main: finite_extent(base_main),
                grow: style.flex_grow.max(0.0),
                shrink: style.flex_shrink.max(0.0),
                order: style.order,
                align_self: style.align_self,
                style: style.clone(),
                main_edges,
                cross_edges,
                estimated_cross: finite_nonneg(estimated_cross),
            });
            dom_order += 1;
        }
        Ok(out)
    }

    fn layout_grid_children(
        &mut self,
        parent: LayoutBoxId,
        parent_element: NodeId,
        style: &ComputedStyle,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("grid layout depth"));
        }
        let children: Vec<NodeId> = self.document.node(parent_element)?.children().to_vec();
        let mut elements: Vec<(ItemSource, ComputedStyle)> = Vec::new();
        for child in children {
            let node = self.document.node(child)?;
            if let NodeKind::Text(text) = node.kind() {
                if text.chars().all(is_css_space) {
                    continue;
                }
                elements.push((
                    ItemSource::Text {
                        owner: parent_element,
                        text: text.clone(),
                    },
                    style.clone(),
                ));
                continue;
            }
            if !node.kind().is_element() {
                continue;
            }
            let child_style = self.element_style(child)?;
            if child_style.display == Display::None {
                continue;
            }
            if matches!(child_style.position, Position::Absolute | Position::Fixed) {
                self.pending_out_of_flow.push(child);
                continue;
            }
            elements.push((ItemSource::Element(child), child_style));
        }
        if elements.is_empty() {
            return Ok(0.0);
        }

        let template_columns = match &style.grid_template_columns {
            GridTemplate::None => Vec::new(),
            GridTemplate::Tracks(tracks) => tracks.clone(),
        };
        let template_rows = match &style.grid_template_rows {
            GridTemplate::None => Vec::new(),
            GridTemplate::Tracks(tracks) => tracks.clone(),
        };
        let column_flow = matches!(
            style.grid_auto_flow,
            GridAutoFlow::Column | GridAutoFlow::ColumnDense
        );
        let count = elements.len();
        let (row_count, column_count) = if column_flow {
            let rows = template_rows.len().max(1);
            let cols = template_columns.len().max(count.div_ceil(rows)).max(1);
            let rows = rows.max(count.div_ceil(cols));
            (rows, cols)
        } else {
            let cols = template_columns.len().max(1);
            let rows = count.div_ceil(cols).max(template_rows.len()).max(1);
            (rows, cols)
        };

        let mut items = Vec::with_capacity(count);
        for (index, (source, child_style)) in elements.into_iter().enumerate() {
            let (row, column) = if column_flow {
                (index % row_count, index / row_count)
            } else {
                (index / column_count, index % column_count)
            };
            items.push(GridItem {
                source,
                style: child_style,
                row,
                column,
            });
        }

        let column_gap = resolve_padding_value(style.column_gap, content.rect.width);
        let row_gap = resolve_padding_value(style.row_gap, content.definite_height.unwrap_or(0.0));

        let mut intrinsic_columns = vec![0.0_f32; column_count];
        for item in &items {
            let (intrinsic, edges) = match &item.source {
                ItemSource::Text { text, .. } => (
                    self.measure(text, &item.style).width,
                    ResolvedEdges {
                        margin: Edges::default(),
                        border: Edges::default(),
                        padding: Edges::default(),
                    },
                ),
                ItemSource::Element(element) => (
                    self.intrinsic_width(*element, content.rect.width, depth + 1)?,
                    self.resolve_edges(&item.style, content.rect.width),
                ),
            };
            let outer = intrinsic + edges.horizontal_outer();
            if item.column < column_count {
                intrinsic_columns[item.column] =
                    intrinsic_columns[item.column].max(finite_nonneg(outer));
            }
        }
        let columns = resolve_grid_tracks(
            &template_columns,
            column_count,
            &intrinsic_columns,
            content.rect.width,
            column_gap,
        );

        let mut intrinsic_rows = vec![0.0_f32; row_count];
        for item in &items {
            let column_width = columns.get(item.column).copied().unwrap_or(0.0);
            let (inner_height, edges) = match &item.source {
                ItemSource::Text { text, .. } => {
                    let metrics = self.measure(text, &item.style);
                    let line_height = metrics
                        .line_height
                        .max(metrics.ascent + metrics.descent)
                        .max(item.style.font_size.max(0.0));
                    let lines = if column_width > EPSILON {
                        (metrics.width / column_width).ceil().max(1.0)
                    } else {
                        1.0
                    };
                    (
                        finite_nonneg(lines * line_height),
                        ResolvedEdges {
                            margin: Edges::default(),
                            border: Edges::default(),
                            padding: Edges::default(),
                        },
                    )
                }
                ItemSource::Element(element) => {
                    let edges = self.resolve_edges(&item.style, column_width);
                    let content_width = if item.style.width == Size::Auto {
                        (column_width - edges.horizontal_outer()).max(0.0)
                    } else if let Some(width) = resolve_size_width(item.style.width, column_width) {
                        finite_extent(width)
                    } else {
                        self.intrinsic_width(*element, column_width, depth + 1)?
                    };
                    let replaced = self.is_replaced(&item.style, *element)?;
                    let inner_height = if let Some(height) =
                        resolve_size_height(item.style.height, content.definite_height)
                    {
                        finite_nonneg(height)
                    } else if replaced {
                        let width = self
                            .intrinsic_width(*element, column_width, depth + 1)?
                            .min(content_width);
                        self.replaced_size(*element, &item.style, column_width, Some(width), None)
                            .1
                    } else {
                        finite_nonneg(self.intrinsic_height(*element, content_width, depth + 1)?)
                    };
                    (inner_height, edges)
                }
            };
            let outer = inner_height + edges.vertical_outer();
            if item.row < row_count {
                intrinsic_rows[item.row] = intrinsic_rows[item.row].max(finite_nonneg(outer));
            }
        }
        let rows = resolve_grid_rows(
            &template_rows,
            row_count,
            &intrinsic_rows,
            content.definite_height,
            row_gap,
        );

        let mut row_y = content.rect.y;
        for (row_index, &row_height) in rows.iter().enumerate() {
            let mut column_x = content.rect.x;
            for (column_index, &column_width) in columns.iter().enumerate() {
                if let Some(item) = items
                    .iter()
                    .find(|item| item.row == row_index && item.column == column_index)
                {
                    let anonymous_text = item.source.is_anonymous_text();
                    let edges = if anonymous_text {
                        ResolvedEdges {
                            margin: Edges::default(),
                            border: Edges::default(),
                            padding: Edges::default(),
                        }
                    } else {
                        self.resolve_edges(&item.style, column_width)
                    };
                    let align = if anonymous_text {
                        resolve_align(AlignSelf::Auto, style.align_items)
                    } else {
                        resolve_align(item.style.align_self, style.align_items)
                    };
                    let replaced = match &item.source {
                        ItemSource::Element(element) => self.is_replaced(&item.style, *element)?,
                        ItemSource::Text { .. } => false,
                    };
                    // There is no justify-items support yet, so grid items with
                    // an automatic width always stretch to their column. Images
                    // keep their own size.
                    let stretch_horizontal =
                        anonymous_text || (item.style.width == Size::Auto && !replaced);
                    let available_width = (column_width - edges.horizontal_outer()).max(0.0);
                    let forced_width = if anonymous_text {
                        if stretch_horizontal {
                            Some(available_width)
                        } else {
                            let metrics = match &item.source {
                                ItemSource::Text { text, .. } => {
                                    self.measure(text, &item.style).width
                                }
                                ItemSource::Element(_) => 0.0,
                            };
                            Some(metrics.min(available_width))
                        }
                    } else if item.style.width == Size::Auto {
                        if stretch_horizontal {
                            Some(available_width)
                        } else {
                            let ItemSource::Element(element) = &item.source else {
                                return Err(LayoutError::InvalidGeometry);
                            };
                            Some(
                                self.intrinsic_width(*element, column_width, depth + 1)?
                                    .min(available_width),
                            )
                        }
                    } else {
                        None
                    };
                    let stretch_vertical = align == AlignItems::Stretch
                        && (anonymous_text || (item.style.height == Size::Auto && !replaced));
                    let forced_height = if stretch_vertical {
                        Some((row_height - edges.vertical_outer()).max(0.0))
                    } else {
                        None
                    };
                    let area = Rect::new(column_x, row_y, column_width, row_height);
                    let child = match &item.source {
                        ItemSource::Text { owner, text } => {
                            let width = forced_width.unwrap_or(0.0);
                            let child = self.layout_anonymous_text(
                                *owner,
                                text,
                                width,
                                &item.style,
                                depth + 1,
                            )?;
                            if let Some(height) = forced_height {
                                let child_box = self.box_mut(child)?;
                                child_box.rect.height = finite_extent(height);
                                child_box.content_rect.height = finite_extent(height);
                            }
                            child
                        }
                        ItemSource::Element(element) => self.layout_element(
                            *element,
                            ContainingBlock::new(area, Some(row_height)),
                            Point::default(),
                            forced_width,
                            forced_height,
                            depth + 1,
                        )?,
                    };
                    let child_box = self.box_ref(child)?;
                    let outer_height = child_box.outer_height();
                    let cross_offset = match align {
                        AlignItems::FlexEnd | AlignItems::End => {
                            (row_height - outer_height).max(0.0)
                        }
                        AlignItems::Center => ((row_height - outer_height) / 2.0).max(0.0),
                        _ => 0.0,
                    };
                    self.translate_box(child, column_x, row_y + cross_offset)?;
                    self.box_mut(parent)?.children.push(child);
                }
                column_x += column_width + column_gap;
            }
            row_y += row_height + row_gap;
        }
        let consumed = rows.iter().sum::<f32>() + row_gap * row_count.saturating_sub(1) as f32;
        Ok(finite_nonneg(consumed))
    }

    fn process_out_of_flow(&mut self, roots: &mut Vec<LayoutBoxId>) -> Result<(), LayoutError> {
        let mut index = 0;
        while index < self.pending_out_of_flow.len() {
            if index > self.limits.max_boxes {
                return Err(LayoutError::LimitExceeded("out-of-flow queue"));
            }
            let element = self.pending_out_of_flow[index];
            index += 1;
            let style = self.element_style(element)?;
            if style.display == Display::None {
                continue;
            }
            let fixed = style.position == Position::Fixed;
            let mut containing_block = self.viewport.rect();
            let mut parent_box = None;
            if !fixed {
                if let Ok(ancestors) = self.document.ancestors(element) {
                    for ancestor in ancestors {
                        if ancestor == element {
                            continue;
                        }
                        let Ok(ancestor_style) = self.element_style(ancestor) else {
                            continue;
                        };
                        if ancestor_style.position != Position::Static {
                            if let Some(box_id) = self.node_boxes.get(&ancestor).copied() {
                                if let Ok(box_) = self.box_ref(box_id) {
                                    containing_block = box_.padding_box();
                                    parent_box = Some(box_id);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            let edges = self.resolve_edges(&style, containing_block.width);
            let left = resolve_inset(style.left, Some(containing_block.width));
            let right = resolve_inset(style.right, Some(containing_block.width));
            let top = resolve_inset(style.top, Some(containing_block.height));
            let bottom = resolve_inset(style.bottom, Some(containing_block.height));

            let forced_width = if style.width == Size::Auto {
                if let (Some(left), Some(right)) = (left, right) {
                    Some(
                        (containing_block.width - left - right - edges.horizontal_outer()).max(0.0),
                    )
                } else {
                    let available = (containing_block.width
                        - left.unwrap_or(0.0)
                        - right.unwrap_or(0.0)
                        - edges.horizontal_outer())
                    .max(0.0);
                    Some(self.intrinsic_width(element, available, 0)?.min(available))
                }
            } else {
                None
            };
            let forced_height = if style.height == Size::Auto {
                if let (Some(top), Some(bottom)) = (top, bottom) {
                    Some((containing_block.height - top - bottom - edges.vertical_outer()).max(0.0))
                } else {
                    None
                }
            } else {
                None
            };

            let child = self.layout_element(
                element,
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
            let mx = if let Some(left) = left {
                containing_block.x + left
            } else if let Some(right) = right {
                containing_block.right() - right - outer_width
            } else {
                containing_block.x
            };
            let my = if let Some(top) = top {
                containing_block.y + top
            } else if let Some(bottom) = bottom {
                containing_block.bottom() - bottom - outer_height
            } else {
                containing_block.y
            };
            self.translate_box(child, mx, my)?;
            if fixed {
                roots.push(child);
            } else if let Some(parent_box) = parent_box {
                self.box_mut(parent_box)?.children.push(child);
            } else if let Some(root) = roots.first().copied() {
                self.box_mut(root)?.children.push(child);
            } else {
                roots.push(child);
            }
        }
        Ok(())
    }

    fn apply_pending_relative(&mut self) -> Result<(), LayoutError> {
        let pending: Vec<(LayoutBoxId, (f32, f32))> =
            self.relative_offsets[self.relative_applied..].to_vec();
        self.relative_applied = self.relative_offsets.len();
        // Parent boxes are allocated before their descendants, so applying in
        // creation order composes nested relative offsets correctly.
        let mut pending = pending;
        pending.sort_by_key(|(id, _)| id.0);
        for (id, (dx, dy)) in pending {
            self.translate_box(id, dx, dy)?;
        }
        Ok(())
    }

    fn relative_offset(&self, style: &ComputedStyle, containing: ContainingBlock) -> (f32, f32) {
        let left = resolve_inset(style.left, Some(containing.rect.width));
        let right = resolve_inset(style.right, Some(containing.rect.width));
        let top = resolve_inset(style.top, containing.definite_height);
        let bottom = resolve_inset(style.bottom, containing.definite_height);
        let dx = left.unwrap_or_else(|| -right.unwrap_or(0.0));
        let dy = top.unwrap_or_else(|| -bottom.unwrap_or(0.0));
        (dx, dy)
    }

    fn translate_box(&mut self, id: LayoutBoxId, dx: f32, dy: f32) -> Result<(), LayoutError> {
        if !dx.is_finite() || !dy.is_finite() {
            return Err(LayoutError::InvalidGeometry);
        }
        if dx == 0.0 && dy == 0.0 {
            return Ok(());
        }
        let mut stack = vec![id];
        let mut visited = 0_usize;
        while let Some(current) = stack.pop() {
            visited += 1;
            if visited > self.limits.max_boxes {
                return Err(LayoutError::LimitExceeded("box translation"));
            }
            let Some(box_) = self.boxes.get_mut(current.0 as usize) else {
                return Err(LayoutError::InvalidGeometry);
            };
            box_.rect.x += dx;
            box_.rect.y += dy;
            box_.content_rect.x += dx;
            box_.content_rect.y += dy;
            if box_.kind == BoxKind::Text {
                box_.baseline += dy;
            }
            stack.extend(box_.children.iter().copied());
        }
        Ok(())
    }

    fn refresh_scroll_metrics(&mut self, roots: &[LayoutBoxId]) {
        let count = self.boxes.len();
        if count == 0 {
            return;
        }
        // Post-order traversal so each box's scrollable overflow includes
        // nested descendants that extend past their immediate parent.
        let mut order = Vec::with_capacity(count);
        let mut visited = vec![false; count];
        let mut stack: Vec<(usize, bool)> =
            roots.iter().map(|root| (root.0 as usize, false)).collect();
        while let Some((index, expanded)) = stack.pop() {
            if index >= count {
                continue;
            }
            if expanded {
                order.push(index);
                continue;
            }
            if visited[index] {
                continue;
            }
            visited[index] = true;
            stack.push((index, true));
            let children: Vec<LayoutBoxId> = self
                .boxes
                .get(index)
                .map(|box_| box_.children.clone())
                .unwrap_or_default();
            for child in children.into_iter().rev() {
                stack.push((child.0 as usize, false));
            }
        }

        let mut overflow_right = vec![0.0_f32; count];
        let mut overflow_bottom = vec![0.0_f32; count];
        for &index in &order {
            let Some(box_) = self.boxes.get(index) else {
                continue;
            };
            let mut right = box_.content_rect.right().max(box_.rect.right());
            let mut bottom = box_.content_rect.bottom().max(box_.rect.bottom());
            for &child_id in &box_.children {
                let child_index = child_id.0 as usize;
                if let Some(child) = self.boxes.get(child_index) {
                    let margin_box = child.margin_box();
                    right = right.max(margin_box.right());
                    bottom = bottom.max(margin_box.bottom());
                }
                if child_index < count {
                    right = right.max(overflow_right[child_index]);
                    bottom = bottom.max(overflow_bottom[child_index]);
                }
            }
            overflow_right[index] = right;
            overflow_bottom[index] = bottom;
        }

        for index in 0..count {
            let Some(box_) = self.boxes.get(index) else {
                continue;
            };
            let right = overflow_right[index];
            let bottom = overflow_bottom[index];
            let scroll_width = finite_nonneg(right - box_.content_rect.x)
                .max(finite_nonneg(box_.content_rect.width));
            let scroll_height = finite_nonneg(bottom - box_.content_rect.y)
                .max(finite_nonneg(box_.content_rect.height));
            let (overflow_x, overflow_y) = box_
                .node
                .and_then(|node| self.styles.get(node))
                .map_or((Overflow::Visible, Overflow::Visible), |style| {
                    (style.overflow_x, style.overflow_y)
                });
            let scrollable_x = overflow_allows_scroll(overflow_x)
                && (overflow_x == Overflow::Scroll
                    || scroll_width > box_.content_rect.width + EPSILON);
            let scrollable_y = overflow_allows_scroll(overflow_y)
                && (overflow_y == Overflow::Scroll
                    || scroll_height > box_.content_rect.height + EPSILON);
            if let Some(box_) = self.boxes.get_mut(index) {
                box_.scroll_width = scroll_width;
                box_.scroll_height = scroll_height;
                box_.scrollable_x = scrollable_x;
                box_.scrollable_y = scrollable_y;
            }
        }
    }

    fn intrinsic_text_width(&self, text: &str, style: &ComputedStyle) -> f32 {
        let mut normalized = String::new();
        let mut pending_space = false;
        let mut started = false;
        for ch in text.chars() {
            if is_css_space(ch) {
                if started {
                    pending_space = true;
                }
            } else {
                if pending_space {
                    normalized.push(' ');
                    pending_space = false;
                }
                normalized.push(ch);
                started = true;
            }
        }
        self.measure(&normalized, style).width
    }

    fn collect_intrinsic_items(
        &mut self,
        element: NodeId,
        container_style: &ComputedStyle,
    ) -> Result<Vec<(ItemSource, ComputedStyle)>, LayoutError> {
        let children: Vec<NodeId> = self.document.node(element)?.children().to_vec();
        let mut items = Vec::new();
        for child in children {
            let node = self.document.node(child)?;
            match node.kind() {
                NodeKind::Text(text) => {
                    if self.intrinsic_text_width(text, container_style) > 0.0 {
                        items.push((
                            ItemSource::Text {
                                owner: element,
                                text: text.clone(),
                            },
                            container_style.clone(),
                        ));
                    }
                }
                NodeKind::Element(_) => {
                    let child_style = self.element_style(child)?;
                    if child_style.display == Display::None {
                        continue;
                    }
                    if matches!(child_style.position, Position::Absolute | Position::Fixed) {
                        continue;
                    }
                    items.push((ItemSource::Element(child), child_style));
                }
                _ => {}
            }
        }
        Ok(items)
    }

    fn intrinsic_flex_height(
        &mut self,
        element: NodeId,
        style: &ComputedStyle,
        available_width: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let items = self.collect_intrinsic_items(element, style)?;
        if items.is_empty() {
            return Ok(0.0);
        }
        let row = matches!(
            style.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
        let main_gap = if row {
            resolve_padding_value(style.column_gap, available_width)
        } else {
            resolve_padding_value(style.row_gap, 0.0)
        };
        let cross_gap = if row {
            resolve_padding_value(style.row_gap, 0.0)
        } else {
            resolve_padding_value(style.column_gap, available_width)
        };
        let mut sizes: Vec<(f32, f32)> = Vec::with_capacity(items.len());
        for (source, item_style) in &items {
            let (inner_main, inner_cross, edges) = match source {
                ItemSource::Text { text, .. } => {
                    let metrics = self.measure(text, item_style);
                    let line_height = metrics
                        .line_height
                        .max(metrics.ascent + metrics.descent)
                        .max(item_style.font_size.max(0.0));
                    (
                        self.intrinsic_text_width(text, item_style),
                        line_height,
                        ResolvedEdges {
                            margin: Edges::default(),
                            border: Edges::default(),
                            padding: Edges::default(),
                        },
                    )
                }
                ItemSource::Element(child) => {
                    let edges = self.resolve_edges(item_style, available_width);
                    let inner_width = if let Some(width) =
                        resolve_size_width(item_style.width, available_width)
                    {
                        finite_nonneg(width)
                    } else if self.is_replaced(item_style, *child)? {
                        self.replaced_size(*child, item_style, available_width, None, None)
                            .0
                    } else {
                        self.intrinsic_width(*child, available_width, depth + 1)?
                    };
                    let inner_height =
                        if let Some(height) = resolve_size_height(item_style.height, None) {
                            finite_nonneg(height)
                        } else if self.is_replaced(item_style, *child)? {
                            self.replaced_size(*child, item_style, available_width, None, None)
                                .1
                        } else {
                            self.intrinsic_height(*child, inner_width, depth + 1)?
                        };
                    (inner_width, inner_height, edges)
                }
            };
            let (outer_main, outer_cross) = if row {
                (
                    inner_main + edges.horizontal_outer(),
                    inner_cross + edges.vertical_outer(),
                )
            } else {
                (
                    inner_cross + edges.vertical_outer(),
                    inner_main + edges.horizontal_outer(),
                )
            };
            sizes.push((outer_main, outer_cross));
        }
        if !row {
            let total: f32 = sizes.iter().map(|(main, _)| *main).sum();
            return Ok(finite_nonneg(
                total + main_gap * sizes.len().saturating_sub(1) as f32,
            ));
        }
        if style.flex_wrap == FlexWrap::NoWrap {
            return Ok(finite_nonneg(
                sizes
                    .iter()
                    .map(|(_, cross)| *cross)
                    .fold(0.0_f32, f32::max),
            ));
        }
        let available = finite_nonneg(available_width);
        let mut line_heights: Vec<f32> = Vec::new();
        let mut current_height = 0.0_f32;
        let mut used = 0.0_f32;
        let mut has_item = false;
        for (outer_main, outer_cross) in sizes {
            if has_item && used + main_gap + outer_main > available + EPSILON {
                line_heights.push(current_height);
                used = 0.0;
                current_height = 0.0;
            }
            used += if has_item {
                main_gap + outer_main
            } else {
                outer_main
            };
            current_height = current_height.max(outer_cross);
            has_item = true;
        }
        if has_item {
            line_heights.push(current_height);
        }
        let total: f32 = line_heights.iter().sum();
        Ok(finite_nonneg(
            total + cross_gap * line_heights.len().saturating_sub(1) as f32,
        ))
    }

    fn intrinsic_grid_height(
        &mut self,
        element: NodeId,
        style: &ComputedStyle,
        available_width: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let items = self.collect_intrinsic_items(element, style)?;
        if items.is_empty() {
            return Ok(0.0);
        }
        let template_columns = match &style.grid_template_columns {
            GridTemplate::None => Vec::new(),
            GridTemplate::Tracks(tracks) => tracks.clone(),
        };
        let template_rows = match &style.grid_template_rows {
            GridTemplate::None => Vec::new(),
            GridTemplate::Tracks(tracks) => tracks.clone(),
        };
        let column_flow = matches!(
            style.grid_auto_flow,
            GridAutoFlow::Column | GridAutoFlow::ColumnDense
        );
        let count = items.len();
        let (row_count, column_count) = if column_flow {
            let rows = template_rows.len().max(1);
            let cols = template_columns.len().max(count.div_ceil(rows)).max(1);
            let rows = rows.max(count.div_ceil(cols));
            (rows, cols)
        } else {
            let cols = template_columns.len().max(1);
            let rows = count.div_ceil(cols).max(template_rows.len()).max(1);
            (rows, cols)
        };
        let column_gap = resolve_padding_value(style.column_gap, available_width);
        let row_gap = resolve_padding_value(style.row_gap, 0.0);
        let mut intrinsic_columns = vec![0.0_f32; column_count];
        for (index, (source, item_style)) in items.iter().enumerate() {
            let (_, column) = if column_flow {
                (index % row_count, index / row_count)
            } else {
                (index / column_count, index % column_count)
            };
            let (intrinsic, edges) = match source {
                ItemSource::Text { text, .. } => (
                    self.intrinsic_text_width(text, item_style),
                    ResolvedEdges {
                        margin: Edges::default(),
                        border: Edges::default(),
                        padding: Edges::default(),
                    },
                ),
                ItemSource::Element(child) => (
                    self.intrinsic_width(*child, available_width, depth + 1)?,
                    self.resolve_edges(item_style, available_width),
                ),
            };
            if column < column_count {
                intrinsic_columns[column] =
                    intrinsic_columns[column].max(intrinsic + edges.horizontal_outer());
            }
        }
        let columns = resolve_grid_tracks(
            &template_columns,
            column_count,
            &intrinsic_columns,
            finite_nonneg(available_width),
            column_gap,
        );
        let mut row_heights = vec![0.0_f32; row_count];
        for (index, (source, item_style)) in items.iter().enumerate() {
            let (row, column) = if column_flow {
                (index % row_count, index / row_count)
            } else {
                (index / column_count, index % column_count)
            };
            let column_width = columns.get(column).copied().unwrap_or(0.0);
            let (inner_height, edges) = match source {
                ItemSource::Text { text, .. } => {
                    let metrics = self.measure(text, item_style);
                    let line_height = metrics
                        .line_height
                        .max(metrics.ascent + metrics.descent)
                        .max(item_style.font_size.max(0.0));
                    let text_width = self.intrinsic_text_width(text, item_style);
                    let lines = if column_width > EPSILON {
                        (text_width / column_width).ceil().max(1.0)
                    } else {
                        1.0
                    };
                    (
                        finite_nonneg(lines * line_height),
                        ResolvedEdges {
                            margin: Edges::default(),
                            border: Edges::default(),
                            padding: Edges::default(),
                        },
                    )
                }
                ItemSource::Element(child) => {
                    let edges = self.resolve_edges(item_style, column_width);
                    let content_width = if item_style.width == Size::Auto {
                        (column_width - edges.horizontal_outer()).max(0.0)
                    } else if let Some(width) = resolve_size_width(item_style.width, column_width) {
                        finite_extent(width)
                    } else {
                        self.intrinsic_width(*child, column_width, depth + 1)?
                    };
                    let inner_height =
                        if let Some(height) = resolve_size_height(item_style.height, None) {
                            finite_extent(height)
                        } else if self.is_replaced(item_style, *child)? {
                            self.replaced_size(*child, item_style, column_width, None, None)
                                .1
                        } else {
                            self.intrinsic_height(*child, content_width, depth + 1)?
                        };
                    (inner_height, edges)
                }
            };
            if row < row_count {
                row_heights[row] =
                    row_heights[row].max(finite_nonneg(inner_height + edges.vertical_outer()));
            }
        }
        let total: f32 = row_heights.iter().sum();
        Ok(finite_nonneg(
            total + row_gap * row_count.saturating_sub(1) as f32,
        ))
    }

    fn intrinsic_width(
        &mut self,
        element: NodeId,
        available: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("intrinsic width depth"));
        }
        let style = self.element_style(element)?;
        if style.display == Display::None {
            return Ok(0.0);
        }
        let is_table = matches!(style.display, Display::Table | Display::InlineTable);
        if let Some(width) = self
            .specified_width(element, &style, available)?
            .filter(|_| !is_table)
        {
            return Ok(limit_width(width, &style, available));
        }
        if self.is_replaced(&style, element)? {
            return Ok(self.replaced_size(element, &style, available, None, None).0);
        }
        let widths = self.content_widths(element, depth)?;
        Ok(limit_width(widths.max, &style, available))
    }

    /// The `width` property as a content width. Like in other browsers, it
    /// includes padding and border for `<table>`.
    fn specified_width(
        &self,
        element: NodeId,
        style: &ComputedStyle,
        basis: f32,
    ) -> Result<Option<f32>, LayoutError> {
        let Some(width) = resolve_size_width(style.width, basis) else {
            return Ok(None);
        };
        let border_box = matches!(style.display, Display::Table | Display::InlineTable)
            && self.tag_name(element)? == "table";
        Ok(Some(if border_box {
            let edges = self.resolve_edges(style, basis);
            finite_nonneg(width - edges.border.horizontal() - edges.padding.horizontal())
        } else {
            width
        }))
    }

    /// The height of a table, found by laying it out and discarding the result.
    fn measured_height(
        &mut self,
        element: NodeId,
        style: &ComputedStyle,
        available_width: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let key = (element, available_width.to_bits());
        if let Some(height) = self.measured_heights.get(&key) {
            return Ok(*height);
        }
        let box_count = self.boxes.len();
        let out_of_flow_count = self.pending_out_of_flow.len();
        let relative_count = self.relative_offsets.len();
        let id = self.layout_element(
            element,
            ContainingBlock::new(Rect::new(0.0, 0.0, available_width, 0.0), None),
            Point::default(),
            None,
            None,
            depth + 1,
        )?;
        let edges = self.resolve_edges(style, available_width);
        let height = finite_nonneg(
            self.box_ref(id)?.rect.height - edges.border.vertical() - edges.padding.vertical(),
        );
        for discarded in self.boxes.drain(box_count..) {
            if let Some(node) = discarded.node
                && self
                    .node_boxes
                    .get(&node)
                    .is_some_and(|id| id.0 as usize >= box_count)
            {
                self.node_boxes.remove(&node);
            }
        }
        self.pending_out_of_flow.truncate(out_of_flow_count);
        self.relative_offsets.truncate(relative_count);
        self.measured_heights.insert(key, height);
        Ok(height)
    }

    fn intrinsic_height(
        &mut self,
        element: NodeId,
        available_width: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("intrinsic height depth"));
        }
        let style = self.element_style(element)?;
        if style.display == Display::None {
            return Ok(0.0);
        }
        if let Some(height) = resolve_size_height(style.height, None) {
            return Ok(finite_extent(height));
        }
        if self.is_replaced(&style, element)? {
            return Ok(self
                .replaced_size(element, &style, available_width, None, None)
                .1);
        }
        match style.display {
            Display::Flex | Display::InlineFlex => {
                return self.intrinsic_flex_height(element, &style, available_width, depth + 1);
            }
            Display::Grid | Display::InlineGrid => {
                return self.intrinsic_grid_height(element, &style, available_width, depth + 1);
            }
            Display::Table | Display::InlineTable => {
                return self.measured_height(element, &style, available_width, depth + 1);
            }
            _ => {}
        }
        let base_line = self
            .measure("", &style)
            .line_height
            .max(style.font_size.max(0.0));
        let children: Vec<NodeId> = self.document.node(element)?.children().to_vec();
        let (top_open, bottom_open) = self.open_edges(element, &style, available_width)?;
        let mut height = 0.0_f32;
        let mut pending_margin = 0.0_f32;
        let mut at_open_top = top_open;
        let mut inline_width = 0.0_f32;
        let mut inline_height = base_line;
        let line_width = available_width.max(1.0);
        for child in children {
            let node = self.document.node(child)?;
            match node.kind() {
                NodeKind::Text(text) => {
                    inline_width += self.intrinsic_text_width(text, &style);
                }
                NodeKind::Element(_) => {
                    let child_style = self.element_style(child)?;
                    if child_style.display == Display::None {
                        continue;
                    }
                    let edges = self.resolve_edges(&child_style, available_width);
                    if is_inline_display(child_style.display)
                        || self.is_replaced(&child_style, child)?
                    {
                        let child_width =
                            self.intrinsic_width(child, available_width, depth + 1)?;
                        let child_height =
                            self.intrinsic_height(child, available_width, depth + 1)?;
                        inline_width += child_width + edges.horizontal_outer();
                        inline_height = inline_height.max(child_height + edges.vertical_outer());
                    } else {
                        if inline_width > 0.0 {
                            let lines = (inline_width / line_width).ceil().max(1.0);
                            height += pending_margin + lines * inline_height;
                            pending_margin = 0.0;
                            at_open_top = false;
                            inline_width = 0.0;
                            inline_height = base_line;
                        }
                        let margins = self.collapsed_margins(child, available_width, depth + 1)?;
                        let gap = if at_open_top {
                            0.0
                        } else {
                            collapse_margins(pending_margin, margins.top)
                        };
                        if margins.through {
                            pending_margin = gap;
                            continue;
                        }
                        let child_height =
                            self.intrinsic_height(child, available_width, depth + 1)?;
                        height +=
                            gap + child_height + edges.border.vertical() + edges.padding.vertical();
                        pending_margin = margins.bottom;
                        at_open_top = false;
                    }
                }
                _ => {}
            }
        }
        if inline_width > 0.0 {
            let lines = (inline_width / line_width).ceil().max(1.0);
            height += pending_margin + lines * inline_height;
        } else if !bottom_open {
            height += pending_margin;
        }
        Ok(finite_nonneg(height))
    }

    fn is_replaced(&self, style: &ComputedStyle, element: NodeId) -> Result<bool, LayoutError> {
        if !is_inline_display(style.display)
            && !matches!(
                style.display,
                Display::Block | Display::InlineBlock | Display::FlowRoot | Display::ListItem
            )
        {
            return Ok(false);
        }
        Ok(matches!(self.tag_name(element)?, "img" | "svg"))
    }

    /// Content size of an image. A side that is not given follows from the other
    /// one and the aspect ratio. `width` and `height` are sizes forced by the
    /// parent or already resolved by the caller; they take precedence over the
    /// element's own style.
    fn replaced_size(
        &self,
        element: NodeId,
        style: &ComputedStyle,
        container_width: f32,
        width: Option<f32>,
        height: Option<f32>,
    ) -> (f32, f32) {
        const DEFAULT: (f32, f32) = (300.0, 150.0);
        let natural = self
            .images
            .get(&element)
            .map(|size| (size.width, size.height));
        // Without the image, its attributes still tell the shape.
        let ratio = natural
            .or_else(|| {
                Some((
                    self.number_attribute(element, "width")?,
                    self.number_attribute(element, "height")?,
                ))
            })
            .filter(|(width, height)| *width > 0.0 && *height > 0.0)
            .map(|(width, height)| width / height);
        let (natural_width, natural_height) = natural.unwrap_or(DEFAULT);

        let width = width.or_else(|| resolve_size_width(style.width, container_width));
        let height = height.or_else(|| resolve_size_height(style.height, None));
        let used_width = width.unwrap_or(match (height, ratio) {
            (Some(height), Some(ratio)) => height * ratio,
            _ => natural_width,
        });
        let used_width = limit_width(used_width, style, container_width);
        let used_height = height.unwrap_or_else(|| match ratio {
            Some(ratio) if natural.is_some() || width.is_some() => used_width / ratio,
            _ => natural_height,
        });
        (finite_nonneg(used_width), finite_nonneg(used_height))
    }

    fn number_attribute(&self, element: NodeId, name: &str) -> Option<f32> {
        self.document
            .attribute(element, name)
            .ok()
            .flatten()
            .and_then(|value| value.trim().parse().ok())
            .filter(|value: &f32| value.is_finite())
    }

    /// Whether the top and bottom margins of `element` touch those of its first
    /// and last block children, so that they collapse.
    fn open_edges(
        &self,
        element: NodeId,
        style: &ComputedStyle,
        width_basis: f32,
    ) -> Result<(bool, bool), LayoutError> {
        let in_block_flow = matches!(style.display, Display::Block | Display::ListItem)
            && !matches!(style.position, Position::Absolute | Position::Fixed)
            && style.overflow_x == Overflow::Visible
            && style.overflow_y == Overflow::Visible
            && !self.is_replaced(style, element)?;
        // The root element, and flex and grid items, keep margins inside.
        let parent_style = self
            .document
            .node(element)?
            .parent()
            .and_then(|parent| self.styles.get(parent));
        let isolated = parent_style.is_none_or(|parent| {
            matches!(
                parent.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
        });
        if !in_block_flow || isolated {
            return Ok((false, false));
        }
        let edges = self.resolve_edges(style, width_basis);
        Ok((
            edges.border.top + edges.padding.top == 0.0,
            edges.border.bottom + edges.padding.bottom == 0.0 && style.height == Size::Auto,
        ))
    }

    /// Margins are computed once per element. A percentage therefore refers to
    /// the container width of the first request, which can be an ancestor's.
    fn collapsed_margins(
        &mut self,
        element: NodeId,
        width_basis: f32,
        depth: usize,
    ) -> Result<CollapsedMargins, LayoutError> {
        if let Some(margins) = self.collapsed_margins.get(&element) {
            return Ok(*margins);
        }
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("margin collapsing depth"));
        }
        let style = self.element_style(element)?;
        let mut margins = CollapsedMargins {
            top: resolve_margin_value(style.margin_top, width_basis),
            bottom: resolve_margin_value(style.margin_bottom, width_basis),
            through: false,
        };
        let (top_open, bottom_open) = self.open_edges(element, &style, width_basis)?;
        if top_open || bottom_open {
            let mut children = Vec::new();
            self.collect_flow_children(element, false, depth + 1, &mut children)?;
            let mut only_empty_children = true;
            if top_open {
                for child in &children {
                    let FlowChild::Block(child) = *child else {
                        only_empty_children = false;
                        break;
                    };
                    let child = self.collapsed_margins(child, width_basis, depth + 1)?;
                    margins.top = collapse_margins(margins.top, child.top);
                    if !child.through {
                        only_empty_children = false;
                        break;
                    }
                }
            }
            margins.through = top_open && bottom_open && only_empty_children;
            if margins.through {
                margins.top = collapse_margins(margins.top, margins.bottom);
                margins.bottom = margins.top;
            } else if bottom_open {
                for child in children.iter().rev() {
                    let FlowChild::Block(child) = *child else {
                        break;
                    };
                    let child = self.collapsed_margins(child, width_basis, depth + 1)?;
                    margins.bottom = collapse_margins(margins.bottom, child.bottom);
                    if !child.through {
                        break;
                    }
                }
            }
        }
        self.collapsed_margins.insert(element, margins);
        Ok(margins)
    }

    /// List the in-flow children like [`Self::collect_flow_items`], leaving out
    /// whitespace and without recording out-of-flow elements.
    fn collect_flow_children(
        &self,
        parent: NodeId,
        inside_inline: bool,
        depth: usize,
        out: &mut Vec<FlowChild>,
    ) -> Result<(), LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("inline collection depth"));
        }
        for &child in self.document.node(parent)?.children() {
            let found = match self.document.node(child)?.kind() {
                NodeKind::Text(text) if !is_blank(text) => FlowChild::Inline,
                NodeKind::Element(_) => {
                    let style = self.element_style(child)?;
                    if style.display == Display::None
                        || matches!(style.position, Position::Absolute | Position::Fixed)
                    {
                        continue;
                    }
                    let replaced = self.is_replaced(&style, child)?;
                    if self.tag_name(child)? == "br" {
                        FlowChild::Inline
                    } else if style.display == Display::Contents {
                        self.collect_flow_children(child, inside_inline, depth + 1, out)?;
                        continue;
                    } else if style.display == Display::Inline && !replaced {
                        self.collect_flow_children(child, true, depth + 1, out)?;
                        continue;
                    } else if inside_inline || is_inline_display(style.display) {
                        FlowChild::Inline
                    } else {
                        FlowChild::Block(child)
                    }
                }
                _ => continue,
            };
            if found != FlowChild::Inline || out.last() != Some(&FlowChild::Inline) {
                out.push(found);
            }
        }
        Ok(())
    }

    fn resolve_edges(&self, style: &ComputedStyle, width_basis: f32) -> ResolvedEdges {
        // Cells draw the collapsed borders of their table.
        let collapsed = style.border_collapse == BorderCollapse::Collapse
            && matches!(style.display, Display::Table | Display::InlineTable);
        let mut edges = ResolvedEdges {
            margin: Edges::new(
                resolve_margin_value(style.margin_top, width_basis),
                resolve_margin_value(style.margin_right, width_basis),
                resolve_margin_value(style.margin_bottom, width_basis),
                resolve_margin_value(style.margin_left, width_basis),
            ),
            border: Edges::new(
                finite_nonneg(style.border_top_width),
                finite_nonneg(style.border_right_width),
                finite_nonneg(style.border_bottom_width),
                finite_nonneg(style.border_left_width),
            ),
            padding: Edges::new(
                resolve_padding_value(style.padding_top, width_basis),
                resolve_padding_value(style.padding_right, width_basis),
                resolve_padding_value(style.padding_bottom, width_basis),
                resolve_padding_value(style.padding_left, width_basis),
            ),
        };
        if collapsed {
            edges.border = Edges::default();
            edges.padding = Edges::default();
        }
        edges
    }
}

trait RectAxis {
    fn x_or_y(self, row: bool) -> f32;
}

impl RectAxis for Rect {
    fn x_or_y(self, row: bool) -> f32 {
        if row { self.x } else { self.y }
    }
}

fn finite_extent(value: f32) -> f32 {
    if value.is_finite() {
        sanitize_extent(value)
    } else {
        0.0
    }
}

fn finite_nonneg(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

fn resolve_size_width(size: Size, basis: f32) -> Option<f32> {
    match size {
        Size::Auto => None,
        Size::Px(value) => Some(finite_extent(value)),
        Size::Percent(percent) => {
            if percent.is_finite() {
                Some(finite_extent(basis * percent / 100.0))
            } else {
                None
            }
        }
    }
}

/// Apply `max-width` and `min-width`; the latter wins.
fn limit_width(width: f32, style: &ComputedStyle, basis: f32) -> f32 {
    let width =
        resolve_size_width(style.max_width, basis).map_or(width, |limit| width.min(limit));
    resolve_size_width(style.min_width, basis).map_or(width, |limit| width.max(limit))
}

/// White space that collapses and allows a line break, unlike `&nbsp;`.
const fn is_css_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// Whether an inline run is only the whitespace between two blocks.
fn is_blank_run(items: &[FlowItem]) -> bool {
    items
        .iter()
        .all(|item| matches!(item, FlowItem::Text { text, .. } if is_blank(text)))
}

fn is_blank(text: &str) -> bool {
    text.chars().all(is_css_space)
}

fn resolve_size_height(size: Size, basis: Option<f32>) -> Option<f32> {
    match size {
        Size::Auto => None,
        Size::Px(value) => Some(finite_extent(value)),
        Size::Percent(percent) => basis.and_then(|basis| {
            if percent.is_finite() && basis.is_finite() {
                Some(finite_extent(basis * percent / 100.0))
            } else {
                None
            }
        }),
    }
}

fn resolve_margin_value(value: MarginValue, basis: f32) -> f32 {
    match value {
        MarginValue::Auto => 0.0,
        MarginValue::Px(value) => {
            if value.is_finite() {
                value
            } else {
                0.0
            }
        }
        MarginValue::Percent(percent) => {
            if percent.is_finite() {
                basis * percent / 100.0
            } else {
                0.0
            }
        }
    }
}

fn resolve_padding_value(value: PaddingValue, basis: f32) -> f32 {
    match value {
        PaddingValue::Px(value) => finite_nonneg(value),
        PaddingValue::Percent(percent) => {
            if percent.is_finite() {
                finite_nonneg(basis * percent / 100.0)
            } else {
                0.0
            }
        }
    }
}

fn resolve_inset(value: MarginValue, basis: Option<f32>) -> Option<f32> {
    match value {
        MarginValue::Auto => None,
        MarginValue::Px(value) if value.is_finite() => Some(value),
        MarginValue::Percent(percent) if percent.is_finite() => {
            basis.map(|basis| basis * percent / 100.0)
        }
        _ => None,
    }
}

fn is_inline_display(display: Display) -> bool {
    matches!(
        display,
        Display::Inline
            | Display::InlineBlock
            | Display::InlineFlex
            | Display::InlineGrid
            | Display::InlineTable
    )
}

fn is_block_level_display(display: Display) -> bool {
    matches!(
        display,
        Display::Block
            | Display::Flex
            | Display::Grid
            | Display::FlowRoot
            | Display::ListItem
            | Display::Table
            | Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
            | Display::TableRow
            | Display::TableCell
            | Display::TableColumnGroup
            | Display::TableColumn
            | Display::TableCaption
    )
}

fn overflow_allows_scroll(overflow: Overflow) -> bool {
    matches!(
        overflow,
        Overflow::Hidden | Overflow::Scroll | Overflow::Auto
    )
}

fn collapse_margins(a: f32, b: f32) -> f32 {
    if a >= 0.0 && b >= 0.0 {
        a.max(b)
    } else if a <= 0.0 && b <= 0.0 {
        a.min(b)
    } else {
        a + b
    }
}

fn resolve_align(self_align: AlignSelf, container: AlignItems) -> AlignItems {
    match self_align {
        AlignSelf::Auto => container,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::Baseline => AlignItems::Baseline,
        AlignSelf::Start => AlignItems::Start,
        AlignSelf::End => AlignItems::End,
    }
}

fn justify_offsets(justify: JustifyContent, leftover: f32, count: usize) -> (f32, f32) {
    match justify {
        JustifyContent::FlexEnd | JustifyContent::End | JustifyContent::Right => (leftover, 0.0),
        JustifyContent::Center => (leftover / 2.0, 0.0),
        JustifyContent::SpaceBetween if count > 1 => (0.0, leftover / (count - 1) as f32),
        JustifyContent::SpaceAround if count > 0 => {
            let gap = leftover / count as f32;
            (gap / 2.0, gap)
        }
        JustifyContent::SpaceEvenly if count > 0 => {
            let gap = leftover / (count + 1) as f32;
            (gap, gap)
        }
        _ => (0.0, 0.0),
    }
}

fn resolve_grid_tracks(
    template: &[TrackSize],
    count: usize,
    intrinsic: &[f32],
    available: f32,
    gap: f32,
) -> Vec<f32> {
    let mut sizes = vec![0.0_f32; count];
    let mut fr_total = 0.0_f32;
    let mut fixed_total = 0.0_f32;
    let mut auto_indices = Vec::new();
    for (index, size) in sizes.iter_mut().enumerate().take(count) {
        let track = template.get(index).copied().unwrap_or(TrackSize::Auto);
        match track {
            TrackSize::Px(value) => {
                *size = finite_extent(value);
                fixed_total += *size;
            }
            TrackSize::Percent(percent) => {
                *size = finite_extent(available * percent / 100.0);
                fixed_total += *size;
            }
            TrackSize::Fr(value) => {
                if value > 0.0 {
                    fr_total += value;
                }
            }
            TrackSize::Auto | TrackSize::MinContent | TrackSize::MaxContent => {
                *size = finite_nonneg(intrinsic.get(index).copied().unwrap_or(0.0));
                fixed_total += *size;
                auto_indices.push(index);
            }
        }
    }
    let gaps = gap * count.saturating_sub(1) as f32;
    let remaining = (available - gaps - fixed_total).max(0.0);
    if fr_total > 0.0 {
        for (index, size) in sizes.iter_mut().enumerate().take(count) {
            if let Some(TrackSize::Fr(value)) = template.get(index).copied() {
                *size = finite_extent(remaining * value.max(0.0) / fr_total);
            }
        }
    } else if !auto_indices.is_empty() && remaining > 0.0 {
        let share = remaining / auto_indices.len() as f32;
        for index in auto_indices {
            sizes[index] += share;
        }
    }
    sizes
}

fn resolve_grid_rows(
    template: &[TrackSize],
    count: usize,
    intrinsic: &[f32],
    available: Option<f32>,
    gap: f32,
) -> Vec<f32> {
    let mut sizes = vec![0.0_f32; count];
    let mut fr_total = 0.0_f32;
    let mut fixed_total = 0.0_f32;
    let mut auto_indices = Vec::new();
    for (index, size) in sizes.iter_mut().enumerate().take(count) {
        let track = template.get(index).copied().unwrap_or(TrackSize::Auto);
        match track {
            TrackSize::Px(value) => {
                *size = finite_extent(value);
                fixed_total += *size;
            }
            TrackSize::Percent(percent) => {
                *size = available.map_or(
                    finite_nonneg(intrinsic.get(index).copied().unwrap_or(0.0)),
                    |height| finite_extent(height * percent / 100.0),
                );
                fixed_total += *size;
            }
            TrackSize::Fr(value) => {
                if value > 0.0 {
                    fr_total += value;
                }
                if available.is_none() {
                    *size = finite_nonneg(intrinsic.get(index).copied().unwrap_or(0.0));
                    fixed_total += *size;
                }
            }
            TrackSize::Auto | TrackSize::MinContent | TrackSize::MaxContent => {
                *size = finite_nonneg(intrinsic.get(index).copied().unwrap_or(0.0));
                fixed_total += *size;
                auto_indices.push(index);
            }
        }
    }
    if let Some(height) = available {
        let gaps = gap * count.saturating_sub(1) as f32;
        let remaining = (height - gaps - fixed_total).max(0.0);
        if fr_total > 0.0 {
            for (index, size) in sizes.iter_mut().enumerate().take(count) {
                if let Some(TrackSize::Fr(value)) = template.get(index).copied() {
                    if value > 0.0 {
                        *size = finite_extent(remaining * value / fr_total);
                    }
                }
            }
        } else if !auto_indices.is_empty() && remaining > 0.0 {
            let share = remaining / auto_indices.len() as f32;
            for index in auto_indices {
                sizes[index] += share;
            }
        }
    }
    sizes
}
