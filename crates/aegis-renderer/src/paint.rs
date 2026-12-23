use aegis_compositor::{
    BorderStyle as PaintBorderStyle, CompositorError, CompositorFrame, DisplayList, Layer, LayerId,
    PaintBorder, Rgba, TextPaint, Transform,
};
use aegis_core::{Point, Rect, Size};
use aegis_css::Color;
use aegis_dom::{Document, NodeId};
use aegis_layout::{BorderSource, BoxKind, LayoutBox, LayoutBoxId, LayoutTree, Side};
use aegis_style::{
    BorderStyle as StyleBorderStyle, ComputedStyle, Display, Overflow, Position, StyledDocument,
};

use crate::text::{is_italic, typeface};

const MAX_PAINT_DEPTH: usize = 512;

/// Paint a layout tree into a pointer-free display list.
///
/// Scroll offsets are folded into clip/transform commands without mutating
/// layout geometry. The returned list is balanced and directly validatable by
/// the compositor.
#[must_use]
pub fn build_display_list(
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
) -> DisplayList {
    let mut list = DisplayList::new();
    let viewport_scroll = layout.viewport_scroll();
    let canvas = canvas_background(document, styles);
    if let Some((_, color)) = canvas {
        list.fill_rect(layout.viewport.rect(), color);
    }
    let painter = Painter {
        document,
        styles,
        layout,
        canvas_source: canvas.map(|(node, _)| node),
    };
    for &root_id in layout.roots() {
        let fixed = layout
            .get(root_id)
            .and_then(|layout_box| layout_box.node)
            .and_then(|node| styles.get(node))
            .is_some_and(|style| style.position == Position::Fixed);
        let translated = !fixed && (viewport_scroll.x != 0.0 || viewport_scroll.y != 0.0);
        if translated {
            list.push_transform(Transform::translation(
                -viewport_scroll.x,
                -viewport_scroll.y,
            ));
        }
        painter.paint_box(&mut list, root_id, 0);
        if translated {
            list.pop_transform();
        }
    }
    list
}

/// Build a single-layer compositor frame for a layout tree.
pub fn build_frame(
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
    background: Rgba,
) -> Result<CompositorFrame, CompositorError> {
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
    let display_list = build_display_list(document, styles, layout);
    display_list.validate()?;
    let bounds = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    let mut layer = Layer::new(LayerId(0), bounds, display_list);
    layer.offset = Point::default();
    frame.add_layer(layer);
    frame.validate()?;
    Ok(frame)
}

/// The element whose background covers the whole canvas, and its color: the
/// root element, or `<body>` if the root has no background of its own.
fn canvas_background(document: &Document, styles: &StyledDocument) -> Option<(NodeId, Rgba)> {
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
        let color = to_rgba(style.background_color);
        (style.display != Display::None && !color.is_transparent()).then_some((node, color))
    })
}

struct Painter<'a> {
    document: &'a Document,
    styles: &'a StyledDocument,
    layout: &'a LayoutTree,
    /// Its background was painted on the canvas already.
    canvas_source: Option<NodeId>,
}

impl Painter<'_> {
    fn paint_box(&self, list: &mut DisplayList, id: LayoutBoxId, depth: usize) {
        if depth > MAX_PAINT_DEPTH {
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
        let style = node.and_then(|node| self.styles.get(node));
        if let (Some(node), Some(style)) = (node, style) {
            self.paint_element_decorations(list, layout_box, node, style);
        }

        let scroll_offset = node.map_or(Point::default(), |node| self.layout.scroll_offset(node));
        let clip = style.is_some_and(clips_overflow);
        let scrolling = scroll_offset.x != 0.0 || scroll_offset.y != 0.0;
        if clip {
            list.push_clip(layout_box.padding_box());
        }
        if scrolling {
            list.push_transform(Transform::translation(-scroll_offset.x, -scroll_offset.y));
        }
        if layout_box.kind == BoxKind::Line {
            self.paint_text_decoration(list, layout_box, TextDecoration::Underline);
        }
        for &child in &layout_box.children {
            self.paint_box(list, child, depth + 1);
        }
        if layout_box.kind == BoxKind::Line {
            self.paint_text_decoration(list, layout_box, TextDecoration::LineThrough);
        }
        if scrolling {
            list.pop_transform();
        }
        if clip {
            list.pop_clip();
        }
    }

    fn paint_element_decorations(
        &self,
        list: &mut DisplayList,
        layout_box: &LayoutBox,
        node: NodeId,
        style: &ComputedStyle,
    ) {
        if matches!(
            layout_box.kind,
            BoxKind::TableRowGroup | BoxKind::TableRow
        ) {
            self.paint_row_background(list, layout_box, style);
            return;
        }
        if self.canvas_source != Some(node) && !layout_box.rect.is_empty() {
            list.fill_rect(layout_box.rect, to_rgba(style.background_color));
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
        let border = PaintBorder {
            rect: layout_box.rect,
            widths: [
                layout_box.border.top,
                layout_box.border.right,
                layout_box.border.bottom,
                layout_box.border.left,
            ],
            colors: sides.map(|(color, _)| to_rgba(color)),
            styles: sides.map(|(_, style)| to_border_style(style)),
        };
        if border.widths.iter().any(|width| *width > 0.0) {
            list.border(border);
        }

        if layout_box.kind == BoxKind::Replaced && is_image(self.document, node) {
            list.image(
                layout_box.content_rect,
                image_id(node),
                Rgba::new(224, 224, 224, 255),
            );
        }
    }

    /// Rows and row groups show their background only behind their cells, not in
    /// the spacing between them.
    fn paint_row_background(
        &self,
        list: &mut DisplayList,
        layout_box: &LayoutBox,
        style: &ComputedStyle,
    ) {
        let color = to_rgba(style.background_color);
        if color.is_transparent() {
            return;
        }
        for child in layout_box
            .children
            .iter()
            .filter_map(|&id| self.layout.get(id))
        {
            if child.kind == BoxKind::TableRow {
                self.paint_row_background(list, child, style);
            } else if !child.rect.is_empty() {
                list.fill_rect(child.rect, color);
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
        let Some(style) = layout_box.node.and_then(|node| self.styles.get(node)) else {
            return;
        };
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
            font_family: typeface(style).family().css_name().to_owned(),
            font_size: style.font_size.max(0.0),
            font_weight: style.font_weight,
            italic: is_italic(style),
            color,
        });
    }

    /// Draw underlines or strikeouts of one line of text. Neighboring words that
    /// are decorated by the same element share one stroke, which spans the
    /// spaces between them.
    fn paint_text_decoration(
        &self,
        list: &mut DisplayList,
        line: &LayoutBox,
        decoration: TextDecoration,
    ) {
        let mut current: Option<(NodeId, Rect)> = None;
        for &child in &line.children {
            let next = self
                .layout
                .get(child)
                .and_then(|child| self.decoration_stroke(child, decoration));
            if let (Some((source, stroke)), Some((next_source, next_stroke))) =
                (&mut current, &next)
                && *source == *next_source
            {
                stroke.width = next_stroke.right() - stroke.x;
                continue;
            }
            self.fill_stroke(list, current);
            current = next;
        }
        self.fill_stroke(list, current);
    }

    fn fill_stroke(&self, list: &mut DisplayList, stroke: Option<(NodeId, Rect)>) {
        if let Some((source, rect)) = stroke
            && let Some(style) = self.styles.get(source)
        {
            list.fill_rect(rect, to_rgba(style.color));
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
        let style = self.styles.get(text.node?)?;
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

#[derive(Clone, Copy)]
enum TextDecoration {
    Underline,
    LineThrough,
}

/// Identifies an `<img>` element in display lists.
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

fn is_image(document: &Document, node: NodeId) -> bool {
    document.tag_name(node).is_ok_and(|name| name == "img")
}
