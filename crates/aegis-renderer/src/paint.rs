use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use aegis_compositor::{
    BorderStyle as PaintBorderStyle, CompositorError, CompositorFrame, DisplayList, Layer, LayerId,
    MAX_OPACITY_GROUPS, PaintBorder, Rgba, RoundRect, TextPaint, Transform,
};
use aegis_core::{Point, Rect, Size};
use aegis_css::Color;
use aegis_dom::{Document, NodeId};
use aegis_layout::{BorderSource, BoxKind, ImageSizes, LayoutBox, LayoutBoxId, LayoutTree, Side};
use aegis_style::{
    BorderStyle as StyleBorderStyle, BoxArea, ComputedStyle, Display, Overflow, Position,
    StyledDocument,
};

use crate::text::{is_italic, typeface};

mod controls;
mod gradients;
mod hits;
mod images;
mod shapes;
mod stacking;

pub(crate) use hits::Hits;
pub(crate) use images::{StyleImages, Tile, Tiles, object_rect};

use images::{ImagePlacer, box_area};
use shapes::{area_shape, below_border, border_shape, paint_shadows};
use stacking::{LayeredBox, Stacking};

const MAX_PAINT_DEPTH: usize = 512;

/// Paint a layout tree into a pointer-free display list.
///
/// Scroll offsets are folded into clip/transform commands without mutating
/// layout geometry. The returned list is balanced and directly validatable by
/// the compositor. Images that stylesheets refer to are left out.
#[must_use]
pub fn build_display_list(
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
) -> DisplayList {
    paint_page(document, styles, layout, ImagePlacer::default()).0
}

fn paint_page(
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
    placer: ImagePlacer<'_>,
) -> (DisplayList, Tiles, Hits) {
    let mut list = DisplayList::new();
    let canvas = canvas_background(document, styles);
    let painter = Painter {
        document,
        styles,
        layout,
        canvas_source: canvas.map(|(node, _)| node),
        around_floats: HashSet::new(),
        stacking: Stacking::find(document, styles, layout),
        placer,
        hits: RefCell::default(),
    }
    .find_floats();
    if let Some((_, style)) = canvas {
        painter.paint_canvas(&mut list, style);
    }
    if let Some(&root) = layout.roots().first() {
        let scroll = layout.viewport_scroll();
        let fixed = painter
            .style_of(root)
            .is_some_and(|style| style.position == Position::Fixed);
        let translated = !fixed && (scroll.x != 0.0 || scroll.y != 0.0);
        if translated {
            list.push_transform(Transform::translation(-scroll.x, -scroll.y));
        }
        painter.paint_box(&mut list, root, Context::default());
        if translated {
            list.pop_transform();
        }
    }
    let tiles = painter.placer.tiles.into_inner();
    (list, tiles, painter.hits.into_inner())
}

/// Build a single-layer compositor frame for a layout tree. Images that
/// stylesheets refer to are left out.
pub fn build_frame(
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
    background: Rgba,
) -> Result<CompositorFrame, CompositorError> {
    let images = StyleImages::new();
    let sizes = ImageSizes::new();
    build_frame_with_images(document, styles, layout, background, &images, &sizes)
        .map(|(frame, ..)| frame)
}

/// Build a frame that shows `images` where stylesheets refer to them. `sizes` are
/// the natural sizes of the images of elements. Also returns which images it needs at which size, and where elements are.
pub(crate) fn build_frame_with_images(
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
    background: Rgba,
    images: &StyleImages,
    sizes: &ImageSizes,
) -> Result<(CompositorFrame, Tiles, Hits), CompositorError> {
    let viewport = layout.viewport;
    if !viewport.width.is_finite()
        || !viewport.height.is_finite()
        || viewport.width <= 0.0
        || viewport.height <= 0.0
    {
        return Err(CompositorError::InvalidFrame(
            "viewport must be finite and positive",
        ));
    }
    let size = Size {
        width: viewport.width,
        height: viewport.height,
    };
    let mut frame = CompositorFrame::new(size);
    frame.background = background;
    let placer = ImagePlacer {
        images: Some(images),
        sizes: Some(sizes),
        ..ImagePlacer::default()
    };
    let (display_list, tiles, hits) = paint_page(document, styles, layout, placer);
    display_list.validate()?;
    let bounds = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    let mut layer = Layer::new(LayerId(0), bounds, display_list);
    layer.offset = Point::default();
    frame.add_layer(layer);
    frame.validate()?;
    Ok((frame, tiles, hits))
}

/// The element whose background covers the whole canvas: the root element, or
/// `<body>` if the root has no background of its own.
fn canvas_background<'a>(
    document: &Document,
    styles: &'a StyledDocument,
) -> Option<(NodeId, &'a ComputedStyle)> {
    let root = document.document_element()?;
    let body = document
        .node(root)
        .ok()?
        .children()
        .iter()
        .copied()
        .find(|&child| document.tag_name(child).is_ok_and(|name| name == "body"));
    [Some(root), body].into_iter().flatten().find_map(|node| {
        let style = styles.get(node)?;
        let has_background = style.background_color.a > 0 || style.background.has_images();
        (style.display != Display::None && has_background).then_some((node, style))
    })
}

/// Where a box is painted.
#[derive(Clone, Copy, Default)]
struct Context<'a> {
    /// The innermost element whose box contains this one.
    parent: Option<NodeId>,
    depth: usize,
    opacity_groups: usize,
    /// Strokes of the line that an inline element belongs to.
    strokes: Option<&'a LineStrokes>,
}

/// Strokes with the element that decides on their color, by the line or inline
/// element they are painted in.
type LineStrokes = HashMap<LayoutBoxId, Vec<(TextDecoration, NodeId, Rect)>>;

struct Painter<'a> {
    document: &'a Document,
    styles: &'a StyledDocument,
    layout: &'a LayoutTree,
    /// Its background was painted on the canvas already.
    canvas_source: Option<NodeId>,
    /// Boxes whose content is painted in several [phases](Phase).
    around_floats: HashSet<LayoutBoxId>,
    stacking: Stacking,
    placer: ImagePlacer<'a>,
    hits: RefCell<Hits>,
}

/// Floating boxes appear above the backgrounds of the blocks that they overlap,
/// but below the text there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Blocks,
    Floats,
    Content,
}

impl Painter<'_> {
    fn style_of(&self, id: LayoutBoxId) -> Option<&ComputedStyle> {
        let layout_box = self.layout.get(id)?;
        let node = layout_box.node?;
        match layout_box.pseudo {
            Some(kind) => self.styles.pseudo_style(node, kind),
            None => self.styles.get(node),
        }
    }

    /// Remember where a visible box is, for the mouse pointer.
    fn add_hit(
        &self,
        list: &DisplayList,
        layout_box: &LayoutBox,
        node: NodeId,
        style: &ComputedStyle,
    ) {
        if style.catches_pointer {
            let mut hits = self.hits.borrow_mut();
            let shape = border_shape(self.layout, layout_box, style);
            hits.add(list.len(), shape, node);
        }
    }

    /// Paint the background that belongs to the whole page.
    fn paint_canvas(&self, list: &mut DisplayList, style: &ComputedStyle) {
        let canvas = self.layout.viewport.rect();
        list.fill_rect(canvas, to_rgba(style.background_color));
        let Some(root) = self
            .document
            .document_element()
            .and_then(|root| self.layout.box_for_node(root))
        else {
            return;
        };
        let scroll = self.layout.viewport_scroll();
        for layer in style.background.iter().rev() {
            let mut origin = box_area(root, layer.origin);
            origin.x -= scroll.x;
            origin.y -= scroll.y;
            if let Some(pattern) = self.placer.pattern(layer, origin, canvas) {
                list.pattern(pattern);
            }
        }
    }

    /// Paint boxes that belong to a stacking context, in the given order.
    fn paint_layered(&self, list: &mut DisplayList, boxes: &[LayeredBox], context: Context<'_>) {
        for layered in boxes {
            if layered.clip.is_some_and(Rect::is_empty) {
                continue;
            }
            let clips: Vec<RoundRect> = layered
                .clip
                .map(RoundRect::from)
                .into_iter()
                .chain(layered.round_clips.iter().copied())
                .collect();
            let mut offset = layered.offset;
            if layered.fixed {
                let scroll = self.layout.viewport_scroll();
                offset.x += scroll.x;
                offset.y += scroll.y;
            }
            let translated = offset.x != 0.0 || offset.y != 0.0;
            for &clip in &clips {
                list.push_round_clip(clip);
            }
            if translated {
                list.push_transform(Transform::translation(offset.x, offset.y));
            }
            let context = Context {
                parent: layered.parent,
                strokes: None,
                ..context
            };
            self.paint_box(list, layered.id, context);
            if translated {
                list.pop_transform();
            }
            for _ in &clips {
                list.pop_clip();
            }
        }
    }

    /// Find the boxes that contain floating boxes and are painted as a unit.
    fn find_floats(mut self) -> Self {
        let boxes = self.layout.boxes();
        if !boxes.iter().any(|layout_box| layout_box.floating) {
            return self;
        }
        let parents: HashMap<LayoutBoxId, LayoutBoxId> = boxes
            .iter()
            .flat_map(|parent| parent.children.iter().map(|&child| (child, parent.id)))
            .collect();
        for floating in boxes.iter().filter(|layout_box| layout_box.floating) {
            let mut parent = parents.get(&floating.id);
            while let Some(id) = parent {
                if !self.around_floats.insert(*id) {
                    break;
                }
                parent = parents.get(id).filter(|_| {
                    self.layout
                        .get(*id)
                        .is_some_and(|it| self.phase(it).is_none())
                });
            }
        }
        self
    }

    /// When a box is painted as a unit, or `None` if the phases of the box around
    /// it apply to its content as well.
    fn phase(&self, layout_box: &LayoutBox) -> Option<Phase> {
        let style = self.style_of(layout_box.id);
        if self.stacking.is_layered(layout_box.id) {
            return Some(Phase::Content);
        }
        if layout_box.floating {
            return Some(Phase::Floats);
        }
        match layout_box.kind {
            BoxKind::Block | BoxKind::AnonymousBlock if !style.is_some_and(clips_overflow) => None,
            BoxKind::Line | BoxKind::Inline | BoxKind::InlineBlock | BoxKind::Text => {
                Some(Phase::Content)
            }
            _ => Some(Phase::Blocks),
        }
    }

    /// Paint the part of a box that belongs to `phase`.
    fn paint_phase(
        &self,
        list: &mut DisplayList,
        id: LayoutBoxId,
        context: Context<'_>,
        phase: Phase,
    ) {
        if context.depth > MAX_PAINT_DEPTH || self.stacking.is_layered(id) {
            return;
        }
        let Some(layout_box) = self.layout.get(id) else {
            return;
        };
        if let Some(own_phase) = self.phase(layout_box) {
            if own_phase == phase {
                self.paint_box(list, id, context);
            }
            return;
        }
        let node = layout_box.node;
        if phase == Phase::Blocks
            && let Some(node) = node
            && let Some(style) = self.style_of(id)
        {
            self.paint_element_decorations(list, layout_box, node, style);
        }
        let context = Context {
            parent: node.or(context.parent),
            depth: context.depth + 1,
            ..context
        };
        for &child in &layout_box.children {
            self.paint_phase(list, child, context, phase);
        }
    }

    fn paint_box(&self, list: &mut DisplayList, id: LayoutBoxId, context: Context<'_>) {
        if context.depth > MAX_PAINT_DEPTH {
            return;
        }
        let Some(layout_box) = self.layout.get(id) else {
            return;
        };
        if layout_box.kind == BoxKind::Text {
            self.paint_text(list, layout_box);
            return;
        }

        let node = layout_box.node;
        let style = node.and_then(|node| match layout_box.pseudo {
            Some(kind) => self.styles.pseudo_style(node, kind),
            None => self.styles.get(node),
        });
        let opacity = match (node, style) {
            (Some(node), Some(style)) => {
                style.opacity * self.opacity_around(node, style, context.parent)
            }
            _ => 1.0,
        };
        if opacity <= 0.0 {
            return;
        }
        let mask = style
            .filter(|style| style.mask.has_images())
            .map(|style| self.placer.patterns(&style.mask, layout_box));
        if mask.as_ref().is_some_and(Vec::is_empty) {
            // Nothing remains without the images.
            return;
        }
        let mut opacity_groups = context.opacity_groups;
        let grouped = opacity < 1.0 && opacity_groups < MAX_OPACITY_GROUPS;
        if grouped {
            list.push_opacity(opacity);
            opacity_groups += 1;
        }
        let mask = mask.filter(|_| opacity_groups < MAX_OPACITY_GROUPS);
        let masked = mask.is_some();
        if let Some(mask) = mask {
            list.push_mask(mask);
            opacity_groups += 1;
        }
        if let (Some(node), Some(style)) = (node, style) {
            self.paint_element_decorations(list, layout_box, node, style);
        }
        let inner = Context {
            parent: node.or(context.parent),
            depth: context.depth + 1,
            opacity_groups,
            strokes: None,
        };
        let (behind, in_front) = self.stacking.around(id);
        self.paint_layered(list, behind, inner);

        // Inline elements neither clip nor scroll.
        let container = node.filter(|_| layout_box.kind != BoxKind::Inline);
        let scroll_offset =
            container.map_or(Point::default(), |node| self.layout.scroll_offset(node));
        let clip = container.is_some() && style.is_some_and(clips_overflow);
        let scrolling = scroll_offset.x != 0.0 || scroll_offset.y != 0.0;
        if let Some(style) = style.filter(|_| clip) {
            let border = border_shape(self.layout, layout_box, style);
            list.push_round_clip(area_shape(&border, layout_box, BoxArea::Padding));
        }
        if scrolling {
            list.push_transform(Transform::translation(-scroll_offset.x, -scroll_offset.y));
        }
        let line_strokes;
        let strokes = match layout_box.kind {
            BoxKind::Line => {
                line_strokes = self.line_strokes(layout_box);
                Some(&line_strokes)
            }
            BoxKind::Inline => context.strokes,
            _ => None,
        };
        let context = Context { strokes, ..inner };
        self.paint_strokes(list, id, strokes, TextDecoration::Underline);
        if self.around_floats.contains(&id) {
            for phase in [Phase::Blocks, Phase::Floats, Phase::Content] {
                for &child in &layout_box.children {
                    self.paint_phase(list, child, context, phase);
                }
            }
        } else {
            for &child in &layout_box.children {
                if !self.stacking.is_layered(child) {
                    self.paint_box(list, child, context);
                }
            }
        }
        self.paint_strokes(list, id, strokes, TextDecoration::LineThrough);
        if scrolling {
            list.pop_transform();
        }
        if clip {
            list.pop_clip();
        }
        self.paint_layered(list, in_front, inner);
        if masked {
            list.pop_mask();
        }
        if grouped {
            list.pop_opacity();
        }
    }

    /// Opacity that an out-of-flow box gets from ancestors that do not contain
    /// it in the layout tree. `container` is the element it is painted in.
    fn opacity_around(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        container: Option<NodeId>,
    ) -> f32 {
        if !matches!(style.position, Position::Absolute | Position::Fixed) {
            return 1.0;
        }
        let parent = |node| self.document.node(node).ok()?.parent();
        std::iter::successors(parent(node), |&node| parent(node))
            .take_while(|&ancestor| Some(ancestor) != container)
            .filter_map(|ancestor| self.styles.get(ancestor))
            .filter(|style| style.display != Display::Contents)
            .map(|style| style.opacity)
            .product()
    }

    fn paint_element_decorations(
        &self,
        list: &mut DisplayList,
        layout_box: &LayoutBox,
        node: NodeId,
        style: &ComputedStyle,
    ) {
        if !style.visible {
            return;
        }
        self.add_hit(list, layout_box, node, style);
        if matches!(layout_box.kind, BoxKind::TableRowGroup | BoxKind::TableRow) {
            self.paint_row_background(list, layout_box, layout_box, style);
            return;
        }
        if layout_box.kind == BoxKind::Control && self.paint_toggle(list, layout_box, node, style) {
            self.paint_focus(list, layout_box, node, style);
            return;
        }
        let own = |side| BorderSource { node, side };
        let sources = layout_box.border_sources.as_deref().copied().unwrap_or([
            own(Side::Top),
            own(Side::Right),
            own(Side::Bottom),
            own(Side::Left),
        ]);
        let sides = sources.map(|source| {
            let style = self.styles.get(source.node).unwrap_or(style);
            match source.side {
                Side::Top => (style.border_top_color, style.border_top_style),
                Side::Right => (style.border_right_color, style.border_right_style),
                Side::Bottom => (style.border_bottom_color, style.border_bottom_style),
                Side::Left => (style.border_left_color, style.border_left_style),
            }
        });
        let outline = border_shape(self.layout, layout_box, style);
        let border = PaintBorder {
            rect: layout_box.rect,
            radii: outline.radii,
            widths: [
                layout_box.border.top,
                layout_box.border.right,
                layout_box.border.bottom,
                layout_box.border.left,
            ],
            colors: sides.map(|(color, _)| to_rgba(color)),
            styles: sides.map(|(_, style)| to_border_style(style)),
        };
        paint_shadows(list, layout_box, style, &outline, false);
        if self.canvas_source != Some(node) && !layout_box.rect.is_empty() {
            let area = style.background.color_clip();
            let shape = area_shape(&outline, layout_box, area);
            let color = to_rgba(style.background_color);
            list.fill_round(below_border(shape, &border), color);
            for layer in style.background.iter().rev() {
                let shape = area_shape(&outline, layout_box, layer.clip);
                let shape = below_border(shape, &border);
                let origin = box_area(layout_box, layer.origin);
                let Some(pattern) = self.placer.pattern(layer, origin, shape.rect) else {
                    continue;
                };
                if shape.is_rounded() {
                    list.push_round_clip(shape);
                    list.pattern(pattern);
                    list.pop_clip();
                } else {
                    list.pattern(pattern);
                }
            }
        }
        paint_shadows(list, layout_box, style, &outline, true);
        if border.widths.iter().any(|width| *width > 0.0) {
            list.border(border);
        }

        if layout_box.kind == BoxKind::Replaced {
            // Nothing shows in place of an invalid drawing.
            let placeholder = if self.document.tag_name(node) == Ok("img") {
                Rgba::new(224, 224, 224, 255)
            } else {
                Rgba::TRANSPARENT
            };
            let area = layout_box.content_rect;
            let size = self.placer.sizes.and_then(|sizes| sizes.get(&node));
            let rect = object_rect(area, size.copied(), style);
            let shape = area_shape(&outline, layout_box, BoxArea::Content);
            let is_cut = shape.is_rounded()
                || rect.x < area.x - 0.01
                || rect.y < area.y - 0.01
                || rect.right() > area.right() + 0.01
                || rect.bottom() > area.bottom() + 0.01;
            if is_cut {
                list.push_round_clip(shape);
            }
            list.image(rect, image_id(node), placeholder);
            if is_cut {
                list.pop_clip();
            }
        }
        if layout_box.kind == BoxKind::Control {
            self.paint_control_text(list, layout_box, node, style);
        }
        self.paint_focus(list, layout_box, node, style);
    }

    /// Rows and row groups show their background only behind their cells, not in
    /// the spacing between them. `source` is the box that the background belongs
    /// to; `layout_box` is a part of it.
    fn paint_row_background(
        &self,
        list: &mut DisplayList,
        source: &LayoutBox,
        layout_box: &LayoutBox,
        style: &ComputedStyle,
    ) {
        let color = to_rgba(style.background_color);
        if color.is_transparent() && !style.background.has_images() {
            return;
        }
        for child in layout_box
            .children
            .iter()
            .filter_map(|&id| self.layout.get(id))
        {
            if child.kind == BoxKind::TableRow {
                self.paint_row_background(list, source, child, style);
            } else if !child.rect.is_empty() {
                list.fill_rect(child.rect, color);
                for layer in style.background.iter().rev() {
                    let origin = box_area(source, layer.origin);
                    if let Some(pattern) = self.placer.pattern(layer, origin, child.rect) {
                        list.pattern(pattern);
                    }
                }
            }
        }
    }

    fn paint_text(&self, list: &mut DisplayList, layout_box: &LayoutBox) {
        let Some(text) = layout_box.text.as_deref() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let Some(node) = layout_box.node else {
            return;
        };
        let style = match layout_box.pseudo {
            Some(kind) => self.styles.pseudo_style(node, kind),
            None => self.styles.get(node),
        };
        let Some(style) = style.filter(|style| style.visible) else {
            return;
        };
        self.add_hit(list, layout_box, node, style);
        let color = to_rgba(style.color);
        if color.a == 0 {
            return;
        }
        list.text(TextPaint {
            origin: Point {
                x: layout_box.rect.x,
                y: layout_box.baseline,
            },
            text: text.to_owned(),
            rtl: layout_box.rtl,
            font_family: typeface(style).family().css_name().to_owned(),
            font_size: style.font_size.max(0.0),
            font_weight: style.font_weight,
            italic: is_italic(style),
            color,
        });
    }

    /// Underlines and strikeouts of one line of text, by the box they are painted
    /// in. Neighboring words that are decorated by the same element share one
    /// stroke, which spans the spaces between them.
    fn line_strokes(&self, line: &LayoutBox) -> LineStrokes {
        let mut strokes = LineStrokes::new();
        for decoration in [TextDecoration::Underline, TextDecoration::LineThrough] {
            let mut current: Option<(LayoutBoxId, NodeId, Rect)> = None;
            let mut finish = |stroke: Option<(LayoutBoxId, NodeId, Rect)>| {
                if let Some((container, source, rect)) = stroke {
                    let strokes = strokes.entry(container).or_default();
                    strokes.push((decoration, source, rect));
                }
            };
            let mut stack = vec![(line.id, line.children.iter())];
            while let Some((container, children)) = stack.last_mut() {
                let container = *container;
                let Some(&child) = children.next() else {
                    stack.pop();
                    continue;
                };
                let child = self.layout.get(child);
                if let Some(child) = child.filter(|child| child.kind == BoxKind::Inline) {
                    // Boxes that do not show do not separate anything.
                    let container = if self.shows_itself(child) {
                        child.id
                    } else {
                        container
                    };
                    stack.push((container, child.children.iter()));
                    continue;
                }
                let next = child
                    .and_then(|child| self.decoration_stroke(child, decoration))
                    .map(|(source, rect)| (container, source, rect));
                if let (Some(current), Some(next)) = (&mut current, &next)
                    && current.1 == next.1
                {
                    if current.0 == next.0 {
                        current.2.width = next.2.right() - current.2.x;
                        continue;
                    }
                    current.2.width = next.2.x - current.2.x;
                }
                finish(std::mem::replace(&mut current, next));
            }
            finish(current);
        }
        strokes
    }

    /// Whether an inline box can hide what is behind it, or is painted as a group.
    fn shows_itself(&self, layout_box: &LayoutBox) -> bool {
        let style = self.style_of(layout_box.id);
        style.is_some_and(|style| {
            style.background_color.a > 0
                || style.background.has_images()
                || style.mask.has_images()
                || layout_box.border.vertical() > 0.0
                || style.opacity < 1.0
        })
    }

    fn paint_strokes(
        &self,
        list: &mut DisplayList,
        container: LayoutBoxId,
        strokes: Option<&LineStrokes>,
        decoration: TextDecoration,
    ) {
        for (kind, source, rect) in strokes
            .and_then(|strokes| strokes.get(&container))
            .into_iter()
            .flatten()
        {
            if *kind == decoration
                && let Some(style) = self.styles.get(*source)
            {
                list.fill_rect(*rect, to_rgba(style.color));
            }
        }
    }

    /// The decorating element of a text fragment and the stroke it needs. The
    /// stroke is as thick and as far from the text as the decorating element's
    /// font asks for, on whole pixels to stay sharp.
    fn decoration_stroke(
        &self,
        text: &LayoutBox,
        decoration: TextDecoration,
    ) -> Option<(NodeId, Rect)> {
        if text.kind != BoxKind::Text {
            return None;
        }
        let node = text.node?;
        let style = match text.pseudo {
            Some(kind) => self.styles.pseudo_style(node, kind),
            None => self.styles.get(node),
        }
        .filter(|it| it.visible)?;
        let source = match decoration {
            TextDecoration::Underline => style.underline,
            TextDecoration::LineThrough => style.line_through,
        }?;
        let source_style = self.styles.get(source)?;
        let font = typeface(source_style).metrics(source_style.font_size.max(0.0));
        let offset = match decoration {
            TextDecoration::Underline => font.underline_offset,
            TextDecoration::LineThrough => -font.strikeout_offset,
        };
        let stroke = Rect::new(
            text.rect.x,
            text.baseline.round() + offset.round(),
            text.rect.width,
            font.decoration_thickness.round().max(1.0),
        );
        Some((source, stroke))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextDecoration {
    Underline,
    LineThrough,
}

/// Identifies an `<img>` or `<svg>` element in display lists.
pub(crate) fn image_id(node: NodeId) -> u64 {
    (u64::from(node.index()) << 32) | u64::from(node.generation())
}

fn clips_overflow(style: &ComputedStyle) -> bool {
    overflow_clips(style.overflow_x) || overflow_clips(style.overflow_y)
}

fn overflow_clips(overflow: Overflow) -> bool {
    !matches!(overflow, Overflow::Visible)
}

fn to_rgba(color: Color) -> Rgba {
    Rgba::new(color.r, color.g, color.b, color.a)
}

fn to_border_style(style: StyleBorderStyle) -> PaintBorderStyle {
    match style {
        StyleBorderStyle::None | StyleBorderStyle::Hidden => PaintBorderStyle::None,
        StyleBorderStyle::Dotted => PaintBorderStyle::Dotted,
        StyleBorderStyle::Dashed => PaintBorderStyle::Dashed,
        StyleBorderStyle::Solid => PaintBorderStyle::Solid,
        StyleBorderStyle::Double => PaintBorderStyle::Double,
        StyleBorderStyle::Groove => PaintBorderStyle::Groove,
        StyleBorderStyle::Ridge => PaintBorderStyle::Ridge,
        StyleBorderStyle::Inset => PaintBorderStyle::Inset,
        StyleBorderStyle::Outset => PaintBorderStyle::Outset,
    }
}
