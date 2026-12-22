use aegis_compositor::{
    BorderStyle as PaintBorderStyle, CompositorError, CompositorFrame, DisplayList, Layer, LayerId,
    PaintBorder, Rgba, TextPaint, Transform,
};
use aegis_core::{Point, Rect, Size};
use aegis_css::Color;
use aegis_dom::{Document, NodeId};
use aegis_layout::{BoxKind, LayoutBox, LayoutBoxId, LayoutTree};
use aegis_style::{
    BorderStyle as StyleBorderStyle, ComputedStyle, FontStyle, Overflow, Position, StyledDocument,
};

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
        paint_box(&mut list, document, styles, layout, root_id, 0);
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

fn paint_box(
    list: &mut DisplayList,
    document: &Document,
    styles: &StyledDocument,
    layout: &LayoutTree,
    id: LayoutBoxId,
    depth: usize,
) {
    if depth > MAX_PAINT_DEPTH {
        return;
    }
    let Some(layout_box) = layout.get(id) else {
        return;
    };
    if layout_box.kind == BoxKind::Text {
        paint_text(list, styles, layout_box);
        return;
    }

    if layout_box.node.is_some() {
        paint_element_decorations(list, document, styles, layout_box);
    }

    let node = layout_box.node;
    let style = node.and_then(|node| styles.get(node));
    let scroll_offset = node.map_or(Point::default(), |node| layout.scroll_offset(node));
    let clip = style.is_some_and(clips_overflow);
    let scrolling = scroll_offset.x != 0.0 || scroll_offset.y != 0.0;
    if clip {
        list.push_clip(layout_box.padding_box());
    }
    if scrolling {
        list.push_transform(Transform::translation(-scroll_offset.x, -scroll_offset.y));
    }
    for &child in &layout_box.children {
        paint_box(list, document, styles, layout, child, depth + 1);
    }
    if scrolling {
        list.pop_transform();
    }
    if clip {
        list.pop_clip();
    }
}

fn paint_element_decorations(
    list: &mut DisplayList,
    document: &Document,
    styles: &StyledDocument,
    layout_box: &LayoutBox,
) {
    let Some(node) = layout_box.node else {
        return;
    };
    let Some(style) = styles.get(node) else {
        return;
    };

    if style.background_color.a != 0 && !layout_box.rect.is_empty() {
        list.fill_rect(layout_box.rect, to_rgba(style.background_color));
    }

    let border = PaintBorder {
        rect: layout_box.rect,
        widths: [
            layout_box.border.top,
            layout_box.border.right,
            layout_box.border.bottom,
            layout_box.border.left,
        ],
        colors: [
            to_rgba(style.border_top_color),
            to_rgba(style.border_right_color),
            to_rgba(style.border_bottom_color),
            to_rgba(style.border_left_color),
        ],
        styles: [
            to_border_style(style.border_top_style),
            to_border_style(style.border_right_style),
            to_border_style(style.border_bottom_style),
            to_border_style(style.border_left_style),
        ],
    };
    let has_border = layout_box
        .border
        .top
        .max(layout_box.border.right)
        .max(layout_box.border.bottom)
        .max(layout_box.border.left)
        > 0.0;
    if has_border {
        list.border(border);
    }

    if layout_box.kind == BoxKind::Replaced && is_image(document, node) {
        let image_id = (u64::from(node.index()) << 32) | u64::from(node.generation());
        list.image(
            layout_box.content_rect,
            image_id,
            Rgba::new(224, 224, 224, 255),
        );
    }
}

fn paint_text(list: &mut DisplayList, styles: &StyledDocument, layout_box: &LayoutBox) {
    let Some(text) = layout_box.text.as_deref() else {
        return;
    };
    if text.is_empty() {
        return;
    }
    let Some(node) = layout_box.node else {
        return;
    };
    let Some(style) = styles.get(node) else {
        return;
    };
    let color = to_rgba(style.color);
    if color.a == 0 {
        return;
    }
    let font_family = style
        .font_family
        .first()
        .cloned()
        .unwrap_or_else(|| "serif".to_owned());
    list.text(TextPaint {
        origin: Point {
            x: layout_box.rect.x,
            y: layout_box.baseline,
        },
        text: text.to_owned(),
        font_family,
        font_size: style.font_size.max(0.0),
        font_weight: style.font_weight,
        italic: matches!(style.font_style, FontStyle::Italic | FontStyle::Oblique),
        color,
    });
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
