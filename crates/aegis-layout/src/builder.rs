mod bidi;
mod breaks;
mod controls;
mod floats;
mod inline;
mod lists;
mod out_of_flow;
mod table;
mod white_space;
mod widths;

use std::collections::HashMap;

use aegis_core::{Point, Rect};
use aegis_dom::{Document, NodeId, NodeKind};
use aegis_style::{
    AlignItems, AlignSelf, BorderCollapse, BoxSizing, Clear, ComputedStyle, ContentPart, Direction,
    Display, FlexBasis, FlexDirection, FlexWrap, Float, GridAutoFlow, GridTemplate, JustifyContent,
    MarginValue, Overflow, PaddingValue, Position, PseudoKind, Size, TextAlign, TrackSize,
    WhiteSpace,
};

use crate::ImageSizes;
use crate::error::LayoutError;
use crate::geometry::{Edges, Viewport, sanitize_extent};
use crate::limits::LayoutLimits;
use crate::text::{TextMetrics, TextShaper};
use crate::tree::{BoxKind, LayoutBox, LayoutBoxId, LayoutTree, StickyBox};

pub use bidi::text_directions;
pub use controls::SELECT_ARROW_WIDTH;
use floats::Floats;
use out_of_flow::OutOfFlow;
use white_space::{is_visible, push_text};
use widths::ContentWidths;

const EPSILON: f32 = 0.01;

#[derive(Clone, Copy, Debug)]
struct ContainingBlock {
    /// Content box of the containing block. `height` is not used for
    /// percentage resolution; `definite_height` carries that explicitly.
    rect: Rect,
    definite_height: Option<f32>,
    /// Limits of the content height for flex and grid containers.
    min_height: f32,
    max_height: Option<f32>,
    /// Whether floating boxes outside affect the content of the box, and the
    /// other way around.
    shares_floats: bool,
}

impl ContainingBlock {
    fn new(rect: Rect, definite_height: Option<f32>) -> Self {
        Self {
            rect,
            definite_height,
            min_height: 0.0,
            max_height: None,
            shares_floats: false,
        }
    }
}

/// An element, or the generated box of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    Element(NodeId),
    Pseudo { owner: NodeId, kind: PseudoKind },
}

impl Source {
    const fn node(self) -> NodeId {
        match self {
            Self::Element(node) | Self::Pseudo { owner: node, .. } => node,
        }
    }

    const fn pseudo(self) -> Option<PseudoKind> {
        match self {
            Self::Element(_) => None,
            Self::Pseudo { kind, .. } => Some(kind),
        }
    }
}

#[derive(Clone, Debug)]
enum FlowItem {
    Text {
        source: Source,
        text: String,
        white_space: WhiteSpace,
    },
    Atomic {
        source: Source,
    },
    Break,
    /// A place where a line can end.
    WordBreak,
    /// Continue below floating boxes, after a [`Self::Break`].
    Clear(Clear),
    /// A box that the lines after it flow around.
    Float {
        source: Source,
    },
    Element {
        source: Source,
    },
    /// An element with `position: absolute` or `fixed`.
    OutOfFlow {
        source: Source,
    },
    /// Start of an inline element. `has_edges` tells whether it takes up space
    /// without any content.
    InlineStart {
        source: Source,
        has_edges: bool,
    },
    InlineEnd {
        has_edges: bool,
    },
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

    fn left_outer(self) -> f32 {
        self.margin.left + self.border.left + self.padding.left
    }

    fn right_outer(self) -> f32 {
        self.margin.right + self.border.right + self.padding.right
    }

    fn vertical_outer(self) -> f32 {
        self.margin.vertical() + self.border.vertical() + self.padding.vertical()
    }
}

#[derive(Clone, Debug)]
enum ItemSource {
    Element(NodeId),
    Pseudo {
        owner: NodeId,
        kind: PseudoKind,
    },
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

    const fn from_source(source: Source) -> Self {
        match source {
            Source::Element(node) => Self::Element(node),
            Source::Pseudo { owner, kind } => Self::Pseudo { owner, kind },
        }
    }

    /// The element or pseudo-element behind this item. `None` for bare text.
    fn as_source(&self) -> Option<Source> {
        match self {
            Self::Element(node) => Some(Source::Element(*node)),
            Self::Pseudo { owner, kind } => Some(Source::Pseudo {
                owner: *owner,
                kind: *kind,
            }),
            Self::Text { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
struct FlexItem {
    source: ItemSource,
    /// DOM order used as a stable tiebreaker after `order`.
    dom_order: usize,
    style: ComputedStyle,
    /// Size along the main axis before it grows, shrinks, or is limited.
    base_main: f32,
    min_main: f32,
    max_main: f32,
    final_main: f32,
    grow: f32,
    shrink: f32,
    order: i32,
    align_self: AlignSelf,
    main_edges: f32,
    cross_edges: f32,
    estimated_cross: f32,
}

impl FlexItem {
    /// Size within its limits, before growing or shrinking.
    fn hypothetical_main(&self) -> f32 {
        self.limit_main(self.base_main)
    }

    fn hypothetical_outer(&self) -> f32 {
        self.hypothetical_main() + self.main_edges
    }

    fn limit_main(&self, main: f32) -> f32 {
        finite_extent(main.min(self.max_main).max(self.min_main))
    }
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
    Float,
    Block(Source),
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
    collapsed_margins: HashMap<Source, CollapsedMargins>,
    content_widths: HashMap<NodeId, ContentWidths>,
    /// Content heights, by the width of the container and a forced width.
    measured_heights: HashMap<(Source, u32, Option<u32>), f32>,
    /// Number of boxes that were only created to measure them.
    measured_boxes: usize,
    /// Numbers of list items.
    ordinals: HashMap<NodeId, i32>,
    /// Floating boxes that affect the content being laid out.
    floats: Floats,
    /// Styles whose widths depended on the content, with the widths in pixels.
    sized_styles: HashMap<NodeId, ComputedStyle>,
    /// Elements outside the flow, in the order of the document.
    pending_out_of_flow: Vec<OutOfFlow>,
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
            measured_boxes: 0,
            ordinals: HashMap::new(),
            floats: Floats::default(),
            sized_styles: HashMap::new(),
            pending_out_of_flow: Vec::new(),
            relative_offsets: Vec::new(),
            relative_applied: 0,
            text_fragments: 0,
            inline_items: 0,
        }
    }

    pub(crate) fn build(mut self) -> Result<LayoutTree, LayoutError> {
        self.resolve_content_sizes()?;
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
            rtl: false,
            baseline: 0.0,
            floating: false,
            scroll_width: 0.0,
            scroll_height: 0.0,
            scrollable_x: false,
            scrollable_y: false,
            border_sources: None,
            pseudo: None,
            sticky: None,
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
        self.sized_styles
            .get(&node)
            .or_else(|| self.styles.get(node))
            .cloned()
            .ok_or(LayoutError::MissingStyle(node))
    }

    /// The style of an element or of one of its pseudo-elements.
    fn style_of(&self, source: Source) -> Result<ComputedStyle, LayoutError> {
        match source {
            Source::Element(node) => self.element_style(node),
            Source::Pseudo { owner, kind } => self
                .styles
                .pseudo_style(owner, kind)
                .cloned()
                .ok_or(LayoutError::MissingStyle(owner)),
        }
    }

    /// The style of a pseudo-element, if the element has that box.
    fn pseudo_style_of(&self, owner: NodeId, kind: PseudoKind) -> Option<ComputedStyle> {
        self.styles.pseudo_style(owner, kind).cloned()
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
            content_ascent: finite_nonneg(metrics.content_ascent),
            content_descent: finite_nonneg(metrics.content_descent),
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
        self.layout_subject(
            Source::Element(element),
            containing,
            margin_origin,
            forced_content_width,
            forced_content_height,
            depth,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_subject(
        &mut self,
        source: Source,
        containing: ContainingBlock,
        margin_origin: Point,
        forced_content_width: Option<f32>,
        forced_content_height: Option<f32>,
        depth: usize,
    ) -> Result<LayoutBoxId, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("layout depth"));
        }
        let style = self.style_of(source)?;
        if style.display == Display::None {
            let id = self.alloc_box(BoxKind::Block, Some(source.node()))?;
            self.box_mut(id)?.pseudo = source.pseudo();
            if let Source::Element(node) = source {
                self.node_boxes.entry(node).or_insert(id);
            }
            return Ok(id);
        }
        let replaced = self.is_replaced_source(&style, source)?;
        let edges = resolve_edges(&style, containing.rect.width);
        let mut margin = edges.margin;

        let own_height = forced_content_height.or_else(|| {
            content_height(
                &style,
                &style.height,
                containing.definite_height,
                containing.rect.width,
            )
        });
        let replaced_size = replaced.then(|| {
            self.replaced_size(
                source.node(),
                &style,
                containing.rect.width,
                forced_content_width,
                own_height,
            )
        });
        let table = if source.pseudo().is_none()
            && !replaced
            && matches!(style.display, Display::Table | Display::InlineTable)
        {
            Some(self.build_table(source.node(), &style)?)
        } else {
            None
        };
        let shape = Shape::of(&style, containing.rect.width).filter(|_| !replaced);
        let width_from_height = match (shape, own_height) {
            (Some(shape), Some(height))
                if forced_content_width.is_none() && style.width == Size::Auto =>
            {
                Some(self.shaped_width_source(
                    source,
                    &style,
                    shape,
                    height,
                    containing.definite_height,
                    containing.rect.width,
                    depth + 1,
                )?)
            }
            _ => None,
        };
        let unlimited_width = if let Some((width, _)) = replaced_size {
            finite_extent(width)
        } else if table.is_some() {
            // Whether the table is narrower than this decides on its alignment.
            (containing.rect.width - edges.horizontal_outer()).max(0.0)
        } else if let Some(width) = forced_content_width {
            finite_extent(width)
        } else if let Some(width) = content_width(&style, &style.width, containing.rect.width) {
            finite_extent(width)
        } else if let Some(width) = width_from_height {
            finite_extent(width)
        } else if source.pseudo().is_none()
            && self.is_button(source.node())?
            && !matches!(style.position, Position::Absolute | Position::Fixed)
        {
            // Unlike other blocks, it is only as wide as its label.
            let space = containing.rect.width - edges.horizontal_outer();
            let width = self.intrinsic_width(source.node(), containing.rect.width, depth + 1)?;
            finite_extent(width.min(space))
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
            let width = forced_content_width
                .or_else(|| content_width(&style, &style.width, containing.rect.width));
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
        let fills_container = !replaced
            && style.width == Size::Auto
            && width_from_height.is_none()
            && content_width >= unlimited_width;
        let mut shift = 0.0;
        if forced_content_width.is_none()
            && !fills_container
            && is_block_level_display(style.display)
            && !matches!(style.position, Position::Absolute | Position::Fixed)
        {
            let auto_left = matches!(style.margin_left, MarginValue::Auto);
            let auto_right = matches!(style.margin_right, MarginValue::Auto);
            let auto_count = usize::from(auto_left) + usize::from(auto_right);
            let fixed = if auto_left { 0.0 } else { margin.left }
                + if auto_right { 0.0 } else { margin.right };
            let free = containing.rect.width
                - content_width
                - edges.border.horizontal()
                - edges.padding.horizontal()
                - fixed;
            let available = free.max(0.0);
            let parent_style = self.block_container_style(source.node(), &style)?;
            if auto_count == 0 || free < 0.0 {
                shift = match parent_style.map(|parent| (parent.text_align, parent.direction)) {
                    Some((TextAlign::LegacyLeft, _)) => 0.0,
                    Some((TextAlign::LegacyCenter, _)) => available / 2.0,
                    Some((TextAlign::LegacyRight, _)) => available,
                    // A block that is too wide sticks out on the left.
                    Some((_, Direction::Rtl)) => free,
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

        let kind = if source.pseudo().is_none()
            && self.control_kind(source.node()).is_some()
            && replaced
        {
            BoxKind::Control
        } else if replaced {
            BoxKind::Replaced
        } else if table.is_some() {
            BoxKind::Table
        } else {
            // A generated box with a flex or grid display lays its text out
            // like a block.
            match style.display {
                Display::Flex | Display::InlineFlex if source.pseudo().is_none() => BoxKind::Flex,
                Display::Grid | Display::InlineGrid if source.pseudo().is_none() => BoxKind::Grid,
                Display::InlineBlock => BoxKind::InlineBlock,
                _ => BoxKind::Block,
            }
        };
        let id = self.alloc_box(kind, Some(source.node()))?;
        self.box_mut(id)?.pseudo = source.pseudo();
        if let Source::Element(node) = source {
            self.node_boxes.entry(node).or_insert(id);
        }

        let [min_height, max_height] = [&style.min_height, &style.max_height].map(|limit| {
            content_height(
                &style,
                limit,
                containing.definite_height,
                containing.rect.width,
            )
        });
        let min_height = min_height.unwrap_or(0.0);
        let limit = |height: f32| {
            max_height
                .map_or(height, |max_height| height.min(max_height))
                .max(min_height)
        };
        let height_from_width = shape
            .filter(|_| own_height.is_none())
            .map(|shape| shape.height(content_width));
        let mut specified_height = own_height
            .or(height_from_width)
            .map(|height| finite_extent(limit(height)));
        let child_content = ContainingBlock {
            rect: Rect::new(content_x, content_y, content_width, 0.0),
            definite_height: match kind {
                BoxKind::Table if min_height > 0.0 => Some(specified_height.unwrap_or(min_height)),
                _ => specified_height,
            },
            min_height,
            max_height,
            shares_floats: false,
        };

        let outer_floats = (!containing.shares_floats).then(|| std::mem::take(&mut self.floats));
        let first_left_out = self.pending_out_of_flow.len();
        let layout_height = match kind {
            BoxKind::Replaced | BoxKind::Control => {
                replaced_size.map_or(0.0, |(_, height)| finite_extent(height))
            }
            BoxKind::Flex => {
                self.layout_flex_children(id, source.node(), &style, child_content, depth + 1)?
            }
            BoxKind::Grid => {
                self.layout_grid_children(id, source.node(), &style, child_content, depth + 1)?
            }
            _ => match &table {
                Some(table) => {
                    // The specified height is a minimum.
                    specified_height = None;
                    self.layout_table(id, table, &style, child_content, depth + 1)?
                }
                None => self.layout_block_children(id, source, &style, child_content, depth + 1)?,
            },
        };
        self.finish_subject(
            source,
            &style,
            containing,
            &edges,
            margin,
            min_height,
            max_height,
            &table,
            id,
            kind,
            replaced,
            content_width,
            border_x,
            border_y,
            content_x,
            content_y,
            first_left_out,
            height_from_width,
            specified_height,
            outer_floats,
            layout_height,
            depth,
        )
    }

    /// Finish a box once its children are laid out: settle its height,
    /// write its place, and record the offsets that painting applies to it.
    /// Split from [`Self::layout_subject`] so that the recursive calls there
    /// carry a smaller stack frame.
    #[allow(clippy::too_many_arguments)]
    fn finish_subject(
        &mut self,
        source: Source,
        style: &ComputedStyle,
        containing: ContainingBlock,
        edges: &ResolvedEdges,
        margin: Edges<f32>,
        min_height: f32,
        max_height: Option<f32>,
        table: &Option<table::Table>,
        id: LayoutBoxId,
        kind: BoxKind,
        replaced: bool,
        content_width: f32,
        border_x: f32,
        border_y: f32,
        content_x: f32,
        content_y: f32,
        first_left_out: usize,
        height_from_width: Option<f32>,
        mut specified_height: Option<f32>,
        outer_floats: Option<Floats>,
        mut layout_height: f32,
        depth: usize,
    ) -> Result<LayoutBoxId, LayoutError> {
        let limit = |height: f32| {
            max_height
                .map_or(height, |max_height| height.min(max_height))
                .max(min_height)
        };
        if source.pseudo().is_none() && style.display == Display::ListItem && !replaced {
            let content = Rect::new(content_x, content_y, content_width, 0.0);
            layout_height =
                self.add_list_marker(id, source.node(), style, content, layout_height)?;
        }
        if let Some(outer) = outer_floats {
            let own = std::mem::replace(&mut self.floats, outer);
            layout_height = layout_height.max(own.height_below(content_y));
        }
        if height_from_width.is_some()
            && style.overflow_y == Overflow::Visible
            && style.min_height == Size::Auto
        {
            // Unless it is told otherwise, a shape is no smaller than its content.
            specified_height =
                specified_height.map(|height| height.max(finite_extent(limit(layout_height))));
        }
        let content_height = specified_height.unwrap_or_else(|| match kind {
            // Its height is limited together with its width.
            BoxKind::Replaced | BoxKind::Control => layout_height,
            BoxKind::Table => finite_extent(layout_height),
            _ => finite_extent(limit(layout_height)),
        });
        if source.pseudo().is_none()
            && self.is_button(source.node())?
            && matches!(kind, BoxKind::Block | BoxKind::InlineBlock)
        {
            // Its label is in the middle.
            let shift = (content_height - layout_height) / 2.0;
            for child in self.box_ref(id)?.children.clone() {
                self.translate_box(child, 0.0, shift)?;
            }
            self.shift_static_points(first_left_out, id, shift);
        }

        let rect = Rect::new(
            border_x,
            border_y,
            finite_extent(content_width + edges.padding.horizontal() + edges.border.horizontal()),
            finite_extent(content_height + edges.padding.vertical() + edges.border.vertical()),
        );
        let content_rect = Rect::new(content_x, content_y, content_width, content_height);
        let baseline = if kind == BoxKind::Control {
            self.control_baseline(source.node(), style, content_rect)
        } else {
            0.0
        };
        {
            let layout_box = self.box_mut(id)?;
            layout_box.rect = rect;
            layout_box.content_rect = content_rect;
            layout_box.baseline = baseline;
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
        if style.position == Position::Relative {
            let (dx, dy) = self.relative_offset(style, containing);
            if dx != 0.0 || dy != 0.0 {
                self.relative_offsets.push((id, (dx, dy)));
            }
        }
        if style.position == Position::Sticky {
            // The box keeps its place here. Painting moves it with the
            // scrolling, within its parent; see `LayoutTree::sticky_shift`.
            let sticky = StickyBox {
                top: resolve_inset(&style.top, containing.definite_height),
                bottom: resolve_inset(&style.bottom, containing.definite_height),
                left: resolve_inset(&style.left, Some(containing.rect.width)),
                right: resolve_inset(&style.right, Some(containing.rect.width)),
            };
            if [sticky.top, sticky.right, sticky.bottom, sticky.left]
                .iter()
                .any(Option::is_some)
            {
                self.box_mut(id)?.sticky = Some(sticky);
            }
        }
        if style.has_transform() {
            let distance = [&style.translate, &style.transform]
                .into_iter()
                .flatten()
                .flatten()
                .fold((0.0, 0.0), |(x, y), [dx, dy]| {
                    let dx = resolve_margin_value(dx, rect.width);
                    (x + dx, y + resolve_margin_value(dy, rect.height))
                });
            self.relative_offsets.push((id, distance));
        }
        Ok(id)
    }

    /// The style of the parent that places a block narrower than itself: on the
    /// side where its lines start, or as an `align` attribute or `<center>`
    /// tells.
    fn block_container_style(
        &self,
        element: NodeId,
        style: &ComputedStyle,
    ) -> Result<Option<&ComputedStyle>, LayoutError> {
        if matches!(style.position, Position::Absolute | Position::Fixed)
            || style.float != Float::None
        {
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
            }))
    }

    fn layout_block_children(
        &mut self,
        parent: LayoutBoxId,
        source: Source,
        style: &ComputedStyle,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let items = match source {
            Source::Element(element) => self.collect_flow_items(element, depth)?,
            // A generated box contains only its generated text.
            Source::Pseudo { .. } => self.pseudo_text_items(source)?,
        };
        let open_edges = self.open_edges(source, style, content.rect.width)?;
        let height = self.layout_flow(parent, items, open_edges, style, content, depth)?;
        let bottom = self.floats.bottom(style.clear_after, style);
        Ok(height.max(bottom.map_or(0.0, |bottom| finite_nonneg(bottom - content.rect.y))))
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
            let source = match item {
                FlowItem::Element { source } => source,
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
            } else {
                let y = cursor_y + pending_margin;
                self.place_beside_lines(parent, content, style, y, &inline_run, depth + 1)?;
            }
            inline_run.clear();

            let margins = self.collapsed_margins(source, content.rect.width, depth + 1)?;
            let gap = if at_open_top {
                0.0
            } else {
                collapse_margins(pending_margin, margins.top)
            };
            let child_style = self.style_of(source)?;
            let mut top = cursor_y + gap;
            if let Some(bottom) = self.floats.bottom(child_style.clear, style) {
                top = top.max(bottom);
            }
            let mut place = ContainingBlock {
                shares_floats: true,
                ..content
            };
            let mut forced_width = None;
            if self.encloses_floats(source, &child_style)? {
                place.shares_floats = false;
                (top, place.rect, forced_width) =
                    self.avoid_floats(source, &child_style, content.rect, top, depth + 1)?;
            }
            let moved = top > cursor_y + gap;
            // `layout_element` adds the element's own margin.
            let own_top = resolve_margin_value(&child_style.margin_top, place.rect.width);
            let child = self.layout_subject(
                source,
                place,
                Point {
                    x: place.rect.x,
                    y: top - own_top,
                },
                forced_width,
                None,
                depth + 1,
            )?;
            self.box_mut(parent)?.children.push(child);
            // An element without content of its own can still enclose floats.
            if margins.through && !moved && self.box_ref(child)?.rect.height <= 0.0 {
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
        } else {
            let y = cursor_y + pending_margin;
            self.place_beside_lines(parent, content, style, y, &inline_run, depth + 1)?;
            if !bottom_open {
                cursor_y = y;
            }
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
        let children: Vec<NodeId> = self.document.node(parent)?.children().to_vec();
        let mut out = Vec::new();
        self.pseudo_flow_items(parent, PseudoKind::Before, &mut out)?;
        out.extend(self.collect_flow_items_of(parent, &children, depth)?);
        self.pseudo_flow_items(parent, PseudoKind::After, &mut out)?;
        Ok(out)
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
                    let white_space = self.element_style(parent)?.white_space;
                    push_text(&mut out, Source::Element(parent), text, white_space);
                }
                NodeKind::Element(_) => {
                    let style = self.element_style(child)?;
                    if style.display == Display::None {
                        continue;
                    }
                    if matches!(style.position, Position::Absolute | Position::Fixed) {
                        out.push(FlowItem::OutOfFlow {
                            source: Source::Element(child),
                        });
                        continue;
                    }
                    if style.float != Float::None {
                        out.push(FlowItem::Float {
                            source: Source::Element(child),
                        });
                        continue;
                    }
                    match self.tag_name(child)? {
                        "br" => {
                            out.push(FlowItem::Break);
                            if style.clear != Clear::None {
                                out.push(FlowItem::Clear(style.clear));
                            }
                            continue;
                        }
                        "wbr" => {
                            out.push(FlowItem::WordBreak);
                            continue;
                        }
                        _ => {}
                    }
                    let replaced = self.is_replaced(&style, child)?;
                    match style.display {
                        Display::Inline if !replaced => {
                            let has_edges = self.has_inline_edges(&style);
                            out.push(FlowItem::InlineStart {
                                source: Source::Element(child),
                                has_edges,
                            });
                            out.extend(self.collect_inline_items(child, depth + 1)?);
                            out.push(FlowItem::InlineEnd { has_edges });
                        }
                        Display::Contents => {
                            out.extend(self.collect_flow_items(child, depth + 1)?);
                        }
                        Display::InlineBlock
                        | Display::InlineFlex
                        | Display::InlineGrid
                        | Display::InlineTable => {
                            out.push(FlowItem::Atomic {
                                source: Source::Element(child),
                            });
                        }
                        _ if replaced && is_inline_display(style.display) => {
                            out.push(FlowItem::Atomic {
                                source: Source::Element(child),
                            });
                        }
                        _ => out.push(FlowItem::Element {
                            source: Source::Element(child),
                        }),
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
        self.pseudo_inline_items(element, PseudoKind::Before, &mut out)?;
        for child in children {
            let node = self.document.node(child)?;
            match node.kind() {
                NodeKind::Text(text) => {
                    let white_space = self.element_style(element)?.white_space;
                    push_text(&mut out, Source::Element(element), text, white_space);
                }
                NodeKind::Element(_) => {
                    let style = self.element_style(child)?;
                    if style.display == Display::None {
                        continue;
                    }
                    if matches!(style.position, Position::Absolute | Position::Fixed) {
                        out.push(FlowItem::OutOfFlow {
                            source: Source::Element(child),
                        });
                        continue;
                    }
                    if style.float != Float::None {
                        out.push(FlowItem::Float {
                            source: Source::Element(child),
                        });
                        continue;
                    }
                    match self.tag_name(child)? {
                        "br" => {
                            out.push(FlowItem::Break);
                            if style.clear != Clear::None {
                                out.push(FlowItem::Clear(style.clear));
                            }
                            continue;
                        }
                        "wbr" => {
                            out.push(FlowItem::WordBreak);
                            continue;
                        }
                        _ => {}
                    }
                    let replaced = self.is_replaced(&style, child)?;
                    match style.display {
                        Display::Contents => {
                            out.extend(self.collect_inline_items(child, depth + 1)?);
                        }
                        Display::Inline if !replaced => {
                            let has_edges = self.has_inline_edges(&style);
                            out.push(FlowItem::InlineStart {
                                source: Source::Element(child),
                                has_edges,
                            });
                            out.extend(self.collect_inline_items(child, depth + 1)?);
                            out.push(FlowItem::InlineEnd { has_edges });
                        }
                        _ => out.push(FlowItem::Atomic {
                            source: Source::Element(child),
                        }),
                    }
                }
                _ => {}
            }
        }
        self.pseudo_inline_items(element, PseudoKind::After, &mut out)?;
        self.bump_inline_items(out.len())?;
        Ok(out)
    }

    /// The `::before` or `::after` box of a block's element, as flow items.
    fn pseudo_flow_items(
        &mut self,
        parent: NodeId,
        kind: PseudoKind,
        out: &mut Vec<FlowItem>,
    ) -> Result<(), LayoutError> {
        let Some(style) = self.pseudo_style_of(parent, kind) else {
            return Ok(());
        };
        let source = Source::Pseudo {
            owner: parent,
            kind,
        };
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            out.push(FlowItem::OutOfFlow { source });
            return Ok(());
        }
        if style.float != Float::None {
            out.push(FlowItem::Float { source });
            return Ok(());
        }
        let text_items = self.pseudo_text_items(source)?;
        match style.display {
            Display::Inline => {
                let has_edges = self.has_inline_edges(&style);
                out.push(FlowItem::InlineStart { source, has_edges });
                out.extend(text_items);
                out.push(FlowItem::InlineEnd { has_edges });
            }
            Display::Contents => out.extend(text_items),
            Display::InlineBlock
            | Display::InlineFlex
            | Display::InlineGrid
            | Display::InlineTable => out.push(FlowItem::Atomic { source }),
            _ => out.push(FlowItem::Element { source }),
        }
        Ok(())
    }

    /// The `::before` or `::after` box of an inline element, inside the lines
    /// around it.
    fn pseudo_inline_items(
        &mut self,
        parent: NodeId,
        kind: PseudoKind,
        out: &mut Vec<FlowItem>,
    ) -> Result<(), LayoutError> {
        let Some(style) = self.pseudo_style_of(parent, kind) else {
            return Ok(());
        };
        let source = Source::Pseudo {
            owner: parent,
            kind,
        };
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            out.push(FlowItem::OutOfFlow { source });
            return Ok(());
        }
        if style.float != Float::None {
            out.push(FlowItem::Float { source });
            return Ok(());
        }
        let text_items = self.pseudo_text_items(source)?;
        match style.display {
            Display::Inline => {
                let has_edges = self.has_inline_edges(&style);
                out.push(FlowItem::InlineStart { source, has_edges });
                out.extend(text_items);
                out.push(FlowItem::InlineEnd { has_edges });
            }
            Display::Contents => out.extend(text_items),
            _ => out.push(FlowItem::Atomic { source }),
        }
        Ok(())
    }

    /// The text a pseudo-element generates, with the attributes of its element
    /// filled in. Counters count as nothing, and quotes are the usual ones.
    fn pseudo_text(&self, owner: NodeId, kind: PseudoKind) -> String {
        let Some(style) = self.styles.pseudo_style(owner, kind) else {
            return String::new();
        };
        let Some(parts) = &style.content else {
            return String::new();
        };
        let mut text = String::new();
        for part in parts {
            match part {
                ContentPart::Text(text_part) => text.push_str(text_part),
                ContentPart::Attr { name, fallback } => {
                    let value = self
                        .document
                        .attribute(owner, name)
                        .ok()
                        .flatten()
                        .unwrap_or(fallback);
                    text.push_str(value);
                }
                ContentPart::Url(_) | ContentPart::Counter(_) => {}
                ContentPart::OpenQuote => text.push('\u{201c}'),
                ContentPart::CloseQuote => text.push('\u{201d}'),
                ContentPart::NoOpenQuote | ContentPart::NoCloseQuote => {}
            }
        }
        text
    }

    /// The generated text of a pseudo-element as flow items, for the inside
    /// of its box.
    fn pseudo_text_items(&mut self, source: Source) -> Result<Vec<FlowItem>, LayoutError> {
        let (owner, kind) = match source {
            Source::Pseudo { owner, kind } => (owner, kind),
            Source::Element(_) => return Ok(Vec::new()),
        };
        let text = self.pseudo_text(owner, kind);
        let mut items = Vec::new();
        if !text.is_empty() {
            let white_space = self
                .styles
                .pseudo_style(owner, kind)
                .map_or(WhiteSpace::Normal, |style| style.white_space);
            push_text(&mut items, source, &text, white_space);
        }
        Ok(items)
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
        let mut items = Vec::new();
        push_text(&mut items, Source::Element(owner), text, style.white_space);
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
        // The horizontal axis starts on the right in right-to-left text.
        let rtl = style.direction.is_rtl();
        let main_reverse = matches!(
            style.flex_direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        ) != (row && rtl);
        let cross_reverse = (style.flex_wrap == FlexWrap::WrapReverse) != (!row && rtl);
        let wrap = style.flex_wrap != FlexWrap::NoWrap;
        let mut available_main = if row {
            Some(content.rect.width)
        } else {
            content.definite_height
        };
        let main_gap = if row {
            resolve_padding_value(&style.column_gap, content.rect.width)
        } else {
            resolve_padding_value(&style.row_gap, content.definite_height.unwrap_or(0.0))
        };
        let cross_gap = if row {
            resolve_padding_value(&style.row_gap, content.definite_height.unwrap_or(0.0))
        } else {
            resolve_padding_value(&style.column_gap, content.rect.width)
        };

        let first_left_out = self.pending_out_of_flow.len();
        let mut items = self.collect_flex_items(parent_element, style, content, row, depth + 1)?;
        let (main, _) = justify_offsets(style.justify_content, 1.0, 1);
        let main = if main_reverse { 1.0 - main } else { main };
        self.align_left_out(first_left_out, parent, style.align_items, |cross| {
            let cross = if cross_reverse { 1.0 - cross } else { cross };
            if row { (main, cross) } else { (cross, main) }
        })?;
        if items.is_empty() {
            return Ok(0.0);
        }
        items.sort_by_key(|item| (item.order, item.dom_order));
        if available_main.is_none() {
            // The items decide on the height unless it is limited.
            let natural = items.iter().map(FlexItem::hypothetical_outer).sum::<f32>()
                + main_gap * (items.len() - 1) as f32;
            let limited = content
                .max_height
                .map_or(natural, |max_height| natural.min(max_height))
                .max(content.min_height);
            available_main = (limited != natural).then_some(limited);
        }

        let mut lines: Vec<Vec<usize>> = Vec::new();
        let mut current = Vec::new();
        let mut used = 0.0_f32;
        for (index, item) in items.iter().enumerate() {
            let outer = item.hypothetical_outer();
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
            let gaps = main_gap * line.len().saturating_sub(1) as f32;
            resolve_flexible_lengths(&mut items, line, available_main.map(|main| main - gaps));
        }
        if row {
            for item in &mut items {
                item.estimated_cross = self.flex_item_height(item, content, depth + 1)?;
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
        let cross_gap_total = cross_gap * lines.len().saturating_sub(1) as f32;
        let natural_cross: f32 = line_cross.iter().sum::<f32>() + cross_gap_total;
        let cross_available = if row {
            content.definite_height.or_else(|| {
                let limited = content
                    .max_height
                    .map_or(natural_cross, |max_height| natural_cross.min(max_height));
                Some(limited.max(content.min_height))
            })
        } else {
            Some(content.rect.width)
        };
        if let Some(available) = cross_available {
            if let ([cross], false) = (line_cross.as_mut_slice(), wrap) {
                // A single line is as large as the container.
                *cross = available;
            } else if natural_cross < available && !line_cross.is_empty() {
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
                    let source = item
                        .source
                        .as_source()
                        .ok_or(LayoutError::InvalidGeometry)?;
                    let forced_width = if row {
                        Some(item.final_main)
                    } else {
                        self.column_item_width(
                            source,
                            &item.style,
                            style,
                            (line_cross_size - item.cross_edges).max(0.0),
                            content.rect.width,
                            depth + 1,
                        )?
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
                    self.layout_subject(
                        source,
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
        let available_width = content.rect.width;
        let mut out = Vec::new();
        let mut dom_order = 0_usize;
        self.push_flex_pseudo(
            parent_element,
            PseudoKind::Before,
            container_style,
            content,
            row,
            available_width,
            &mut out,
            &mut dom_order,
            depth,
        )?;
        for child in children {
            let node = self.document.node(child)?;
            if let NodeKind::Text(text) = node.kind() {
                if text.chars().all(is_css_space) {
                    continue;
                }
                let widths =
                    self.flow_widths(parent_element, std::slice::from_ref(&child), depth + 1)?;
                let source = ItemSource::Text {
                    owner: parent_element,
                    text: text.clone(),
                };
                let (base_main, min_main, estimated_cross) = if row {
                    (widths.max, widths.min, 0.0)
                } else {
                    let stretches = container_style.align_items == AlignItems::Stretch;
                    let width = if stretches {
                        available_width
                    } else {
                        widths.max.min(available_width)
                    };
                    let height =
                        self.text_height(parent_element, text, width, container_style, depth + 1)?;
                    (height, height, widths.max)
                };
                out.push(FlexItem {
                    source,
                    dom_order,
                    style: container_style.clone(),
                    base_main: finite_extent(base_main),
                    min_main: finite_extent(min_main),
                    max_main: f32::INFINITY,
                    final_main: 0.0,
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
                self.pending_out_of_flow
                    .push(OutOfFlow::new(Source::Element(child)));
                continue;
            }
            let item = self.flex_item_for(
                Source::Element(child),
                style,
                container_style,
                content,
                row,
                available_width,
                dom_order,
                depth,
            )?;
            out.push(item);
            dom_order += 1;
        }
        self.push_flex_pseudo(
            parent_element,
            PseudoKind::After,
            container_style,
            content,
            row,
            available_width,
            &mut out,
            &mut dom_order,
            depth,
        )?;
        Ok(out)
    }

    /// One flex item: an element, or a generated box of the container.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn flex_item_for(
        &mut self,
        source: Source,
        style: ComputedStyle,
        container_style: &ComputedStyle,
        content: ContainingBlock,
        row: bool,
        available_width: f32,
        dom_order: usize,
        depth: usize,
    ) -> Result<FlexItem, LayoutError> {
        let edges = resolve_edges(&style, content.rect.width);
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
        let (specified_main, min_size, max_size) = if row {
            let width = |size| content_width(&style, size, available_width);
            (
                width(&style.width),
                width(&style.min_width),
                width(&style.max_width),
            )
        } else {
            let height =
                |size| content_height(&style, size, content.definite_height, available_width);
            (
                height(&style.height),
                height(&style.min_height),
                height(&style.max_height),
            )
        };
        let extra = box_sizing_extra(&style, available_width);
        let basis = |size: f32| {
            let extra = if row {
                extra.horizontal()
            } else {
                extra.vertical()
            };
            Some(finite_nonneg(size - extra))
        };
        let container_main = if row {
            Some(available_width)
        } else {
            content.definite_height
        };
        let basis = match &style.flex_basis {
            FlexBasis::Px(value) => basis(*value),
            FlexBasis::Percent(percent) => {
                container_main.and_then(|main| basis(main * percent / 100.0))
            }
            FlexBasis::Calc(calc) => container_main.and_then(|main| basis(calc.resolve(main))),
            FlexBasis::Content => None,
            FlexBasis::Auto => specified_main,
        };
        // Unless it is told otherwise, an item is no smaller than its content.
        let needs_minimum = min_size.is_none()
            && if row {
                style.overflow_x == Overflow::Visible
            } else {
                style.overflow_y == Overflow::Visible
            };
        // An item that is as high as the line has a width that fits its shape.
        let is_stretched = row
            && basis.is_none()
            && container_style.flex_wrap == FlexWrap::NoWrap
            && style.height == Size::Auto
            && resolve_align(style.align_self, container_style.align_items) == AlignItems::Stretch;
        let stretched_height = content
            .definite_height
            .filter(|_| is_stretched)
            .map(|height| finite_nonneg(height - cross_edges));
        let stretched_width = match stretched_height {
            Some(height) if self.is_replaced_source(&style, source)? => {
                let is_drawn = self.control_kind(source.node()).is_none();
                is_drawn.then(|| {
                    self.replaced_size(source.node(), &style, available_width, None, Some(height))
                        .0
                })
            }
            Some(height) => match Shape::of(&style, available_width) {
                Some(shape) => Some(self.shaped_width_source(
                    source,
                    &style,
                    shape,
                    height,
                    content.definite_height,
                    available_width,
                    depth + 1,
                )?),
                None => None,
            },
            None => None,
        };
        let content_main = if row {
            match basis {
                Some(_) => None,
                None if stretched_width.is_some() => stretched_width,
                None => Some(self.intrinsic_width_source(source, available_width, depth + 1)?),
            }
        } else if basis.is_none() || needs_minimum && specified_main.is_none() {
            let width = self.column_item_width(
                source,
                &style,
                container_style,
                (available_width - cross_edges).max(0.0),
                available_width,
                depth + 1,
            )?;
            Some(if self.is_replaced_source(&style, source)? {
                self.replaced_size(source.node(), &style, available_width, width, None)
                    .1
            } else {
                self.measured_height_source(source, available_width, width, depth + 1)?
            })
        } else {
            None
        };
        let min_main = if let Some(size) = min_size {
            size
        } else if !needs_minimum {
            0.0
        } else if row {
            self.smallest_width(source, depth + 1)?
                .min(specified_main.unwrap_or(f32::INFINITY))
                .min(stretched_width.unwrap_or(f32::INFINITY))
        } else {
            content_main
                .filter(|_| specified_main.is_none())
                .unwrap_or(0.0)
        };
        let max_main = max_size.unwrap_or(f32::INFINITY);
        let estimated_cross = if row {
            0.0
        } else {
            self.intrinsic_width_source(source, available_width, depth + 1)? + cross_edges
        };
        Ok(FlexItem {
            source: ItemSource::from_source(source),
            dom_order,
            base_main: finite_extent(basis.or(content_main).unwrap_or(0.0)),
            min_main: if min_size.is_some() {
                min_main
            } else {
                min_main.min(max_main)
            },
            max_main,
            final_main: 0.0,
            grow: style.flex_grow.max(0.0),
            shrink: style.flex_shrink.max(0.0),
            order: style.order,
            align_self: style.align_self,
            style,
            main_edges,
            cross_edges,
            estimated_cross: finite_nonneg(estimated_cross),
        })
    }

    /// A generated box of a flex container as a flex item, if it has one.
    #[allow(clippy::too_many_arguments)]
    fn push_flex_pseudo(
        &mut self,
        parent: NodeId,
        kind: PseudoKind,
        container_style: &ComputedStyle,
        content: ContainingBlock,
        row: bool,
        available_width: f32,
        out: &mut Vec<FlexItem>,
        dom_order: &mut usize,
        depth: usize,
    ) -> Result<(), LayoutError> {
        let Some(style) = self.pseudo_style_of(parent, kind) else {
            return Ok(());
        };
        let source = Source::Pseudo {
            owner: parent,
            kind,
        };
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            self.pending_out_of_flow.push(OutOfFlow::new(source));
            return Ok(());
        }
        let item = self.flex_item_for(
            source,
            style,
            container_style,
            content,
            row,
            available_width,
            *dom_order,
            depth,
        )?;
        out.push(item);
        *dom_order += 1;
        Ok(())
    }

    /// Smallest content width of a flex item that does not shrink further.
    fn smallest_width(&mut self, source: Source, depth: usize) -> Result<f32, LayoutError> {
        let style = self.style_of(source)?;
        if self.is_replaced_source(&style, source)? {
            let edges = resolve_edges(&style, 0.0).horizontal_outer();
            return Ok((self.outer_widths_source(source, depth)?.min - edges).max(0.0));
        }
        Ok(self.content_widths_source(source, depth)?.min)
    }

    /// Content width of an item in a column, or `None` if its own `width` counts.
    /// `space` is the width it has without its edges.
    fn column_item_width(
        &mut self,
        source: Source,
        style: &ComputedStyle,
        container_style: &ComputedStyle,
        space: f32,
        container_width: f32,
        depth: usize,
    ) -> Result<Option<f32>, LayoutError> {
        if style.width != Size::Auto {
            return Ok(None);
        }
        if resolve_align(style.align_self, container_style.align_items) == AlignItems::Stretch {
            return Ok(Some(space));
        }
        let width = self.intrinsic_width_source(source, container_width, depth)?;
        Ok(Some(width.min(space)))
    }

    /// Height of an item in a row, including its edges.
    fn flex_item_height(
        &mut self,
        item: &FlexItem,
        content: ContainingBlock,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let style = &item.style;
        let width = item.final_main;
        let source = match &item.source {
            ItemSource::Text { owner, text } => {
                return self.text_height(*owner, text, width, style, depth);
            }
            other => other.as_source().ok_or(LayoutError::InvalidGeometry)?,
        };
        let basis = content.definite_height;
        let container_width = content.rect.width;
        let height =
            if let Some(height) = content_height(style, &style.height, basis, container_width) {
                height
            } else if self.is_replaced_source(style, source)? {
                // An image that grew or shrank changes its height as well.
                self.replaced_size(source.node(), style, container_width, Some(width), None)
                    .1
            } else {
                self.measured_height_source(source, container_width, Some(width), depth)?
            };
        let height = limit_height(height, style, basis, container_width);
        Ok(finite_nonneg(height + item.cross_edges))
    }

    /// A generated box of a grid container as a grid item, if it has one.
    fn pseudo_grid_entry(
        &mut self,
        parent: NodeId,
        kind: PseudoKind,
        available_width: f32,
        depth: usize,
    ) -> Result<Option<(ItemSource, ComputedStyle, ContentWidths)>, LayoutError> {
        let Some(style) = self.pseudo_style_of(parent, kind) else {
            return Ok(None);
        };
        let source = Source::Pseudo {
            owner: parent,
            kind,
        };
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            self.pending_out_of_flow.push(OutOfFlow::new(source));
            return Ok(None);
        }
        let edges = resolve_edges(&style, available_width);
        let max =
            self.intrinsic_width_source(source, available_width, depth)? + edges.horizontal_outer();
        let min = if style.overflow_x == Overflow::Visible {
            self.outer_widths_source(source, depth)?.min.min(max)
        } else {
            0.0
        };
        Ok(Some((
            ItemSource::Pseudo {
                owner: parent,
                kind,
            },
            style,
            ContentWidths { min, max },
        )))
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
        let mut elements: Vec<(ItemSource, ComputedStyle, ContentWidths)> = Vec::new();
        if let Some(entry) = self.pseudo_grid_entry(
            parent_element,
            PseudoKind::Before,
            content.rect.width,
            depth + 1,
        )? {
            elements.push(entry);
        }
        let first_left_out = self.pending_out_of_flow.len();
        for child in children {
            let node = self.document.node(child)?;
            if let NodeKind::Text(text) = node.kind() {
                if text.chars().all(is_css_space) {
                    continue;
                }
                let source = ItemSource::Text {
                    owner: parent_element,
                    text: text.clone(),
                };
                let widths =
                    self.flow_widths(parent_element, std::slice::from_ref(&child), depth + 1)?;
                elements.push((source, style.clone(), widths));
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
                self.pending_out_of_flow
                    .push(OutOfFlow::new(Source::Element(child)));
                continue;
            }
            let edges = resolve_edges(&child_style, content.rect.width);
            let max = self.intrinsic_width(child, content.rect.width, depth + 1)?
                + edges.horizontal_outer();
            let min = if child_style.overflow_x == Overflow::Visible {
                self.outer_widths(child, depth + 1)?.min.min(max)
            } else {
                0.0
            };
            elements.push((
                ItemSource::Element(child),
                child_style,
                ContentWidths { min, max },
            ));
        }
        if let Some(entry) = self.pseudo_grid_entry(
            parent_element,
            PseudoKind::After,
            content.rect.width,
            depth + 1,
        )? {
            elements.push(entry);
        }
        let to_right = f32::from(u8::from(style.direction.is_rtl()));
        self.align_left_out(first_left_out, parent, style.align_items, |cross| {
            (to_right, cross)
        })?;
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
        let mut intrinsic_columns = vec![ContentWidths::default(); column_count];
        for (index, (source, child_style, widths)) in elements.into_iter().enumerate() {
            let (row, column) = if column_flow {
                (index % row_count, index / row_count)
            } else {
                (index / column_count, index % column_count)
            };
            if let Some(column) = intrinsic_columns.get_mut(column) {
                column.min = column.min.max(finite_nonneg(widths.min));
                column.max = column.max.max(finite_nonneg(widths.max));
            }
            items.push(GridItem {
                source,
                style: child_style,
                row,
                column,
            });
        }

        let column_gap = resolve_padding_value(&style.column_gap, content.rect.width);
        let row_gap = resolve_padding_value(&style.row_gap, content.definite_height.unwrap_or(0.0));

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
            let outer = match &item.source {
                ItemSource::Text { owner, text } => {
                    self.text_height(*owner, text, column_width, &item.style, depth + 1)?
                }
                other => {
                    let source = other.as_source().ok_or(LayoutError::InvalidGeometry)?;
                    let style = &item.style;
                    let edges = resolve_edges(style, column_width);
                    let space = (column_width - edges.horizontal_outer()).max(0.0);
                    let basis = content.definite_height;
                    let height = if let Some(height) =
                        content_height(style, &style.height, basis, column_width)
                    {
                        height
                    } else if self.is_replaced_source(style, source)? {
                        let width = self
                            .intrinsic_width_source(source, column_width, depth + 1)?
                            .min(space);
                        self.replaced_size(source.node(), style, column_width, Some(width), None)
                            .1
                    } else {
                        let width = (style.width == Size::Auto).then_some(space);
                        self.measured_height_source(source, column_width, width, depth + 1)?
                    };
                    limit_height(height, style, basis, column_width) + edges.vertical_outer()
                }
            };
            if item.row < row_count {
                intrinsic_rows[item.row] = intrinsic_rows[item.row].max(finite_nonneg(outer));
            }
        }
        let resolve_rows =
            |height| resolve_grid_rows(&template_rows, row_count, &intrinsic_rows, height, row_gap);
        let mut rows = resolve_rows(content.definite_height);
        if content.definite_height.is_none() {
            let gaps = row_gap * row_count.saturating_sub(1) as f32;
            if rows.iter().sum::<f32>() + gaps < content.min_height {
                rows = resolve_rows(Some(content.min_height));
            }
        }

        let rtl = style.direction.is_rtl();
        let mut row_y = content.rect.y;
        for (row_index, &row_height) in rows.iter().enumerate() {
            let mut column_start = 0.0;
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
                        resolve_edges(&item.style, column_width)
                    };
                    let align = if anonymous_text {
                        resolve_align(AlignSelf::Auto, style.align_items)
                    } else {
                        resolve_align(item.style.align_self, style.align_items)
                    };
                    let replaced = match &item.source {
                        ItemSource::Element(element) => self.is_replaced(&item.style, *element)?,
                        ItemSource::Pseudo { .. } | ItemSource::Text { .. } => false,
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
                                ItemSource::Element(_) | ItemSource::Pseudo { .. } => 0.0,
                            };
                            Some(metrics.min(available_width))
                        }
                    } else if item.style.width == Size::Auto {
                        if stretch_horizontal {
                            Some(available_width)
                        } else {
                            let source = item
                                .source
                                .as_source()
                                .ok_or(LayoutError::InvalidGeometry)?;
                            Some(
                                self.intrinsic_width_source(source, column_width, depth + 1)?
                                    .min(available_width),
                            )
                        }
                    } else {
                        None
                    };
                    let has_shape = Shape::of(&item.style, column_width).is_some();
                    let stretch_vertical = align == AlignItems::Stretch
                        && (anonymous_text
                            || (item.style.height == Size::Auto && !replaced && !has_shape));
                    let forced_height = if stretch_vertical {
                        Some((row_height - edges.vertical_outer()).max(0.0))
                    } else {
                        None
                    };
                    let column_x = if rtl {
                        content.rect.right() - column_start - column_width
                    } else {
                        content.rect.x + column_start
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
                        ItemSource::Element(_) | ItemSource::Pseudo { .. } => {
                            let source = item
                                .source
                                .as_source()
                                .ok_or(LayoutError::InvalidGeometry)?;
                            self.layout_subject(
                                source,
                                ContainingBlock::new(area, Some(row_height)),
                                Point::default(),
                                forced_width,
                                forced_height,
                                depth + 1,
                            )?
                        }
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
                    let x = if rtl {
                        column_x + column_width - child_box.outer_width()
                    } else {
                        column_x
                    };
                    self.translate_box(child, x, row_y + cross_offset)?;
                    self.box_mut(parent)?.children.push(child);
                }
                column_start += column_width + column_gap;
            }
            row_y += row_height + row_gap;
        }
        let consumed = rows.iter().sum::<f32>() + row_gap * row_count.saturating_sub(1) as f32;
        Ok(finite_nonneg(consumed))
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
        let left = resolve_inset(&style.left, Some(containing.rect.width));
        let right = resolve_inset(&style.right, Some(containing.rect.width));
        let top = resolve_inset(&style.top, containing.definite_height);
        let bottom = resolve_inset(&style.bottom, containing.definite_height);
        let dx = match (left, right) {
            (Some(_), Some(right)) if style.direction.is_rtl() => -right,
            (Some(left), _) => left,
            (None, right) => -right.unwrap_or(0.0),
        };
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
            if matches!(box_.kind, BoxKind::Text | BoxKind::Control) {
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
        // nested descendants that extend past their immediate parent, unless a
        // box in between cuts them off.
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

        let overflow_of = |box_: &LayoutBox| {
            let style = box_.node.and_then(|node| self.styles.get(node));
            style.map_or((Overflow::Visible, Overflow::Visible), |style| {
                (style.overflow_x, style.overflow_y)
            })
        };
        // How far the content of each box reaches, and what others see of it.
        let mut content_ends = vec![(0.0_f32, 0.0_f32); count];
        let mut visible_ends = vec![(0.0_f32, 0.0_f32); count];
        for &index in &order {
            let Some(box_) = self.boxes.get(index) else {
                continue;
            };
            let (overflow_x, overflow_y) = overflow_of(box_);
            let (clips_x, clips_y) = (
                overflow_x != Overflow::Visible,
                overflow_y != Overflow::Visible,
            );
            // Space at the end can be scrolled to as well.
            let end_x = if clips_x { box_.padding.right } else { 0.0 };
            let end_y = if clips_y { box_.padding.bottom } else { 0.0 };
            let inner = box_.padding_box();
            let (mut right, mut bottom) = (inner.right(), inner.bottom());
            for &child_id in &box_.children {
                let child_index = child_id.0 as usize;
                if let Some(child) = self.boxes.get(child_index) {
                    let in_flow = child
                        .node
                        .and_then(|node| self.styles.get(node))
                        .is_none_or(|style| {
                            !matches!(style.position, Position::Absolute | Position::Fixed)
                        });
                    let (end_x, end_y) = if in_flow { (end_x, end_y) } else { (0.0, 0.0) };
                    let margin_box = child.margin_box();
                    right = right.max(margin_box.right() + end_x);
                    bottom = bottom.max(margin_box.bottom() + end_y);
                }
                if let Some(&(child_right, child_bottom)) = visible_ends.get(child_index) {
                    right = right.max(child_right);
                    bottom = bottom.max(child_bottom);
                }
            }
            content_ends[index] = (right, bottom);
            let (own_right, own_bottom) = (box_.rect.right(), box_.rect.bottom());
            visible_ends[index] = (
                if clips_x {
                    own_right
                } else {
                    right.max(own_right)
                },
                if clips_y {
                    own_bottom
                } else {
                    bottom.max(own_bottom)
                },
            );
        }

        for (index, (right, bottom)) in content_ends.into_iter().enumerate() {
            let Some(box_) = self.boxes.get(index) else {
                continue;
            };
            let inner = box_.padding_box();
            let scroll_width = finite_nonneg(right - inner.x).max(finite_nonneg(inner.width));
            let scroll_height = finite_nonneg(bottom - inner.y).max(finite_nonneg(inner.height));
            let (overflow_x, overflow_y) = overflow_of(box_);
            let scrollable_x = overflow_allows_scroll(overflow_x)
                && (overflow_x == Overflow::Scroll || scroll_width > inner.width + EPSILON);
            let scrollable_y = overflow_allows_scroll(overflow_y)
                && (overflow_y == Overflow::Scroll || scroll_height > inner.height + EPSILON);
            if let Some(box_) = self.boxes.get_mut(index) {
                box_.scroll_width = scroll_width;
                box_.scroll_height = scroll_height;
                box_.scrollable_x = scrollable_x;
                box_.scrollable_y = scrollable_y;
            }
        }
    }

    fn intrinsic_width_source(
        &mut self,
        source: Source,
        available: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("intrinsic width depth"));
        }
        let style = self.style_of(source)?;
        if style.display == Display::None {
            return Ok(0.0);
        }
        let is_table = matches!(style.display, Display::Table | Display::InlineTable);
        if let Some(width) = content_width(&style, &style.width, available).filter(|_| !is_table) {
            return Ok(limit_width(width, &style, available));
        }
        if self.is_replaced_source(&style, source)? {
            return Ok(self
                .replaced_size(source.node(), &style, available, None, None)
                .0);
        }
        if let Some(shape) = Shape::of(&style, available)
            && let Some(height) = content_height(&style, &style.height, None, available)
        {
            let width =
                self.shaped_width_source(source, &style, shape, height, None, available, depth)?;
            return Ok(limit_width(width, &style, available));
        }
        let widths = self.content_widths_source(source, depth)?;
        Ok(limit_width(widths.max, &style, available))
    }

    /// The width an element wants at most: see [`Self::intrinsic_width_source`].
    fn intrinsic_width(
        &mut self,
        element: NodeId,
        available: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        self.intrinsic_width_source(Source::Element(element), available, depth)
    }

    /// The content width that follows from the content height of a box with an
    /// `aspect-ratio`.
    #[allow(clippy::too_many_arguments)]
    fn shaped_width_source(
        &mut self,
        source: Source,
        style: &ComputedStyle,
        shape: Shape,
        height: f32,
        height_basis: Option<f32>,
        width_basis: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let width = shape.width(limit_height(height, style, height_basis, width_basis));
        if style.overflow_x != Overflow::Visible || style.min_width != Size::Auto {
            return Ok(width);
        }
        // Unless it is told otherwise, a shape is no smaller than its content.
        Ok(width.max(self.content_widths_source(source, depth)?.min))
    }

    /// The width that follows from a height: see [`Self::shaped_width_source`].
    #[allow(clippy::too_many_arguments)]
    fn shaped_width(
        &mut self,
        element: NodeId,
        style: &ComputedStyle,
        shape: Shape,
        height: f32,
        height_basis: Option<f32>,
        width_basis: f32,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        self.shaped_width_source(
            Source::Element(element),
            style,
            shape,
            height,
            height_basis,
            width_basis,
            depth,
        )
    }

    /// The content height of an element, found by laying it out and discarding
    /// the result.
    fn measured_height_source(
        &mut self,
        source: Source,
        container_width: f32,
        forced_width: Option<f32>,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        let key = (
            source,
            container_width.to_bits(),
            forced_width.map(f32::to_bits),
        );
        if let Some(height) = self.measured_heights.get(&key) {
            return Ok(*height);
        }
        let height = self.measure_layout(|builder| {
            let id = builder.layout_subject(
                source,
                ContainingBlock::new(Rect::new(0.0, 0.0, container_width, 0.0), None),
                Point::default(),
                forced_width,
                None,
                depth + 1,
            )?;
            let style = builder.style_of(source)?;
            let edges = resolve_edges(&style, container_width);
            Ok(builder.box_ref(id)?.rect.height
                - edges.border.vertical()
                - edges.padding.vertical())
        })?;
        self.measured_heights.insert(key, height);
        Ok(height)
    }

    /// The height of bare text in a flex or grid container.
    fn text_height(
        &mut self,
        owner: NodeId,
        text: &str,
        width: f32,
        style: &ComputedStyle,
        depth: usize,
    ) -> Result<f32, LayoutError> {
        self.measure_layout(|builder| {
            let id = builder.layout_anonymous_text(owner, text, width, style, depth + 1)?;
            Ok(builder.box_ref(id)?.rect.height)
        })
    }

    /// Run a part of the layout for its height and undo its effects.
    #[inline(always)]
    fn measure_layout(
        &mut self,
        layout: impl FnOnce(&mut Self) -> Result<f32, LayoutError>,
    ) -> Result<f32, LayoutError> {
        // Every level of nested containers measures the content once more.
        const MAX_ROUNDS: usize = 32;
        let box_count = self.boxes.len();
        let out_of_flow_count = self.pending_out_of_flow.len();
        let relative_count = self.relative_offsets.len();
        let text_fragments = self.text_fragments;
        let inline_items = self.inline_items;
        let height = finite_nonneg(layout(self)?);

        self.measured_boxes += self.boxes.len() - box_count;
        if self.measured_boxes > self.limits.max_boxes.saturating_mul(MAX_ROUNDS) {
            return Err(LayoutError::LimitExceeded("measured box count"));
        }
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
        self.text_fragments = text_fragments;
        self.inline_items = inline_items;
        Ok(height)
    }

    /// Whether a box is replaced: elements can be, generated boxes are not.
    fn is_replaced_source(
        &self,
        style: &ComputedStyle,
        source: Source,
    ) -> Result<bool, LayoutError> {
        match source {
            Source::Element(node) => self.is_replaced(style, node),
            Source::Pseudo { .. } => Ok(false),
        }
    }

    fn is_replaced(&self, style: &ComputedStyle, element: NodeId) -> Result<bool, LayoutError> {
        if self.control_kind(element).is_some() {
            return Ok(!matches!(style.display, Display::None | Display::Contents));
        }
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
        if let Some(kind) = self.control_kind(element) {
            let natural = self.natural_control_size(element, kind, style);
            let width = width.or_else(|| content_width(style, &style.width, container_width));
            let height =
                height.or_else(|| content_height(style, &style.height, None, container_width));
            let width = limit_width(width.unwrap_or(natural.0), style, container_width);
            let height = height.unwrap_or(natural.1);
            let height = limit_height(height, style, None, container_width);
            return (finite_nonneg(width), finite_nonneg(height));
        }
        let natural = self
            .images
            .get(&element)
            .map(|size| (size.width, size.height));
        let of_content = |(width, height): (f32, f32)| {
            let ratio = width / height;
            (ratio.is_finite() && ratio > 0.0).then_some(Shape {
                ratio,
                extra: (0.0, 0.0),
            })
        };
        let own_shape = natural
            .or_else(|| self.view_box_size(element))
            .and_then(of_content);
        let styled_shape = Shape::of(style, container_width);
        let is_styled = styled_shape.is_some() && (own_shape.is_none() || !style.aspect_ratio.auto);
        let shape = if is_styled { styled_shape } else { own_shape }.or_else(|| {
            // Without the image, its attributes still tell the shape.
            of_content((
                self.number_attribute(element, "width")?,
                self.number_attribute(element, "height")?,
            ))
        });
        let (natural_width, natural_height) = natural.unwrap_or(DEFAULT);

        let width = width.or_else(|| content_width(style, &style.width, container_width));
        let height = height.or_else(|| content_height(style, &style.height, None, container_width));
        let limit_height = |height| limit_height(height, style, None, container_width);
        let used_width = width.unwrap_or(match (height, shape) {
            (Some(height), Some(shape)) => shape.width(limit_height(height)),
            // A drawing with a shape but no size fills its container.
            (None, Some(_)) if container_width > 0.0 && self.view_box_size(element).is_some() => {
                container_width
            }
            _ => natural_width,
        });
        let mut used_width = limit_width(used_width, style, container_width);
        let shape = shape.filter(|_| own_shape.is_some() || is_styled || width.is_some());
        let used_height = if let Some(height) = height {
            limit_height(height)
        } else {
            let natural_height = shape.map_or(natural_height, |shape| shape.height(used_width));
            let limited = limit_height(natural_height);
            if let Some(shape) = shape
                && width.is_none()
                && limited != natural_height
            {
                // Keep the shape of an image that is too high.
                used_width = limit_width(shape.width(limited), style, container_width);
            }
            limited
        };
        (finite_nonneg(used_width), finite_nonneg(used_height))
    }

    /// Size of the coordinate system of an `<svg>` element, which gives it its
    /// shape.
    fn view_box_size(&self, element: NodeId) -> Option<(f32, f32)> {
        if self.tag_name(element).ok()? != "svg" {
            return None;
        }
        let value = self.document.attribute(element, "viewbox").ok()??;
        let numbers: Vec<f32> = value
            .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .map_while(|part| part.parse().ok())
            .collect();
        match numbers[..] {
            [_, _, width, height]
                if width > 0.0 && height > 0.0 && (width / height).is_finite() =>
            {
                Some((width, height))
            }
            _ => None,
        }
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
        source: Source,
        style: &ComputedStyle,
        width_basis: f32,
    ) -> Result<(bool, bool), LayoutError> {
        let in_block_flow = matches!(style.display, Display::Block | Display::ListItem)
            && !matches!(style.position, Position::Absolute | Position::Fixed)
            && style.float == Float::None
            && style.overflow_x == Overflow::Visible
            && style.overflow_y == Overflow::Visible
            && !self.is_replaced_source(style, source)?;
        // The root element, and flex and grid items, keep margins inside.
        let parent_style = match source {
            Source::Element(node) => self
                .document
                .node(node)?
                .parent()
                .and_then(|parent| self.styles.get(parent)),
            // A generated box belongs to its element.
            Source::Pseudo { owner, .. } => self.styles.get(owner),
        };
        let isolated = parent_style.is_none_or(|parent| {
            matches!(
                parent.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
        });
        if !in_block_flow || isolated {
            return Ok((false, false));
        }
        let edges = resolve_edges(style, width_basis);
        Ok((
            edges.border.top + edges.padding.top == 0.0,
            edges.border.bottom + edges.padding.bottom == 0.0
                && style.height == Size::Auto
                && style.aspect_ratio.value().is_none()
                && matches!(style.min_height, Size::Auto | Size::Px(0.0))
                && style.clear_after == Clear::None,
        ))
    }

    /// Margins are computed once per element. A percentage therefore refers to
    /// the container width of the first request, which can be an ancestor's.
    fn collapsed_margins(
        &mut self,
        source: Source,
        width_basis: f32,
        depth: usize,
    ) -> Result<CollapsedMargins, LayoutError> {
        if let Some(margins) = self.collapsed_margins.get(&source) {
            return Ok(*margins);
        }
        if depth > self.limits.max_depth {
            return Err(LayoutError::LimitExceeded("margin collapsing depth"));
        }
        let style = self.style_of(source)?;
        let mut margins = CollapsedMargins {
            top: resolve_margin_value(&style.margin_top, width_basis),
            bottom: resolve_margin_value(&style.margin_bottom, width_basis),
            through: false,
        };
        let (top_open, bottom_open) = self.open_edges(source, &style, width_basis)?;
        if top_open || bottom_open {
            let mut children = Vec::new();
            match source {
                Source::Element(node) => {
                    self.collect_flow_children(node, false, depth + 1, &mut children)?;
                }
                // A generated box holds only its text, so its margins meet
                // nothing inside.
                Source::Pseudo { owner, kind } => {
                    if is_visible(&self.pseudo_text(owner, kind), style.white_space) {
                        children.push(FlowChild::Inline);
                    }
                }
            }
            let mut only_empty_children = true;
            // The margins of an element that is moved below a floating box do not
            // meet those of its parent.
            let first_float = children.iter().position(|child| *child == FlowChild::Float);
            let is_cleared = |builder: &Self, index: usize, child: Source| {
                let style = builder.style_of(child)?;
                Ok::<_, LayoutError>(
                    style.clear != Clear::None && first_float.is_some_and(|float| float < index),
                )
            };
            if top_open {
                for (index, child) in children.iter().enumerate() {
                    let child = match *child {
                        FlowChild::Float => continue,
                        FlowChild::Block(child) if !is_cleared(self, index, child)? => child,
                        _ => {
                            only_empty_children = false;
                            break;
                        }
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
                for (index, child) in children.iter().enumerate().rev() {
                    let child = match *child {
                        FlowChild::Float => continue,
                        FlowChild::Block(child) => child,
                        FlowChild::Inline => break,
                    };
                    let is_cleared = is_cleared(self, index, child)?;
                    let child = self.collapsed_margins(child, width_basis, depth + 1)?;
                    margins.bottom = collapse_margins(margins.bottom, child.bottom);
                    if !child.through || is_cleared {
                        break;
                    }
                }
            }
        }
        self.collapsed_margins.insert(source, margins);
        Ok(margins)
    }

    /// The kind of a generated box of `parent` for margin collapsing.
    fn flow_child_pseudo(
        &self,
        parent: NodeId,
        kind: PseudoKind,
        inside_inline: bool,
        out: &mut Vec<FlowChild>,
    ) -> Result<(), LayoutError> {
        let Some(style) = self.pseudo_style_of(parent, kind) else {
            return Ok(());
        };
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            return Ok(());
        }
        let source = Source::Pseudo {
            owner: parent,
            kind,
        };
        let found = if style.float != Float::None {
            FlowChild::Float
        } else if style.display == Display::Inline {
            if self.has_inline_edges(&style) {
                out.push(FlowChild::Inline);
            }
            FlowChild::Inline
        } else if style.display == Display::Contents
            || inside_inline
            || is_inline_display(style.display)
        {
            FlowChild::Inline
        } else {
            FlowChild::Block(source)
        };
        if found != FlowChild::Inline || out.last() != Some(&FlowChild::Inline) {
            out.push(found);
        }
        Ok(())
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
        self.flow_child_pseudo(parent, PseudoKind::Before, inside_inline, out)?;
        for &child in self.document.node(parent)?.children() {
            let found = match self.document.node(child)?.kind() {
                NodeKind::Text(text)
                    if is_visible(text, self.element_style(parent)?.white_space) =>
                {
                    FlowChild::Inline
                }
                NodeKind::Element(_) => {
                    let style = self.element_style(child)?;
                    if style.display == Display::None
                        || matches!(style.position, Position::Absolute | Position::Fixed)
                    {
                        continue;
                    }
                    let replaced = self.is_replaced(&style, child)?;
                    if style.float != Float::None {
                        FlowChild::Float
                    } else if self.tag_name(child)? == "br" {
                        FlowChild::Inline
                    } else if style.display == Display::Contents {
                        self.collect_flow_children(child, inside_inline, depth + 1, out)?;
                        continue;
                    } else if style.display == Display::Inline && !replaced {
                        if self.has_inline_edges(&style) {
                            out.push(FlowChild::Inline);
                        }
                        self.collect_flow_children(child, true, depth + 1, out)?;
                        continue;
                    } else if inside_inline || is_inline_display(style.display) {
                        FlowChild::Inline
                    } else {
                        FlowChild::Block(Source::Element(child))
                    }
                }
                _ => continue,
            };
            if found != FlowChild::Inline || out.last() != Some(&FlowChild::Inline) {
                out.push(found);
            }
        }
        self.flow_child_pseudo(parent, PseudoKind::After, inside_inline, out)?;
        Ok(())
    }

    /// Whether an inline element takes up horizontal space of its own.
    fn has_inline_edges(&self, style: &ComputedStyle) -> bool {
        // Any width other than zero reveals percentages.
        let edges = resolve_edges(style, 1.0);
        [edges.margin, edges.border, edges.padding]
            .iter()
            .any(|sides| sides.left != 0.0 || sides.right != 0.0)
    }
}

fn resolve_edges(style: &ComputedStyle, width_basis: f32) -> ResolvedEdges {
    // Cells draw the collapsed borders of their table.
    let collapsed = style.border_collapse == BorderCollapse::Collapse
        && matches!(style.display, Display::Table | Display::InlineTable);
    let mut edges = ResolvedEdges {
        margin: Edges::new(
            resolve_margin_value(&style.margin_top, width_basis),
            resolve_margin_value(&style.margin_right, width_basis),
            resolve_margin_value(&style.margin_bottom, width_basis),
            resolve_margin_value(&style.margin_left, width_basis),
        ),
        border: Edges::new(
            finite_nonneg(style.border_top_width),
            finite_nonneg(style.border_right_width),
            finite_nonneg(style.border_bottom_width),
            finite_nonneg(style.border_left_width),
        ),
        padding: Edges::new(
            resolve_padding_value(&style.padding_top, width_basis),
            resolve_padding_value(&style.padding_right, width_basis),
            resolve_padding_value(&style.padding_bottom, width_basis),
            resolve_padding_value(&style.padding_left, width_basis),
        ),
    };
    if collapsed {
        edges.border = Edges::default();
        edges.padding = Edges::default();
    }
    edges
}

/// The part of a size that `box-sizing` gives to padding and border.
fn box_sizing_extra(style: &ComputedStyle, width_basis: f32) -> Edges<f32> {
    if style.box_sizing == BoxSizing::ContentBox {
        return Edges::default();
    }
    let ResolvedEdges {
        border, padding, ..
    } = resolve_edges(style, width_basis);
    Edges::new(
        border.top + padding.top,
        border.right + padding.right,
        border.bottom + padding.bottom,
        border.left + padding.left,
    )
}

/// How the sides of a box depend on each other: `aspect-ratio`, or the shape of an
/// image.
#[derive(Clone, Copy, Debug)]
struct Shape {
    /// Width divided by height.
    ratio: f32,
    /// Horizontal and vertical padding and border that the ratio includes.
    extra: (f32, f32),
}

impl Shape {
    /// The shape that a stylesheet gives to a box.
    fn of(style: &ComputedStyle, width_basis: f32) -> Option<Self> {
        let ratio = style.aspect_ratio.value()?;
        if matches!(style.display, Display::Table | Display::InlineTable) {
            return None;
        }
        let extra = if style.aspect_ratio.auto {
            (0.0, 0.0)
        } else {
            let extra = box_sizing_extra(style, width_basis);
            (extra.horizontal(), extra.vertical())
        };
        Some(Self { ratio, extra })
    }

    /// The content width of a box with this content height.
    fn width(self, height: f32) -> f32 {
        finite_extent((height + self.extra.1) * self.ratio - self.extra.0)
    }

    /// The content height of a box with this content width.
    fn height(self, width: f32) -> f32 {
        finite_extent((width + self.extra.0) / self.ratio - self.extra.1)
    }
}

/// The content width that `size`, one of the widths in `style`, stands for.
fn content_width(style: &ComputedStyle, size: &Size, basis: f32) -> Option<f32> {
    let width = resolve_size_width(size, basis)?;
    Some(finite_nonneg(
        width - box_sizing_extra(style, basis).horizontal(),
    ))
}

/// The content height that `size`, one of the heights in `style`, stands for.
fn content_height(
    style: &ComputedStyle,
    size: &Size,
    basis: Option<f32>,
    width_basis: f32,
) -> Option<f32> {
    let height = resolve_size_height(size, basis)?;
    Some(finite_nonneg(
        height - box_sizing_extra(style, width_basis).vertical(),
    ))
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

fn resolve_size_width(size: &Size, basis: f32) -> Option<f32> {
    match size {
        // Those that depend on the content are pixels already, where possible.
        Size::Auto | Size::Content(_) => None,
        Size::Px(value) => Some(finite_extent(*value)),
        Size::Percent(percent) if percent.is_finite() => {
            Some(finite_extent(basis * percent / 100.0))
        }
        Size::Percent(_) => None,
        Size::Calc(calc) => Some(finite_extent(calc.resolve(basis))),
    }
}

/// Apply `max-width` and `min-width`; the latter wins.
fn limit_width(width: f32, style: &ComputedStyle, basis: f32) -> f32 {
    let limit = |size| content_width(style, size, basis);
    let width = limit(&style.max_width).map_or(width, |limit| width.min(limit));
    limit(&style.min_width).map_or(width, |limit| width.max(limit))
}

/// Apply `max-height` and `min-height`; the latter wins.
fn limit_height(height: f32, style: &ComputedStyle, basis: Option<f32>, width_basis: f32) -> f32 {
    let limit = |size| content_height(style, size, basis, width_basis);
    let height = limit(&style.max_height).map_or(height, |limit| height.min(limit));
    limit(&style.min_height).map_or(height, |limit| height.max(limit))
}

/// White space that collapses and allows a line break, unlike `&nbsp;`.
const fn is_css_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// Whether an inline run is only the whitespace between two blocks.
fn is_blank_run(items: &[FlowItem]) -> bool {
    items.iter().all(|item| match item {
        FlowItem::Text {
            text, white_space, ..
        } => !is_visible(text, *white_space),
        FlowItem::WordBreak | FlowItem::Float { .. } | FlowItem::OutOfFlow { .. } => true,
        FlowItem::InlineStart { has_edges, .. } | FlowItem::InlineEnd { has_edges } => !has_edges,
        _ => false,
    })
}

fn is_blank(text: &str) -> bool {
    text.chars().all(is_css_space)
}

fn resolve_size_height(size: &Size, basis: Option<f32>) -> Option<f32> {
    match size {
        Size::Percent(_) | Size::Calc(_) => {
            resolve_size_width(size, basis.filter(|basis| basis.is_finite())?)
        }
        _ => resolve_size_width(size, 0.0),
    }
}

fn resolve_margin_value(value: &MarginValue, basis: f32) -> f32 {
    resolve_inset(value, Some(basis)).unwrap_or(0.0)
}

fn resolve_padding_value(value: &PaddingValue, basis: f32) -> f32 {
    finite_nonneg(match value {
        PaddingValue::Px(value) => *value,
        PaddingValue::Percent(percent) => basis * percent / 100.0,
        PaddingValue::Calc(calc) => calc.resolve(basis),
    })
}

fn resolve_inset(value: &MarginValue, basis: Option<f32>) -> Option<f32> {
    let value = match value {
        MarginValue::Auto => return None,
        MarginValue::Px(value) => *value,
        MarginValue::Percent(percent) => basis? * percent / 100.0,
        MarginValue::Calc(calc) => calc.resolve(basis?),
    };
    value.is_finite().then_some(value)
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

/// Share the free space of a line among its items, or shrink them if it is too
/// short. Items that reach a limit leave the rest to the others.
fn resolve_flexible_lengths(items: &mut [FlexItem], line: &[usize], available: Option<f32>) {
    // Every round but the last fixes the size of an item.
    const MAX_ROUNDS: usize = 64;
    let outer: f32 = line
        .iter()
        .map(|&index| items[index].hypothetical_outer())
        .sum();
    let available = available.unwrap_or(outer);
    let grows = outer < available;
    let factor = |item: &FlexItem| if grows { item.grow } else { item.shrink };

    // The size that an item gets, unless its limits forbid it.
    let mut targets: Vec<Option<f32>> = Vec::with_capacity(line.len());
    for &index in line {
        let item = &mut items[index];
        item.final_main = item.hypothetical_main();
        let is_limited = if grows {
            item.base_main > item.final_main
        } else {
            item.base_main < item.final_main
        };
        targets.push((factor(item) > 0.0 && !is_limited).then_some(item.base_main));
    }

    let mut initial_free = None;
    for _ in 0..MAX_ROUNDS {
        let mut free = available;
        let mut factors = 0.0;
        let mut weights = 0.0;
        // Large items shrink more than small ones.
        let weight = |item: &FlexItem| {
            if grows {
                item.grow
            } else {
                item.shrink * item.base_main
            }
        };
        for (&index, target) in line.iter().zip(&targets) {
            let item = &items[index];
            free -= item.main_edges;
            if target.is_some() {
                free -= item.base_main;
                factors += factor(item);
                weights += weight(item);
            } else {
                free -= item.final_main;
            }
        }
        if factors <= 0.0 {
            break;
        }
        let initial_free: f32 = *initial_free.get_or_insert(free);
        if factors < 1.0 && (initial_free * factors).abs() < free.abs() {
            free = initial_free * factors;
        }

        let mut violation = 0.0;
        for (&index, target) in line.iter().zip(&mut targets) {
            let Some(target) = target else {
                continue;
            };
            let item = &mut items[index];
            *target = item.base_main;
            if weights > 0.0 && grows == (free > 0.0) {
                *target = (item.base_main + free * weight(item) / weights).max(0.0);
            }
            item.final_main = item.limit_main(*target);
            violation += item.final_main - *target;
        }
        for (&index, target) in line.iter().zip(&mut targets) {
            let difference = target.map_or(0.0, |target| items[index].final_main - target);
            // Go on with those that were not limited in the prevailing direction.
            let is_done = if violation > 0.0 {
                difference > 0.0
            } else if violation < 0.0 {
                difference < 0.0
            } else {
                true
            };
            if is_done {
                *target = None;
            }
        }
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

/// Widths of the columns of a grid, from the widths of their content.
fn resolve_grid_tracks(
    template: &[TrackSize],
    count: usize,
    intrinsic: &[ContentWidths],
    available: f32,
    gap: f32,
) -> Vec<f32> {
    let mut free = available - gap * count.saturating_sub(1) as f32;
    // How much each `auto` column still grows, and the share of each `fr` column.
    let mut growing = Vec::new();
    let mut flexible = Vec::new();
    let mut sizes = Vec::with_capacity(count);
    for index in 0..count {
        let content = intrinsic.get(index).copied().unwrap_or_default();
        let size = match template.get(index).unwrap_or(&TrackSize::Auto) {
            TrackSize::Px(value) => *value,
            TrackSize::Percent(percent) => available * percent / 100.0,
            TrackSize::Calc(calc) => calc.resolve(available),
            TrackSize::MinContent => content.min,
            TrackSize::MaxContent => content.max,
            TrackSize::Auto => {
                growing.push((content.max - content.min, index));
                content.min
            }
            TrackSize::Fr(value) if *value > 0.0 => {
                flexible.push((content.min / value, *value, index));
                0.0
            }
            TrackSize::Fr(_) => content.min,
        };
        let size = finite_extent(size);
        free -= size;
        sizes.push(size);
    }
    let mut free = free.max(0.0);

    // Columns that need little leave the rest to the others.
    growing.sort_by(|left, right| left.0.total_cmp(&right.0));
    for (position, (growth, index)) in growing.iter().enumerate() {
        let share = free / (growing.len() - position) as f32;
        let growth = growth.min(share).max(0.0);
        sizes[*index] += growth;
        free -= growth;
    }
    if flexible.is_empty() {
        let share = free / growing.len().max(1) as f32;
        for (_, index) in growing {
            sizes[index] = finite_extent(sizes[index] + share);
        }
        return sizes;
    }

    // A column is no narrower than its content, even if that exceeds its share.
    flexible.sort_by(|left, right| right.0.total_cmp(&left.0));
    let mut factors: f32 = flexible.iter().map(|(_, factor, _)| factor).sum();
    for (smallest, factor, index) in flexible {
        let unit = (free / factors.max(factor).max(1.0)).max(smallest);
        sizes[index] = finite_extent(unit * factor);
        free = (free - sizes[index]).max(0.0);
        factors -= factor;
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
        let track = template.get(index).unwrap_or(&TrackSize::Auto);
        match track {
            TrackSize::Px(value) => {
                *size = finite_extent(*value);
                fixed_total += *size;
            }
            TrackSize::Percent(_) | TrackSize::Calc(_) => {
                *size = match (track, available) {
                    (TrackSize::Percent(percent), Some(height)) => {
                        finite_extent(height * percent / 100.0)
                    }
                    (TrackSize::Calc(calc), Some(height)) => finite_extent(calc.resolve(height)),
                    _ => finite_nonneg(intrinsic.get(index).copied().unwrap_or(0.0)),
                };
                fixed_total += *size;
            }
            TrackSize::Fr(value) => {
                if *value > 0.0 {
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
                if let Some(TrackSize::Fr(value)) = template.get(index) {
                    if *value > 0.0 {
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
