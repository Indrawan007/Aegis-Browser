use aegis_core::{Rect, Size};
use aegis_dom::{Document, NodeId};
use aegis_html::parse_document;
use aegis_layout::{
    BoxKind, ImageSizes, LayoutBox, LayoutEngine, LayoutError, LayoutLimits, LayoutTree, Side,
    SimpleTextShaper, Viewport,
};
use aegis_style::{PseudoKind, StyleEngine, StyledDocument};

fn styled(html: &str, css: &str) -> (Document, StyledDocument) {
    let document = parse_document(html).expect("HTML should parse");
    document.check_invariants().expect("DOM invariants");
    let mut engine = StyleEngine::new();
    engine.add_author_css(css);
    let styles = engine
        .compute_styles(&document)
        .expect("styles should compute");
    (document, styles)
}

fn layout_with(
    html: &str,
    css: &str,
    width: f32,
    height: f32,
) -> (Document, StyledDocument, LayoutTree) {
    let (document, styles) = styled(html, css);
    let tree = LayoutEngine::new(Viewport::new(width, height))
        .layout(&document, &styles)
        .expect("layout should succeed");
    (document, styles, tree)
}

fn layout(html: &str, css: &str) -> (Document, StyledDocument, LayoutTree) {
    layout_with(html, css, 800.0, 600.0)
}

fn by_id(document: &Document, id: &str) -> NodeId {
    document.get_element_by_id(id).expect("element id exists")
}

fn rect_for(document: &Document, tree: &LayoutTree, id: &str) -> Rect {
    tree.box_for_node(by_id(document, id))
        .expect("layout box exists")
        .rect
}

fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn assert_rect(actual: Rect, expected: Rect) {
    assert_close(actual.x, expected.x);
    assert_close(actual.y, expected.y);
    assert_close(actual.width, expected.width);
    assert_close(actual.height, expected.height);
}

#[test]
fn box_model_edges_and_border_box_geometry() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=box></div></body>",
        "#box { width: 100px; height: 50px; padding: 5px 10px; \
         border: 2px solid black; margin: 4px 8px; }",
    );
    let layout_box = tree
        .box_for_node(by_id(&document, "box"))
        .expect("box exists");
    assert_rect(layout_box.rect, Rect::new(8.0, 4.0, 124.0, 64.0));
    assert_rect(layout_box.content_rect, Rect::new(20.0, 11.0, 100.0, 50.0));
    assert_eq!(layout_box.margin.top, 4.0);
    assert_eq!(layout_box.margin.right, 8.0);
    assert_eq!(layout_box.border.left, 2.0);
    assert_eq!(layout_box.padding.left, 10.0);
    assert_eq!(layout_box.kind, BoxKind::Block);
}

#[test]
fn auto_margins_center_fixed_width_block() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=box></div></body>",
        "#box { width: 200px; height: 10px; margin-left: auto; margin-right: auto; }",
    );
    let rect = rect_for(&document, &tree, "box");
    // Containing block width is 800, content width 200, remaining 600 -> 300 each.
    assert_close(rect.x, 300.0);
    assert_close(rect.width, 200.0);
}

#[test]
fn block_formatting_stacks_children_and_collapses_vertical_margins() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=a></div><div id=b></div></body>",
        "#a { height: 20px; margin-bottom: 10px; } \
         #b { height: 30px; margin-top: 25px; }",
    );
    let a = rect_for(&document, &tree, "a");
    let b = rect_for(&document, &tree, "b");
    assert_rect(a, Rect::new(0.0, 0.0, 800.0, 20.0));
    // Adjacent margins collapse to max(10, 25) = 25.
    assert_close(b.y, 45.0);
    assert_close(b.height, 30.0);
    assert_close(tree.document_height(), 75.0);
}

#[test]
fn inline_text_wraps_and_splits_overlong_words() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=box>hello world</div></body>",
        "#box { width: 40px; font-size: 10px; line-height: 12px; }",
    );
    let line_height = 12.0;
    let text_boxes: Vec<_> = tree
        .boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Text)
        .collect();
    assert_eq!(text_boxes.len(), 2);
    assert_eq!(text_boxes[0].text.as_deref(), Some("hello"));
    assert_eq!(text_boxes[1].text.as_deref(), Some("world"));
    assert_close(text_boxes[0].rect.y, 0.0);
    assert_close(text_boxes[1].rect.y, line_height);
    let layout_box = tree
        .box_for_node(by_id(&document, "box"))
        .expect("box exists");
    assert_close(layout_box.rect.height, 24.0);

    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=box>abcdefghij</div></body>",
        "#box { width: 20px; font-size: 10px; line-height: 12px; }",
    );
    let text_boxes: Vec<_> = tree
        .boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Text)
        .collect();
    assert_eq!(text_boxes.len(), 4);
    assert_eq!(text_boxes[0].text.as_deref(), Some("abc"));
    let layout_box = tree
        .box_for_node(by_id(&document, "box"))
        .expect("box exists");
    assert_close(layout_box.rect.height, 48.0);
    assert!(
        text_boxes
            .iter()
            .all(|text| text.rect.right() <= layout_box.rect.right() + 0.05)
    );
}

#[test]
fn br_forces_empty_lines_and_text_align_shifts_fragments() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=box>ab<br><br>cd</div></body>",
        "#box { width: 100px; font-size: 10px; line-height: 12px; text-align: center; }",
    );
    let text_boxes: Vec<_> = tree
        .boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Text)
        .collect();
    assert_eq!(text_boxes.len(), 2);
    assert_eq!(text_boxes[0].text.as_deref(), Some("ab"));
    assert_eq!(text_boxes[1].text.as_deref(), Some("cd"));
    // "ab" is 12px wide in a 100px line -> centered at x = 44.
    assert_close(text_boxes[0].rect.x, 44.0);
    assert_close(text_boxes[0].rect.y, 0.0);
    assert_close(text_boxes[1].rect.y, 24.0);
    let layout_box = tree
        .box_for_node(by_id(&document, "box"))
        .expect("box exists");
    assert_close(layout_box.rect.height, 36.0);
}

#[test]
fn inline_elements_and_inline_blocks_flow_on_lines() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=box>\
         <span style='font-size:10px'>one</span>\
         <span style='display:inline-block;width:30px;height:14px'></span>\
         tail</div></body>",
        "#box { width: 200px; font-size: 10px; line-height: 12px; }",
    );
    let layout_box = tree
        .box_for_node(by_id(&document, "box"))
        .expect("box exists");
    // The empty box stands on the baseline, and the letters reach below it.
    assert_close(layout_box.rect.height, 18.0);
    let text_boxes: Vec<_> = tree
        .boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Text)
        .collect();
    let words: Vec<_> = text_boxes
        .iter()
        .filter_map(|layout_box| layout_box.text.as_deref())
        .collect();
    assert_eq!(words, vec!["one", "tail"]);
    assert!(
        tree.boxes()
            .iter()
            .any(|layout_box| layout_box.kind == BoxKind::InlineBlock
                && (layout_box.rect.width - 30.0).abs() < 0.05
                && (layout_box.rect.height - 14.0).abs() < 0.05)
    );
}

#[test]
fn flex_row_grows_items_and_places_gaps() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=flex>\
         <div id=a></div><div id=b></div></div></body>",
        "#flex { display: flex; width: 300px; height: 100px; column-gap: 10px; } \
         #a { width: 50px; height: 20px; } \
         #b { width: 50px; flex-grow: 1; }",
    );
    let flex = rect_for(&document, &tree, "flex");
    let a = rect_for(&document, &tree, "a");
    let b = rect_for(&document, &tree, "b");
    assert_close(flex.width, 300.0);
    assert_close(a.width, 50.0);
    assert_close(a.x, flex.x);
    assert_close(a.y, flex.y);
    // Free space 300 - 50 - 50 - 10 gap = 190 goes to b.
    assert_close(b.width, 240.0);
    assert_close(b.x, flex.x + 60.0);
    // Default align-items: stretch gives auto-height b the 100px line height.
    assert_close(b.height, 100.0);
    assert_close(a.height, 20.0);
}

#[test]
fn flex_wrap_and_column_direction() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=flex>\
         <div id=a></div><div id=b></div><div id=c></div></div></body>",
        "#flex { display: flex; flex-wrap: wrap; width: 100px; } \
         #a, #b, #c { width: 40px; height: 20px; }",
    );
    let a = rect_for(&document, &tree, "a");
    let b = rect_for(&document, &tree, "b");
    let c = rect_for(&document, &tree, "c");
    assert_close(a.x, 0.0);
    assert_close(b.x, 40.0);
    assert_close(c.x, 0.0);
    assert_close(c.y, 20.0);
    let flex = rect_for(&document, &tree, "flex");
    assert_close(flex.height, 40.0);

    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=flex>\
         <div id=a></div><div id=b></div></div></body>",
        "#flex { display: flex; flex-direction: column; width: 80px; height: 200px; \
                 row-gap: 10px; } \
         #a { flex: 0 0 50px; } #b { flex: 1 0 20px; }",
    );
    let flex = rect_for(&document, &tree, "flex");
    let a = rect_for(&document, &tree, "a");
    let b = rect_for(&document, &tree, "b");
    assert_close(a.y, flex.y);
    assert_close(b.y, flex.y + 60.0);
    // Free space in column is 200 - 50 - 20 - 10 = 120 -> b grows.
    assert_close(b.height, 140.0);
    assert_close(b.width, 80.0);
}

#[test]
fn flex_bare_text_becomes_anonymous_item() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=flex>hello</div></body>",
        "#flex { display: flex; width: 100px; height: 30px; font-size: 10px; }",
    );
    let flex = tree
        .box_for_node(by_id(&document, "flex"))
        .expect("flex exists");
    assert_close(flex.rect.width, 100.0);
    let text = tree
        .boxes()
        .iter()
        .find(|layout_box| layout_box.kind == BoxKind::Text)
        .expect("anonymous text laid out");
    assert_eq!(text.text.as_deref(), Some("hello"));
    // The anonymous item box stretches to the 30px line height.
    let anonymous = tree
        .boxes()
        .iter()
        .find(|layout_box| layout_box.kind == BoxKind::AnonymousBlock && layout_box.node.is_none())
        .expect("anonymous flex item");
    assert_close(anonymous.rect.height, 30.0);
}

#[test]
fn grid_px_fr_columns_and_auto_rows_stretch() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=grid>\
         <div id=a></div><div id=b></div><div id=c></div><div id=d></div>\
         </div></body>",
        "#grid { display: grid; width: 300px; \
                 grid-template-columns: 100px 1fr; column-gap: 10px; } \
         #a { height: 20px; } #b { height: 40px; } \
         #c { height: 10px; } #d { height: 10px; }",
    );
    let grid = rect_for(&document, &tree, "grid");
    let a = rect_for(&document, &tree, "a");
    let b = rect_for(&document, &tree, "b");
    let c = rect_for(&document, &tree, "c");
    let d = rect_for(&document, &tree, "d");
    assert_close(a.x, grid.x);
    assert_close(a.width, 100.0);
    assert_close(b.x, grid.x + 110.0);
    assert_close(b.width, 190.0);
    // First row is 40px tall; an explicit item height stays 20px.
    assert_close(a.height, 20.0);
    assert_close(c.y, grid.y + 40.0);
    assert_close(d.y, grid.y + 40.0);
    assert_close(grid.height, 50.0);
}

#[test]
fn grid_fixed_rows_gap_and_align_center() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=grid>\
         <div id=a></div><div id=b></div></div></body>",
        "#grid { display: grid; width: 200px; height: 100px; grid-auto-flow: column; \
                 grid-template-columns: 100px 100px; grid-template-rows: 20px 1fr; \
                 row-gap: 10px; align-items: center; } \
         #a { height: 10px; } #b { height: 10px; }",
    );
    let grid = rect_for(&document, &tree, "grid");
    let a = rect_for(&document, &tree, "a");
    let b = rect_for(&document, &tree, "b");
    // Row 1 starts at y, height 20; 10px item centered -> 5px offset.
    assert_close(a.y, grid.y + 5.0);
    assert_close(a.width, 100.0);
    // Row 2 starts after 20 + 10 gap, height = 100 - 20 - 10 = 70.
    assert_close(b.y, grid.y + 30.0 + 30.0);
    assert_close(b.height, 10.0);
}

#[test]
fn positioned_relative_absolute_and_fixed_boxes() {
    let (document, _styles, tree) = layout_with(
        "<!doctype html><body style='margin:0'>\
         <div id=flow></div><div id=rel></div><div id=after></div>\
         <div id=container><div id=abs></div><div id=abs2></div></div>\
         <div id=fixed></div></body>",
        "#flow, #after { height: 10px; } \
         #rel { position: relative; left: 7px; top: 5px; height: 10px; } \
         #container { position: relative; width: 200px; height: 100px; margin-left: 50px; } \
         #abs { position: absolute; left: 10px; top: 20px; width: 30px; height: 40px; } \
         #abs2 { position: absolute; right: 10px; bottom: 5px; width: 30px; height: 40px; } \
         #fixed { position: fixed; left: 4px; top: 6px; width: 20px; height: 20px; }",
        320.0,
        200.0,
    );
    let rel = rect_for(&document, &tree, "rel");
    let after = rect_for(&document, &tree, "after");
    assert_close(rel.x, 7.0);
    assert_close(rel.y, 15.0);
    // Relative offsets do not affect subsequent flow.
    assert_close(after.y, 20.0);

    let container = rect_for(&document, &tree, "container");
    let abs = rect_for(&document, &tree, "abs");
    let abs2 = rect_for(&document, &tree, "abs2");
    assert_close(abs.x, container.x + 10.0);
    assert_close(abs.y, container.y + 20.0);
    assert_close(abs2.x, container.x + 200.0 - 10.0 - 30.0);
    assert_close(abs2.y, container.y + 100.0 - 5.0 - 40.0);

    let fixed = rect_for(&document, &tree, "fixed");
    assert_rect(fixed, Rect::new(4.0, 6.0, 20.0, 20.0));
    assert_eq!(tree.roots().len(), 2);

    // Fixed boxes stay at viewport coordinates while viewport scroll moves flow.
    let mut tree = tree;
    tree.scroll_viewport_to(0.0, 20.0);
    assert_close(rect_for(&document, &tree, "fixed").y, 6.0);
}

#[test]
fn absolute_child_of_inline_and_text_is_laid_out_not_dropped() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=container style='position:relative;height:40px'>\
         <span id=inline>before<span id=abs></span>after</span></div></body>",
        "#abs { position: absolute; left: 12px; top: 7px; width: 9px; height: 8px; }",
    );
    let container = rect_for(&document, &tree, "container");
    let abs = rect_for(&document, &tree, "abs");
    assert_close(abs.x, container.x + 12.0);
    assert_close(abs.y, container.y + 7.0);
    assert_close(abs.width, 9.0);
    let texts: Vec<_> = tree
        .boxes()
        .iter()
        .filter_map(|layout_box| layout_box.text.as_deref())
        .collect();
    assert!(texts.contains(&"before"));
    assert!(texts.contains(&"after"));
}

#[test]
fn overflow_scroll_metrics_and_scroll_offsets_clamp() {
    let (document, _styles, mut tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=scroll><div id=content></div></div>\
         <div id=visible><div id=tall></div></div></body>",
        "#scroll { width: 100px; height: 50px; overflow: auto; } \
         #content { width: 200px; height: 150px; } \
         #visible { width: 100px; height: 50px; overflow: visible; } \
         #tall { width: 200px; height: 150px; }",
    );
    let scroll = by_id(&document, "scroll");
    let visible = by_id(&document, "visible");
    let scroll_box = tree.box_for_node(scroll).expect("scroll box");
    assert_close(scroll_box.scroll_width, 200.0);
    assert_close(scroll_box.scroll_height, 150.0);
    assert!(scroll_box.scrollable_x);
    assert!(scroll_box.scrollable_y);

    let visible_box = tree.box_for_node(visible).expect("visible box");
    assert!(!visible_box.scrollable_x);
    assert!(!visible_box.scrollable_y);
    assert!(!tree.scroll_to(visible, 10.0, 10.0));

    assert!(tree.scroll_to(scroll, 30.0, 70.0));
    assert_eq!(tree.scroll_offset(scroll).x, 30.0);
    assert_eq!(tree.scroll_offset(scroll).y, 70.0);
    // Max offsets: 200 - 100 = 100 and 150 - 50 = 100.
    assert!(tree.scroll_to(scroll, 500.0, 500.0));
    assert_eq!(tree.scroll_offset(scroll).x, 100.0);
    assert_eq!(tree.scroll_offset(scroll).y, 100.0);
    assert!(tree.scroll_by(scroll, -20.0, -30.0));
    assert_eq!(tree.scroll_offset(scroll).x, 80.0);
    assert_eq!(tree.scroll_offset(scroll).y, 70.0);
}

#[test]
fn viewport_scrolling_uses_full_document_height() {
    let (document, _styles, mut tree) = layout_with(
        "<!doctype html><body style='margin:0'><div id=tall></div></body>",
        "#tall { height: 1000px; }",
        320.0,
        200.0,
    );
    assert_close(tree.document_height(), 1000.0);
    assert!(tree.scroll_viewport_to(0.0, 500.0));
    assert_eq!(tree.viewport_scroll().y, 500.0);
    assert!(tree.scroll_viewport_to(0.0, 5000.0));
    assert_eq!(tree.viewport_scroll().y, 800.0);
    let _ = document;
}

#[test]
fn text_shaper_metrics_are_deterministic_and_finite() {
    let (document, styles) = styled(
        "<!doctype html><body style='margin:0'><div id=x>Hello</div></body>",
        "#x { width: 100px; font-size: 20px; line-height: 1.5; }",
    );
    let tree = LayoutEngine::new(Viewport::new(800.0, 600.0))
        .layout(&document, &styles)
        .expect("layout");
    let text = tree
        .boxes()
        .iter()
        .find(|layout_box| layout_box.kind == BoxKind::Text)
        .expect("text box");
    // 5 ASCII chars * 0.6 * 20px = 60px; line height = 1.5 * 20 = 30px.
    assert_close(text.rect.width, 60.0);
    assert_close(text.rect.height, 30.0);
    let layout_box = tree
        .box_for_node(by_id(&document, "x"))
        .expect("box exists");
    assert_close(layout_box.rect.height, 30.0);
}

#[test]
fn layout_resource_limits_return_errors() {
    let (document, styles) = styled(
        "<!doctype html><body><div><span>one</span><span>two</span></div></body>",
        "",
    );
    let limits = LayoutLimits {
        max_boxes: 2,
        ..LayoutLimits::default()
    };
    let result = LayoutEngine::with_config(aegis_layout::LayoutConfig {
        viewport: Viewport::new(100.0, 100.0),
        limits,
    })
    .layout(&document, &styles);
    assert!(matches!(result, Err(LayoutError::LimitExceeded(_))));
}

#[test]
fn malformed_html_and_css_produce_a_tree_without_panics() {
    let (document, styles) = styled(
        "<div><span><b>text</b><p>broken<div>\
         <img style='width: weird; margin: -999999px'>\
         <div style='display:flex; flex: nope; width: calc(10px)'></div>",
        "}}} @media ((( { #x { width: 1e999px; display: ???; } \
         .a { color: ; display: block; }",
    );
    let tree = LayoutEngine::new(Viewport::new(320.0, 240.0))
        .layout(&document, &styles)
        .expect("malformed content still lays out");
    for layout_box in tree.boxes() {
        assert!(layout_box.rect.x.is_finite());
        assert!(layout_box.rect.y.is_finite());
        assert!(layout_box.rect.width.is_finite());
        assert!(layout_box.rect.height.is_finite());
        assert!(layout_box.rect.width >= 0.0);
        assert!(layout_box.rect.height >= 0.0);
    }
}

#[test]
fn formatted_whitespace_does_not_inflate_flex_or_grid_intrinsic_height() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\n  <div id=app>\n    <div id=side>Hi</div>\n    <div id=main>\n      <div class=card id=a></div>\n      <div class=card id=b></div>\n      <div class=card id=c></div>\n      <div class=card id=d></div>\n    </div>\n  </div>\n</body>",
        "#app { display: flex; width: 80px; height: 60px; } \
         #side { width: 20px; padding: 2px; font-size: 10px; line-height: 12px; } \
         #main { flex: 1 1 0; display: grid; grid-template-columns: 1fr 1fr; \
                 row-gap: 2px; column-gap: 2px; padding: 2px; } \
         .card { border: 1px solid black; } \
         #a, #b, #c, #d { height: 20px; }",
    );
    let app = rect_for(&document, &tree, "app");
    let side = rect_for(&document, &tree, "side");
    let main = rect_for(&document, &tree, "main");
    let c = rect_for(&document, &tree, "c");
    assert_close(app.height, 60.0);
    assert_close(side.height, 60.0);
    assert_close(main.height, 60.0);
    // Grid auto rows stretch to fill the 56px content height: rows are 27px
    // each with a 2px gap, so row two starts at 2 + 27 + 2 = 31.
    assert_close(c.y, 31.0);
}

#[test]
fn vertical_margins_collapse_through_parents_and_empty_blocks() {
    let html = "<!doctype html><body>\n<div id=outer>\n<p id=a></p>\n<div id=empty></div>\n\
                <p id=b></p>\n</div>\n</body>";
    let css = "p { margin: 16px 0; height: 10px; } #empty { margin: 20px 0; }";

    let (document, _styles, tree) = layout(html, css);
    // The 8px body margin and the first paragraph's margin become one.
    assert_rect(
        rect_for(&document, &tree, "outer"),
        Rect::new(8.0, 16.0, 784.0, 40.0),
    );
    assert_close(rect_for(&document, &tree, "a").y, 16.0);
    assert_close(rect_for(&document, &tree, "b").y, 46.0);
    assert_close(tree.document_height(), 72.0);

    // Padding keeps margins inside.
    let (document, _styles, tree) = layout(html, &format!("{css} #outer {{ padding: 1px; }}"));
    assert_close(rect_for(&document, &tree, "outer").y, 8.0);
    assert_close(rect_for(&document, &tree, "a").y, 25.0);
    assert_close(rect_for(&document, &tree, "outer").height, 74.0);

    // So does a flex item, whose estimated height must agree.
    let (document, _styles, tree) = layout(html, &format!("{css} body {{ display: flex; }}"));
    assert_close(rect_for(&document, &tree, "a").y, 24.0);
    assert_close(rect_for(&document, &tree, "outer").height, 72.0);
}

#[test]
fn max_width_limits_and_centers_blocks() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><div id=box></div><div id=wide></div></body>",
        "#box { max-width: 200px; margin: 0 auto; } #wide { max-width: 5000px; }",
    );
    let rect = rect_for(&document, &tree, "box");
    assert_close(rect.x, 300.0);
    assert_close(rect.width, 200.0);
    assert_close(rect_for(&document, &tree, "wide").width, 800.0);
}

#[test]
fn images_keep_their_natural_size_and_aspect_ratio() {
    let (document, styles) = styled(
        "<!doctype html><body style='margin:0'>\
         <img id=natural><img id=width style='width:200px'><img id=height height=50>\
         <div style='width:600px'><img id=limited style='max-width:50%'></div>\
         <img id=attributes width=400 height=100 style='max-width:100px;height:auto'>\
         <img id=stretched width=10 height=80>\
         <img id=missing><img id=pending width=40 height=20 style='width:80px;height:auto'>\
         <div id=row style='display:flex;width:200px'><img id=shrunk style='min-width:0'></div>\
         <div style='display:flex;width:200px'><img id=kept></div>\
         <div style='display:flex;flex-direction:column;width:80px'><img id=column></div>\
         <div style='display:grid;width:300px'><img id=cell style='max-width:100%'></div></body>",
        "",
    );
    let mut images = ImageSizes::new();
    for id in [
        "natural",
        "width",
        "height",
        "limited",
        "attributes",
        "stretched",
        "shrunk",
        "kept",
        "column",
        "cell",
    ] {
        let size = Size {
            width: 400.0,
            height: 100.0,
        };
        images.insert(by_id(&document, id), size);
    }
    let tree = LayoutEngine::new(Viewport::new(800.0, 600.0))
        .layout_with_images(&document, &styles, &SimpleTextShaper, &images)
        .expect("layout should succeed");

    for (id, width, height) in [
        ("natural", 400.0, 100.0),
        ("width", 200.0, 50.0),
        ("height", 200.0, 50.0),
        ("limited", 300.0, 75.0),
        ("attributes", 100.0, 25.0),
        ("stretched", 10.0, 80.0),
        ("missing", 300.0, 150.0),
        ("pending", 80.0, 40.0),
        ("shrunk", 200.0, 50.0),
        ("row", 200.0, 50.0),
        ("kept", 400.0, 100.0),
        ("column", 80.0, 20.0),
        ("cell", 300.0, 75.0),
    ] {
        let rect = rect_for(&document, &tree, id);
        assert!(
            (rect.width - width).abs() < 0.05 && (rect.height - height).abs() < 0.05,
            "{id}: {rect:?}"
        );
    }
}

#[test]
fn table_columns_follow_content_and_cells_share_row_heights() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><table id=t cellpadding=0>\
         <tr id=r1><td id=a><div style='width:100px;height:10px'></div>\
         <td id=b><div style='width:50px;height:40px'></div>\
         <tr><td id=c><div style='width:30px;height:20px'></div>\
         <td id=d><div style='width:80px;height:20px'></div></table>",
        "",
    );
    // 2px of border spacing around and between the columns.
    assert_rect(
        rect_for(&document, &tree, "t"),
        Rect::new(0.0, 0.0, 186.0, 66.0),
    );
    assert_rect(
        rect_for(&document, &tree, "a"),
        Rect::new(2.0, 2.0, 100.0, 40.0),
    );
    assert_rect(
        rect_for(&document, &tree, "b"),
        Rect::new(104.0, 2.0, 80.0, 40.0),
    );
    assert_rect(
        rect_for(&document, &tree, "d"),
        Rect::new(104.0, 44.0, 80.0, 20.0),
    );
    assert_rect(
        rect_for(&document, &tree, "r1"),
        Rect::new(2.0, 2.0, 182.0, 40.0),
    );
}

#[test]
fn table_cells_span_rows_and_columns() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <table id=t cellpadding=0 cellspacing=0 width=300>\
         <tr><td id=wide colspan=2 height=10><td id=tall rowspan=2 width=100>\
         <tr><td id=a width=50 height=30><td id=b>\
         <tr><td id=last colspan=0 height=5></table>",
        "",
    );
    let rect = |id| rect_for(&document, &tree, id);
    assert_rect(rect("wide"), Rect::new(0.0, 0.0, 200.0, 10.0));
    assert_rect(rect("tall"), Rect::new(200.0, 0.0, 100.0, 40.0));
    assert_rect(rect("a"), Rect::new(0.0, 10.0, 50.0, 30.0));
    assert_rect(rect("b"), Rect::new(50.0, 10.0, 150.0, 30.0));
    assert_rect(rect("last"), Rect::new(0.0, 40.0, 50.0, 5.0));
    assert_close(rect("t").height, 45.0);
}

#[test]
fn table_width_percentages_and_minimum_content() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <table id=t cellpadding=0 cellspacing=0 width='50%'>\
         <tr><td id=a width='25%'><td id=b></table>\
         <table id=small cellpadding=0 cellspacing=0 width=20>\
         <tr><td><div style='width:90px;height:5px'></div></table>\
         <table id=limited cellpadding=0 cellspacing=0 style='min-width:120px'>\
         <tr><td>x</table>",
        "",
    );
    let rect = |id| rect_for(&document, &tree, id);
    assert_close(rect("t").width, 400.0);
    assert_close(rect("a").width, 100.0);
    assert_close(rect("b").width, 300.0);
    assert_close(rect("small").width, 90.0);
    assert_close(rect("limited").width, 120.0);
}

#[test]
fn table_header_and_footer_groups_captions_and_alignment() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><center>\
         <table id=t cellpadding=0 cellspacing=0 width=200>\
         <caption id=cap style='height:15px'></caption>\
         <tfoot><tr><td id=foot height=10></tfoot>\
         <tr><td id=body height=20 align=right><div id=box style='width:50px;height:5px'></div>\
         <thead><tr><th id=head height=30></thead></table></center>",
        "",
    );
    let rect = |id| rect_for(&document, &tree, id);
    assert_rect(rect("cap"), Rect::new(300.0, 0.0, 200.0, 15.0));
    assert_rect(rect("head"), Rect::new(300.0, 15.0, 200.0, 30.0));
    assert_rect(rect("body"), Rect::new(300.0, 45.0, 200.0, 20.0));
    assert_rect(rect("foot"), Rect::new(300.0, 65.0, 200.0, 10.0));
    // `align` moves blocks, and cells center their content vertically.
    assert_rect(rect("box"), Rect::new(450.0, 52.5, 50.0, 5.0));
}

#[test]
fn collapsed_borders_are_shared_by_neighbors() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><table id=t>\
         <tr><td id=a><div></div><td id=b><div></div></table>",
        "table { border-collapse: collapse; border: 1px solid red }\
         td { border: 3px solid black; padding: 0 } #b { border-left: 5px solid blue }\
         div { width: 20px; height: 20px }",
    );
    let cell = |id| {
        tree.box_for_node(by_id(&document, id))
            .expect("cell has a box")
    };
    let (a, b) = (cell("a"), cell("b"));
    assert_eq!(a.kind, BoxKind::TableCell);
    assert_close(a.border.left, 3.0);
    // The wider border wins and is drawn once.
    assert_close(a.border.right, 5.0);
    assert_close(b.border.left, 0.0);
    let sources = a.border_sources.as_deref().expect("collapsed borders");
    assert_eq!(sources[1].node, by_id(&document, "b"));
    assert_eq!(sources[1].side, Side::Left);
    assert_close(rect_for(&document, &tree, "t").width, 51.0);
}

#[test]
fn misplaced_table_content_and_huge_spans_are_safe() {
    let html = "<!doctype html><body><div style='display:table'>text<b>bold</b>\
                <p style='display:table-cell'>cell</p></div>\
                <table><tr><td colspan=99999999 rowspan=99999999>x<td>y<tr></table>\
                <table></table><table><caption>only</table>\
                <span style='display:inline-table'>in <i>line</i></span>";
    let (_document, _styles, tree) = layout(html, "table { border-collapse: collapse }");
    let texts: Vec<&str> = tree
        .boxes()
        .iter()
        .filter_map(|layout_box| layout_box.text.as_deref())
        .collect();
    for word in ["text", "bold", "cell", "x", "y", "only", "in", "line"] {
        assert!(texts.contains(&word), "{word} is missing from {texts:?}");
    }
}

#[test]
fn list_items_have_markers() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><ul><li id=dot>a<ul><li>b</ul></ul>\
         <ol start=3><li>c<li value=9>d<li></ol><ol reversed type=A><li>e<li>f</ol>\
         <ul style='list-style:none'><li>g</ul>",
        "",
    );
    let texts: Vec<&str> = tree
        .boxes()
        .iter()
        .filter_map(|layout_box| layout_box.text.as_deref())
        .filter(|text| !text.chars().all(|ch| ch.is_ascii_lowercase()))
        .collect();
    let mut sorted = texts.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        ["10.", "3.", "9.", "A.", "B.", "\u{2022}", "\u{25e6}"],
        "in layout order: {texts:?}"
    );
    let item = tree
        .box_for_node(by_id(&document, "dot"))
        .expect("item has a box");
    let marker = item
        .children
        .iter()
        .filter_map(|&id| tree.get(id))
        .find(|child| child.text.is_some())
        .expect("marker");
    assert!(marker.rect.right() < item.rect.x);
}

#[test]
fn text_moves_with_its_box() {
    let (_document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'><p style='margin:0'>a</p>\
         <span style='display:inline-block'>b</span>",
        "",
    );
    let [a, b] = ["a", "b"].map(|word| {
        tree.boxes()
            .iter()
            .find(|layout_box| layout_box.text.as_deref() == Some(word))
            .expect("text box")
    });
    assert_close(b.baseline - b.rect.y, a.baseline - a.rect.y);
}

/// Boxes of an inline element, one per line.
fn inline_parts<'a>(document: &Document, tree: &'a LayoutTree, id: &str) -> Vec<&'a LayoutBox> {
    let node = by_id(document, id);
    tree.boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Inline && layout_box.node == Some(node))
        .collect()
}

fn text_rect(tree: &LayoutTree, text: &str) -> Rect {
    tree.boxes()
        .iter()
        .find(|layout_box| layout_box.text.as_deref() == Some(text))
        .expect("text box")
        .rect
}

#[test]
fn inline_edges_take_up_horizontal_space() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><div id=line>a<span id=s>bc</span>d</div>",
        "body { margin: 0; font-size: 10px } \
         #s { margin: 9px 3px; border: 1px solid; padding: 2px 5px }",
    );
    let parts = inline_parts(&document, &tree, "s");
    let [part] = parts[..] else {
        panic!("one line means one part: {parts:?}");
    };
    let text = text_rect(&tree, "bc");
    assert_rect(part.rect, Rect::new(9.0, text.y - 3.0, 24.0, 16.0));
    assert_close(text.x, 15.0);
    assert_close(text_rect(&tree, "d").x, 36.0);
    assert_close(rect_for(&document, &tree, "line").height, 12.0);
}

#[test]
fn inline_elements_wrap_into_parts() {
    let css = "body { margin: 0; font-size: 10px } span { padding: 0 5px }";
    let (document, _styles, tree) = layout(
        "<!doctype html><body><div style='width:24px'><span id=s>aa bb</span></div>\
         <div style='width:36px'>ccc <span id=t>dd</span></div>",
        css,
    );
    let parts = inline_parts(&document, &tree, "s");
    let [first, second] = parts[..] else {
        panic!("two lines mean two parts: {parts:?}");
    };
    assert_close(first.rect.width, 17.0);
    assert_close(first.padding.right, 0.0);
    assert_close(second.rect.x, 0.0);
    assert_close(second.rect.width, 17.0);
    assert_close(second.padding.left, 0.0);
    assert_close(text_rect(&tree, "bb").x, 0.0);

    // The padding moves to the next line together with the word.
    let parts = inline_parts(&document, &tree, "t");
    assert_eq!(parts.len(), 1);
    assert_close(parts[0].rect.x, 0.0);
    assert_close(parts[0].rect.width, 22.0);
}

#[test]
fn inline_edges_count_towards_the_content_width() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><div id=box>x <a>yy</a> <b></b> z</div>",
        "body { margin: 0; font-size: 10px } #box { display: inline-block } \
         a { padding: 0 4px } b { background: red }",
    );
    let rect = rect_for(&document, &tree, "box");
    assert_close(rect.width, 44.0);
    assert_close(rect.height, 12.0);
    assert_close(text_rect(&tree, "z").x, 38.0);
}

#[test]
fn drawings_get_their_shape_from_the_view_box() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><div style='width:100px'><svg id=fill viewBox='0 0 20 10'/></div>\
         <svg id=icon width=2em viewBox='0,0,20,10'></svg>\
         <svg id=plain width=30 height=7></svg>",
        "body { margin: 0; font-size: 10px }",
    );
    for (id, width, height) in [
        ("fill", 100.0, 50.0),
        ("icon", 20.0, 10.0),
        ("plain", 30.0, 7.0),
    ] {
        let rect = rect_for(&document, &tree, id);
        assert_close(rect.width, width);
        assert_close(rect.height, height);
    }
}

#[test]
fn chinese_wraps_between_characters_but_keeps_punctuation() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><div id=box>ab 中文字，好<b>啊</b></div>",
        "body { margin: 0; font-size: 10px } #box { width: 48px }",
    );
    let lines: Vec<_> = tree
        .boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Text)
        .filter_map(|layout_box| Some((layout_box.text.as_deref()?, layout_box.rect.y)))
        .collect();
    // "，" does not fit after "字" and takes it along.
    assert_eq!(
        lines,
        [("ab", 0.0), ("中文", 0.0), ("字，好", 12.0), ("啊", 12.0)]
    );
    assert_close(rect_for(&document, &tree, "box").height, 24.0);
}

#[test]
fn chinese_text_shrinks_to_its_widest_unbreakable_part() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><table><tr><td id=cell>中文字，好</td></tr></table>\
         <div><span id=box>中文 字</span></div>",
        "body { margin: 0; font-size: 10px } table { width: 1px; border-spacing: 0 } \
         td { padding: 0 } #box { display: inline-block }",
    );
    assert_close(rect_for(&document, &tree, "cell").width, 20.0);
    assert_close(rect_for(&document, &tree, "box").width, 36.0);
}

#[test]
fn text_of_both_directions_is_reordered() {
    let css = "body { margin: 0; font-size: 10px }";
    let (_document, _styles, tree) = layout("<!doctype html><body><p>x אב גד! y", css);
    for (text, x, rtl) in [
        ("x", 0.0, false),
        ("גד", 12.0, true),
        ("אב", 38.0, true),
        ("!", 58.0, false),
        ("y", 70.0, false),
    ] {
        assert_close(text_rect(&tree, text).x, x);
        let layout_box = tree
            .boxes()
            .iter()
            .find(|layout_box| layout_box.text.as_deref() == Some(text));
        assert_eq!(layout_box.map(|layout_box| layout_box.rtl), Some(rtl));
    }

    // Lines start on the right, but Latin text and numbers keep their order.
    let html = "<!doctype html><body><p dir=rtl>אב abc 12<br>ג";
    let (_document, _styles, tree) = layout(html, css);
    for (text, x) in [("אב", 780.0), ("abc", 738.0), ("12", 762.0), ("ג", 790.0)] {
        assert_close(text_rect(&tree, text).x, x);
    }
    let html = "<!doctype html><body><p dir=rtl style='text-align: end'>אב<p dir=rtl align=left>ג\
                <p><bdo dir=rtl>abc</bdo>";
    let (_document, _styles, tree) = layout(html, css);
    assert_close(text_rect(&tree, "אב").x, 0.0);
    assert_close(text_rect(&tree, "ג").x, 0.0);
    assert!(
        tree.boxes()
            .iter()
            .any(|layout_box| layout_box.text.as_deref() == Some("abc") && layout_box.rtl)
    );
}

#[test]
fn inline_elements_follow_the_order_of_their_text() {
    let css = "body { margin: 0; font-size: 10px } #s { padding: 0 3px 0 4px }";
    // The span is torn apart by the word after it.
    let html = "<!doctype html><body>a <span id=s>bc אב</span> גד";
    let (document, _styles, tree) = layout(html, css);
    let parts = inline_parts(&document, &tree, "s");
    let extents: Vec<_> = parts
        .iter()
        .map(|part| (part.rect.x.round(), part.rect.right().round()))
        .collect();
    assert_eq!(extents, [(12.0, 34.0), (60.0, 83.0)]);
    assert_close(text_rect(&tree, "bc").x, 16.0);
    assert_close(text_rect(&tree, "גד").x, 34.0);

    // With a direction of its own, it is separate from the text around it.
    let html = "<!doctype html><body>a <span id=s dir=rtl>bc אב</span> גד";
    let (document, _styles, tree) = layout(html, css);
    let parts = inline_parts(&document, &tree, "s");
    assert_eq!(parts.len(), 1);
    assert_close(parts[0].rect.x, 12.0);
    assert_close(parts[0].rect.right(), 57.0);
    assert_close(text_rect(&tree, "אב").x, 16.0);
    assert_close(text_rect(&tree, "bc").x, 42.0);
    assert_close(text_rect(&tree, "גד").x, 63.0);

    // Edges belong to the start and the end of a wrapped element.
    let html = "<!doctype html><body><div dir=rtl style='width: 24px'><span id=s>אב גד</span>";
    let (document, _styles, tree) = layout(html, css);
    let parts = inline_parts(&document, &tree, "s");
    assert_eq!(parts.len(), 2);
    assert_rect(parts[0].rect, Rect::new(1.0, 0.0, 23.0, 10.0));
    assert_rect(parts[1].rect, Rect::new(0.0, 12.0, 24.0, 10.0));
}

#[test]
fn arabic_letters_join_across_inline_elements() {
    let texts = |html: &str| -> Vec<String> {
        let html = format!("<!doctype html><body><p>{html}");
        let (_document, _styles, tree) = layout(&html, "");
        tree.boxes()
            .iter()
            .filter_map(|layout_box| layout_box.text.clone())
            .collect()
    };
    // The boxes are in the order of the screen.
    assert_eq!(
        texts("ب<a>م</a>صر"),
        ["\u{200d}صر", "\u{200d}م\u{200d}", "ب\u{200d}"]
    );
    // Not every letter joins the next one, and spaces and directions separate.
    assert_eq!(texts("و<a>م</a>"), ["م", "و"]);
    assert_eq!(texts("ب <a>م</a>"), ["م", "ب"]);
    assert_eq!(texts("ب<a dir=rtl>م</a>"), ["ب", "م"]);
    assert_eq!(texts("a<a>b</a>"), ["a", "b"]);
}

#[test]
fn blocks_start_on_the_right_in_right_to_left_text() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body dir=rtl><div id=a></div><div id=auto></div>\
         <div id=narrow><div id=wide></div></div><ol><li id=item>אב</ol>\
         <div id=abs></div><div id=static>אב</div>",
        "body { margin: 0; font-size: 10px } #a { width: 100px; margin: 0 10px 0 20px } \
         #auto { width: 100px; margin: 0 auto } #narrow { width: 50px } #wide { width: 80px } \
         #abs { position: absolute; width: 50px; left: 5px; right: 7px } \
         #static { position: absolute }",
    );
    for (id, x) in [
        ("a", 690.0),
        ("auto", 350.0),
        ("narrow", 750.0),
        ("wide", 720.0),
        ("item", 0.0),
        ("abs", 743.0),
        ("static", 780.0),
    ] {
        assert_close(rect_for(&document, &tree, id).x, x);
    }
    assert_close(rect_for(&document, &tree, "item").right(), 760.0);
    assert_close(text_rect(&tree, ".1").x, 766.0);
}

#[test]
fn columns_start_on_the_right_in_right_to_left_text() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body dir=rtl>\
         <table><col width=30><tr><td id=a1><td id=a2><td id=a3>\
           <tr><td id=b1 colspan=2><td id=b2></table>\
         <div id=row><i id=r1></i><i id=r2></i></div>\
         <div id=column><i id=c1></i></div>\
         <div id=grid><i id=g1></i><i id=g2></i></div>",
        "body { margin: 0; font-size: 10px } table { border-spacing: 0 } \
         td { padding: 0; width: 20px } i { display: block; width: 40px } #row, #column { display: flex } \
         #column { flex-direction: column; align-items: flex-start } \
         #grid { display: grid; grid-template-columns: 100px 200px }",
    );
    for (id, x, width) in [
        ("a1", 770.0, 30.0),
        ("a2", 750.0, 20.0),
        ("a3", 730.0, 20.0),
        ("b1", 750.0, 50.0),
        ("b2", 730.0, 20.0),
        ("r1", 760.0, 40.0),
        ("r2", 720.0, 40.0),
        ("c1", 760.0, 40.0),
        ("g1", 760.0, 40.0),
        ("g2", 660.0, 40.0),
    ] {
        let rect = rect_for(&document, &tree, id);
        assert_eq!((rect.x.round(), rect.width.round()), (x, width), "{id}");
    }
}

#[test]
fn collapsed_borders_follow_mirrored_columns() {
    let (document, _styles, tree) = layout(
        "<!doctype html><body><table dir=rtl><tr><td id=a>x<td id=b>y</table>",
        "body { margin: 0 } table { border-collapse: collapse } \
         #a { border-right: 6px solid } #b { border-left: 2px solid }",
    );
    let border = |id: &str| {
        let node = by_id(&document, id);
        tree.box_for_node(node).expect("cell").border
    };
    assert!(border("a").right > 0.0 && border("a").left == 0.0);
    assert!(border("b").left > 0.0 && border("b").right == 0.0);
}

/// The text of each line, in order.
fn lines(tree: &LayoutTree) -> Vec<String> {
    let mut lines: Vec<(f32, String)> = Vec::new();
    for text_box in tree.boxes().iter().filter(|b| b.kind == BoxKind::Text) {
        let text = text_box.text.as_deref().unwrap_or_default();
        match lines.last_mut() {
            Some((y, line)) if *y == text_box.rect.y => {
                line.push('|');
                line.push_str(text);
            }
            _ => lines.push((text_box.rect.y, text.to_owned())),
        }
    }
    lines.into_iter().map(|(_, line)| line).collect()
}

#[test]
fn white_space_decides_on_spaces_and_wrapping() {
    // Every character is 6px wide.
    let css = "body { margin: 0; font-size: 10px } #x { width: 40px }";
    let text = "ab  cd\n  ef gh";
    for (white_space, expected) in [
        ("normal", vec!["ab|cd", "ef|gh"]),
        ("nowrap", vec!["ab cd ef gh"]),
        ("pre", vec!["ab  cd", "  ef gh"]),
        ("pre-wrap", vec!["ab  cd", "  ef ", "gh"]),
        ("pre-line", vec!["ab|cd", "ef|gh"]),
    ] {
        let html = format!("<div id=x style='white-space: {white_space}'>{text}</div>");
        let (_, _, tree) = layout(&html, css);
        assert_eq!(lines(&tree), expected, "{white_space}");
    }

    // The first line feed in `<pre>` is dropped, and the last one adds no line.
    let html = "<pre id=x>\na\n\n\tb\n</pre><p id=y>c</p>";
    let (document, _, tree) = layout(html, "pre, p { margin: 0; font-size: 10px }");
    assert_eq!(lines(&tree), ["a", "        b", "c"]);
    let line_height = rect_for(&document, &tree, "y").height;
    assert_close(rect_for(&document, &tree, "x").height, 3.0 * line_height);
}

#[test]
fn text_only_wraps_where_it_can() {
    let css = "body { margin: 0; font-size: 10px } #x { width: 60px }";
    for (html, expected) in [
        // What is not separated by a space moves to the next line together.
        ("aaaa bbb<b>ccc</b>", vec!["aaaa", "bbb|ccc"]),
        ("aaaa bbb<i>ccc</i>.", vec!["aaaa", "bbb|ccc|."]),
        (
            "aaaa <nobr>b b <b>c c</b></nobr> d",
            vec!["aaaa", "b b|c c|d"],
        ),
        ("aaaaaaa<wbr>bbbbbb", vec!["aaaaaaa", "bbbbbb"]),
        ("aaaaaa <b>中</b>中中中", vec!["aaaaaa|中", "中中中"]),
        // Too long for any line.
        ("aaaaaaaa<b>bbbbb</b>", vec!["aaaaaaaa", "bbbbb"]),
        ("<nobr>aaaaaaaa<b>bbbbb</b></nobr>", vec!["aaaaaaaa|bbbbb"]),
    ] {
        let (_, _, tree) = layout(&format!("<div id=x>{html}</div>"), css);
        assert_eq!(lines(&tree), expected, "{html}");
    }

    // The narrowest width of a cell is that of its longest unbreakable part.
    let html = "<table style='width: 1px' cellspacing=0 cellpadding=0>
        <tr><td id=a>aa bbb<b>ccc</b><td id=b nowrap>aa bb<tr><td><td><pre>a\nbbb b</pre></table>";
    let (document, _, tree) = layout(html, "table { font-size: 10px } pre { font-size: 10px }");
    assert_close(rect_for(&document, &tree, "a").width, 36.0);
    assert_close(rect_for(&document, &tree, "b").width, 30.0);
}

#[test]
fn box_sizing_includes_padding_and_border() {
    let css = "body { margin: 0 } * { box-sizing: border-box }
        #a { width: 100px; height: 50px; padding: 10px; border: 2px solid }
        #b { width: 20px; height: 10px; padding: 15px }
        #c { width: 50%; min-width: 90px; max-height: 40px; padding: 5px }
        #d { height: 100px }
        #row { display: flex; width: 300px }
        #row div { flex: 0 0 100px; padding: 10px }";
    let html = "<div id=a></div><div id=b></div><div id=c><div id=d></div></div>
        <div id=row><div id=e></div></div>
        <table cellspacing=0 cellpadding=0><tr><td id=f style='width: 60px; padding: 10px'></table>";
    let (document, _styles, tree) = layout_with(html, css, 160.0, 400.0);
    let rect = |id| rect_for(&document, &tree, id);
    assert_rect(rect("a"), Rect::new(0.0, 0.0, 100.0, 50.0));
    // Padding and border are always there.
    assert_rect(rect("b"), Rect::new(0.0, 50.0, 30.0, 30.0));
    assert_rect(rect("c"), Rect::new(0.0, 80.0, 90.0, 40.0));
    assert_close(rect("d").width, 80.0);
    assert_close(rect("e").width, 100.0);
    assert_close(rect("f").width, 60.0);
}

#[test]
fn calculated_sizes_follow_their_container() {
    let css = "body { margin: 0; font-size: 10px }
        #a { width: calc(100% - 40px); margin-left: calc(10% + 5px); height: 10px }
        #b { width: min(100%, 120px); height: 10px }
        #c { position: absolute; left: calc(50% - 20px); top: 0; width: 40px; height: 5px }
        #grid { display: grid; grid-template-columns: calc(25% + 10px) 1fr }";
    let html = "<div id=a></div><div id=b></div><div id=c></div>
        <div id=grid><div id=d></div><div id=e></div></div>";
    let (document, _styles, tree) = layout_with(html, css, 200.0, 300.0);
    let rect = |id| rect_for(&document, &tree, id);
    assert_rect(rect("a"), Rect::new(25.0, 0.0, 160.0, 10.0));
    assert_close(rect("b").width, 120.0);
    assert_close(rect("c").x, 80.0);
    assert_close(rect("d").width, 60.0);
    assert_close(rect("e").width, 140.0);
}

#[test]
fn heights_are_limited() {
    // The page is as high as the window, and the footer is at its end.
    let css = "body { margin: 0; min-height: 300px; display: flex; flex-direction: column }
        main { flex: 1 } header, footer { height: 20px }
        #center { min-height: 60px; display: flex; align-items: center; justify-content: center }
        #small { width: 10px; height: 10px }
        #grid { display: grid; min-height: 50px }";
    let html = "<body><header></header><main id=main>
        <div id=center><div id=small></div></div><div id=grid><div id=cell></div></div>
        </main><footer id=footer></footer>";
    let (document, _styles, tree) = layout_with(html, css, 100.0, 300.0);
    let rect = |id| rect_for(&document, &tree, id);
    assert_rect(rect("main"), Rect::new(0.0, 20.0, 100.0, 260.0));
    assert_close(rect("footer").y, 280.0);
    assert_rect(rect("small"), Rect::new(45.0, 45.0, 10.0, 10.0));
    assert_close(rect("cell").height, 50.0);

    // Images that are too high keep their shape.
    let html =
        "<img id=x width=200 height=100 style='width: auto; height: auto; max-height: 20px'>";
    let (document, _, tree) = layout(html, "img { display: block }");
    let image = rect_for(&document, &tree, "x");
    assert_close(image.height, 20.0);
}

#[test]
fn flex_items_respect_their_limits() {
    let css = "body { margin: 0; font-size: 10px } .row { display: flex; width: 200px }
        .row div { flex: 1 1 0 } #b { max-width: 30px } #c { min-width: 100px }
        #cards { flex-wrap: wrap } #cards div { min-width: 90px }
        #d { white-space: nowrap }";
    let html = "<div class=row><div id=a></div><div id=b></div><div id=c></div></div>
        <div class=row><div id=d>123456 890</div><div id=e></div></div>
        <div class=row id=cards><div id=f>x</div><div id=g></div><div id=h>x</div></div>";
    let (document, _, tree) = layout(html, css);
    let rect = |id| rect_for(&document, &tree, id);
    assert_close(rect("a").width, 70.0);
    assert_close(rect("b").width, 30.0);
    assert_close(rect("c").width, 100.0);
    assert_close(rect("d").width, 100.0);
    // Cards that no longer fit wrap instead of getting narrower.
    assert_close(rect("f").width, 100.0);
    assert_close(rect("h").width, 200.0);
    assert!(rect("h").y > rect("g").y);

    // Text that nobody can shorten is not squeezed.
    let html = "<div class=row><p id=x>1234567890123456789012345</p><p id=y>ab ab ab</p></div>";
    let (document, _, tree) = layout(html, css);
    assert_close(rect_for(&document, &tree, "x").width, 150.0);
    assert_close(rect_for(&document, &tree, "y").width, 48.0);
}

#[test]
fn flex_and_grid_heights_come_from_the_real_layout() {
    // Words of different lengths leave gaps at the end of the lines, so that
    // the height does not follow from the total width of the text.
    let text = "aaaaaa bbbbbb cccccc dddddd";
    let css = "body { margin: 0; font-size: 10px } p { margin: 0 }
        .row { display: flex; width: 60px } .grid { display: grid; width: 60px }
        .column { display: flex; flex-direction: column; width: 60px }";
    for class in ["row", "grid", "column"] {
        let html = format!(
            "<div class={class} id=x><p id=p>{text}</p></div><div id=y>x</div>
             <div style='width: 60px' id=z>{text}</div>"
        );
        let (document, _, tree) = layout(&html, css);
        let rect = |id| rect_for(&document, &tree, id);
        assert_close(rect("p").height, rect("z").height);
        assert_close(rect("y").y, rect("z").height);
    }

    // Deeply nested containers do not take exponential time.
    let depth = 20;
    let html = format!(
        "{}{text}{}",
        "<div class=row><div class=grid><div class=column>".repeat(depth),
        "</div></div></div>".repeat(depth)
    );
    let (_, _, tree) = layout(
        &html,
        "div { flex: 1 } .row { display: flex }
        .grid { display: grid } .column { display: flex; flex-direction: column }",
    );
    assert_eq!(lines(&tree).len(), 1);
}

#[test]
fn grid_columns_adapt_to_their_content() {
    let css = "body { margin: 0; font-size: 10px } #x { display: grid; width: 120px }";
    let widths = |columns: &str, a: &str, b: &str| {
        let html = format!(
            "<div id=x style='grid-template-columns: {columns}'><div id=a>{a}</div>
             <div id=b>{b}</div></div>"
        );
        let (document, _, tree) = layout(&html, css);
        ["a", "b"].map(|id| rect_for(&document, &tree, id).width.round())
    };
    let long = "aaaaa aaaaa aaaaa aaaaa aaaaa aaaaa";
    // Text wraps instead of making the grid too wide.
    assert_eq!(widths("auto auto", long, "bb"), [108.0, 12.0]);
    assert_eq!(widths("auto auto", "aa", "bb"), [60.0, 60.0]);
    assert_eq!(widths("auto 1fr", "aa", long), [12.0, 108.0]);
    assert_eq!(widths("1fr 1fr", long, "bb"), [60.0, 60.0]);
    // Words that are too long still get the space they need.
    assert_eq!(widths("1fr 1fr", "aaaaaaaaaaaaaaa", "bb"), [90.0, 30.0]);
    assert_eq!(widths("min-content 1fr", long, "bb"), [30.0, 90.0]);
    assert_eq!(widths("1fr 3fr", "", ""), [30.0, 90.0]);
}

/// Each character is 6px wide, and each line 12px high.
const FLOAT_CSS: &str = "body, p { margin: 0 } body { font-size: 10px; line-height: 12px }
    #x { width: 120px } .l { float: left } .r { float: right }
    .s { width: 40px; height: 20px }";

fn lines_with_x(tree: &LayoutTree) -> Vec<(f32, f32)> {
    let boxes = tree.boxes().iter();
    boxes
        .filter(|layout_box| layout_box.kind == BoxKind::Line)
        .map(|line| (line.rect.x, line.rect.width))
        .collect()
}

#[test]
fn text_flows_around_floating_boxes() {
    let text = "aaaa bbbb cccc dddd eeee ffff gggg";
    let html = format!("<div id=x><div class='l s' id=a></div>{text}</div>");
    let (document, _, tree) = layout(&html, FLOAT_CSS);
    assert_rect(
        rect_for(&document, &tree, "a"),
        Rect::new(0.0, 0.0, 40.0, 20.0),
    );
    assert_eq!(lines(&tree), ["aaaa|bbbb", "cccc|dddd", "eeee|ffff|gggg"]);
    assert_eq!(
        lines_with_x(&tree),
        [(40.0, 80.0), (40.0, 80.0), (0.0, 120.0)]
    );

    // Blocks keep their width, only their lines get shorter.
    let html = format!("<div id=x><div class='r s' id=a></div><p id=p>{text}</p></div>");
    let (document, _, tree) = layout(&html, FLOAT_CSS);
    assert_close(rect_for(&document, &tree, "a").x, 80.0);
    assert_rect(
        rect_for(&document, &tree, "p"),
        Rect::new(0.0, 0.0, 120.0, 36.0),
    );
    assert_eq!(
        lines_with_x(&tree),
        [(0.0, 80.0), (0.0, 80.0), (0.0, 120.0)]
    );

    // A box in the middle of a line fits next to the text or goes below it.
    let html = "<div id=x>aaaa <span class='l s' id=a></span>bbbb cccccccccccc</div>";
    let (document, _, tree) = layout(html, FLOAT_CSS);
    assert_close(rect_for(&document, &tree, "a").y, 0.0);
    assert_eq!(lines(&tree), ["aaaa|bbbb", "cccccccccccc"]);
    let html = "<div id=x>aaaa bbbb cccc <span class='l s' id=a></span>dddddd</div>";
    let (document, _, tree) = layout(html, FLOAT_CSS);
    assert_close(rect_for(&document, &tree, "a").y, 12.0);
    assert_eq!(lines_with_x(&tree), [(0.0, 120.0), (40.0, 80.0)]);

    // A word that is too long for the space goes below the box.
    let html = "<div id=x><div class='l s'></div>aaaaaaaaaaaaaaaaaa</div>";
    let (_, _, tree) = layout(html, FLOAT_CSS);
    assert_eq!(lines_with_x(&tree), [(0.0, 120.0)]);
    assert_close(text_rect(&tree, "aaaaaaaaaaaaaaaaaa").y, 20.0);
}

#[test]
fn floating_boxes_stand_next_to_each_other() {
    let css = format!("{FLOAT_CSS} #c {{ height: 30px }} #e {{ clear: left }}");
    let html = "<div id=x><div class='l s' id=a></div><div class='r s' id=b></div>
        <div class='l s' id=c></div><div class='l s' id=d></div><div class='l s' id=e></div>
        <div class='l' id=f>ab cd</div></div>";
    let (document, _, tree) = layout(html, &css);
    let place = |id| {
        let rect = rect_for(&document, &tree, id);
        (rect.x, rect.y)
    };
    assert_eq!(place("a"), (0.0, 0.0));
    assert_eq!(place("b"), (80.0, 0.0));
    assert_eq!(place("c"), (40.0, 0.0));
    // The next one fits below "b", but not to the left of "c", which is taller.
    assert_eq!(place("d"), (80.0, 20.0));
    assert_eq!(place("e"), (0.0, 40.0));
    // Without a width, a box is as wide as its content.
    assert_rect(
        rect_for(&document, &tree, "f"),
        Rect::new(40.0, 40.0, 30.0, 12.0),
    );
}

#[test]
fn elements_can_enclose_or_clear_floating_boxes() {
    let float = "<div class='l s'></div>";
    let css = format!(
        "{FLOAT_CSS} .fix:after {{ content: ''; display: table; clear: both }}
         .margin {{ margin-bottom: 7px }}"
    );
    for (html, height, next) in [
        // Floating boxes do not add to the height of a block.
        (format!("<div id=a>{float}</div>"), 0.0, 0.0),
        (
            format!("<div id=a style='overflow: hidden'>{float}</div>"),
            20.0,
            20.0,
        ),
        (
            format!("<div id=a style='display: flow-root'>{float}</div>"),
            20.0,
            20.0,
        ),
        (
            format!("<div id=a class='fix margin'>{float}</div>"),
            20.0,
            27.0,
        ),
        (
            format!("<div id=a class=margin>{float}<div style='clear: both'></div></div>"),
            20.0,
            27.0,
        ),
        (format!("<table id=a><tr><td>{float}</table>"), 26.0, 26.0),
    ] {
        let html = format!("{html}<p id=b>x</p>");
        let (document, _, tree) = layout(&html, &css);
        assert_close(rect_for(&document, &tree, "a").height, height);
        assert_close(rect_for(&document, &tree, "b").y, next);
    }

    let html = format!(
        "{float}<p id=a style='clear: right'>x</p><p id=b style='clear: left; margin-top: 9px'>x</p>
         {float}y<br clear=all><b id=c style='padding: 1px'>z</b>"
    );
    let (document, _, tree) = layout(&html, &css);
    assert_close(rect_for(&document, &tree, "a").y, 0.0);
    assert_close(rect_for(&document, &tree, "b").y, 21.0);
    assert_close(text_rect(&tree, "y").x, 40.0);
    assert_close(text_rect(&tree, "z").y, 53.0);
}

#[test]
fn enclosing_blocks_stand_beside_floating_boxes() {
    let css = format!(
        "{FLOAT_CSS} #a {{ overflow: hidden; margin-left: 10px }} #b {{ width: 100px; height: 5px;
         overflow: hidden }} table {{ border-spacing: 0 }} td {{ padding: 0 }}"
    );
    let html = "<div id=x><div class='l s'></div><div id=a>aaaa bbbb cccc</div><div id=b></div>
        </div>";
    let (document, _, tree) = layout(html, &css);
    // The margin lies below the floating box.
    assert_rect(
        rect_for(&document, &tree, "a"),
        Rect::new(40.0, 0.0, 80.0, 24.0),
    );
    assert_close(rect_for(&document, &tree, "b").y, 24.0);

    let html = "<div id=x><div class='l s'></div><div id=b></div></div>";
    let (document, _, tree) = layout(html, &css);
    // It does not fit, and so it goes below.
    assert_rect(
        rect_for(&document, &tree, "b"),
        Rect::new(0.0, 20.0, 100.0, 5.0),
    );

    // The second box starts lower, but still beside the table.
    let html = "<div id=x><div class='r s'></div>
        <div class='r s' style='clear: right; width: 60px'></div>
        <table id=t><tr><td>aa bb cc dd ee ff gg hh ii jj kk</table></div>";
    let (document, _, tree) = layout(html, &css);
    let table = rect_for(&document, &tree, "t");
    assert_close(table.y, 0.0);
    assert!(table.right() <= 60.0, "{table:?}");
}

#[test]
fn floating_boxes_affect_the_width_of_their_container() {
    let css = format!("{FLOAT_CSS} .i {{ display: inline-block }}");
    let html = "<div class=i id=a><div class='l s'></div><div class='l s'></div></div><br>
        <div class=i id=b><div class='l s'></div><p>aaaaa</p></div><br>
        <div class=i id=c><div class='l s'></div><p style='clear: both'>aaaaa</p></div>";
    let (document, _, tree) = layout(html, &css);
    assert_close(rect_for(&document, &tree, "a").width, 80.0);
    assert_close(rect_for(&document, &tree, "a").height, 20.0);
    assert_close(rect_for(&document, &tree, "b").width, 70.0);
    assert_close(rect_for(&document, &tree, "c").width, 40.0);

    // In right-to-left text, lines start at the right of the space that is left.
    let html = "<div id=x dir=rtl><div class='r s'></div>ab</div>";
    let (_, _, tree) = layout(html, &css);
    assert_close(text_rect(&tree, "ab").right(), 80.0);
}

#[test]
fn many_floating_boxes_are_fast() {
    let html = format!(
        "<div style='float: left; width: 1px; height: 1000000px'></div>{}<p id=x>end</p>",
        "<div class='l s'>a b</div>".repeat(20_000)
    );
    let (document, _, tree) = layout(&html, FLOAT_CSS);
    // 19 boxes fit into each row.
    assert_close(rect_for(&document, &tree, "x").y, 0.0);
    let last = tree.boxes().iter().rfind(|it| it.floating);
    assert_close(last.expect("floating box").rect.y, 20.0 * 1052.0);
}

#[test]
fn translations_move_boxes_after_layout() {
    let html = "<body style='margin:0'><div id=a><div id=b></div></div><div id=c></div>";
    let css = "div { height: 20px } #a { width: 200px; transform: translate(50%, -100%) }
        #b { width: 10px; translate: 5px; transform: translateY(calc(50% + 1px)) }";
    let (document, _, tree) = layout(html, css);
    assert_rect(
        rect_for(&document, &tree, "a"),
        Rect::new(100.0, -20.0, 200.0, 20.0),
    );
    assert_rect(
        rect_for(&document, &tree, "b"),
        Rect::new(105.0, -9.0, 10.0, 20.0),
    );
    assert_rect(
        rect_for(&document, &tree, "c"),
        Rect::new(0.0, 20.0, 800.0, 20.0),
    );

    // Centering an absolutely positioned box.
    let css = "div { height: 20px } #a { position: relative; width: 200px }
        #b { position: absolute; left: 50%; top: 50%; width: 40px;
             transform: translate(-50%, -50%) }";
    let (document, _, tree) = layout(html, css);
    assert_rect(
        rect_for(&document, &tree, "b"),
        Rect::new(80.0, 0.0, 40.0, 20.0),
    );
}

#[test]
fn transformed_elements_contain_positioned_descendants() {
    let html = "<body style='margin:0'><div id=a><div id=b></div><div id=c></div></div>";
    let css = "#a { margin-left: 50px; width: 200px; height: 20px; transform: translate(10px, 0) }
        #b { position: absolute } #c { position: fixed } #b, #c { right: 0; width: 5px }";
    let (document, _, tree) = layout(html, css);
    assert_close(rect_for(&document, &tree, "b").right(), 260.0);
    assert_close(rect_for(&document, &tree, "c").right(), 260.0);
    let (document, _, tree) = layout(html, &format!("{css} #a {{ transform: none }}"));
    assert_close(rect_for(&document, &tree, "b").right(), 800.0);
    assert_close(rect_for(&document, &tree, "c").right(), 800.0);
}

#[test]
fn widths_can_depend_on_the_content() {
    // Each character is as wide as in any other box with the same text.
    let html =
        "<!doctype html><body><div id=icon><div id=menu><p>one three</p><p>two</p></div></div>
        <p><span id=long>one three</span><br><span id=word>three</span></p>
        <div id=max>one three</div><div id=min>one three</div><div id=fit>one three</div>
        <div id=narrow><div id=full>one three</div></div>
        <div id=limit>one three</div><div id=outer><div id=inner>one three</div></div>
        <table id=table><tr><td>x</table>";
    let css = "body, p { margin: 0 } span { display: inline-block } #icon { position: relative; width: 20px }
        #menu { position: absolute; width: max-content; max-width: 500px; padding: 4px;
                box-sizing: border-box }
        #max, #inner { width: max-content } #min { width: min-content }
        #fit, #full { width: fit-content } #narrow { width: 10px }
        #limit { width: 1px; min-width: max-content; height: max-content }
        #outer { width: max-content; padding: 0 3px } #table { width: max-content }";
    let (document, _, tree) = layout(html, css);
    let width = |id| rect_for(&document, &tree, id).width;
    let (long, word) = (width("long"), width("word"));
    assert!(long > word && word > 10.0);
    assert_close(width("menu"), long + 8.0);
    assert_close(width("max"), long);
    assert_close(width("min"), word);
    assert_close(width("fit"), long);
    assert_close(width("full"), 10.0);
    assert_close(width("limit"), long);
    assert_close(width("outer"), long + 6.0);
    assert!(width("table") < long);
    let height = |id| rect_for(&document, &tree, id).height;
    assert_close(height("limit"), height("max"));
    assert_close(height("min"), 2.0 * height("max"));
}

#[test]
fn positioned_elements_without_offsets_stay_where_they_were() {
    let css = "body, p { margin: 0; font-size: 10px } #box { position: relative; padding: 7px }
        #field { height: 30px; margin-bottom: 4px } i { position: absolute; width: 20px; height: 6px }
        .block { display: block } .right { text-align: right } .center { text-align: center }";
    let place = |content: &str, style: &str| {
        let html = format!("<!doctype html><body><div id=box style='{style}'>{content}</div>");
        let (document, _, tree) = layout(&html, css);
        let rect = rect_for(&document, &tree, "a");
        (rect.x, rect.y)
    };
    let assert_place = |content: &str, style: &str, (x, y): (f32, f32)| {
        let place = place(content, style);
        assert!(
            (place.0 - x).abs() <= 0.05 && (place.1 - y).abs() <= 0.05,
            "{content} {style}: {place:?}"
        );
    };

    // A menu below a field, also if the box around it moves.
    let field = "<div id=field></div><i id=a class=block></i><div id=field></div>";
    assert_place(field, "", (7.0, 41.0));
    assert_place(field, "margin-top: 10px; top: 5px; left: 3px", (10.0, 56.0));
    assert_place("<div id=field></div><p><i id=a></i></p>", "", (7.0, 41.0));
    // One offset does not affect the other direction, and margins still count.
    let menu = "<div id=field></div><i id=a class=block style='left: 0; margin: 2px'></i>";
    assert_place(menu, "", (2.0, 43.0));

    // On a line, and below it for a block.
    let (x, y) = place("<span>one</span><i id=a></i> two", "");
    let html = "<!doctype html><body><div id=box><span>one</span> two</div>";
    let text = text_rect(&layout(html, css).2, "one");
    assert_close(x, text.right());
    assert!(x > 8.0 && (y - 7.0).abs() <= 0.05);
    let (x, y) = place("one<i id=a class=block></i> two", "");
    assert_close(x, 7.0);
    assert!(y >= 17.0);
    assert_place("<i id=a></i>", "text-align: center", (400.0, 7.0));
    assert_place("<i id=a class=block></i>", "direction: rtl", (773.0, 7.0));

    // A flex or grid container aligns it as its only item.
    let two = "<i id=a></i><p style='height: 26px; width: 30px'></p>";
    assert_place(two, "display: flex", (7.0, 7.0));
    let center = "display: flex; align-items: center; justify-content: center";
    assert_place(two, center, (390.0, 17.0));
    let end = "display: flex; flex-direction: row-reverse; align-items: flex-end";
    assert_place(two, end, (773.0, 27.0));
    assert_place(two, "display: grid; align-items: center", (7.0, 17.0));

    // Table cells move their content.
    let cell = "<table cellspacing=0 cellpadding=0><tr><td height=46><i id=a class=block></i>\
        <p style='height: 6px'></p></table>";
    assert_place(cell, "", (7.0, 27.0));
}

#[test]
fn positioned_elements_keep_their_longest_word() {
    let (document, _, tree) = layout(
        "<!doctype html><body><div id=box><i id=a>one three</i></div><b id=word>three</b>",
        "body { margin: 0 } #box { position: relative; width: 10px } #word { float: left }
         #a { position: absolute; font-weight: bold }",
    );
    let width = |id| rect_for(&document, &tree, id).width;
    assert!(width("word") > 10.0);
    assert_close(width("a"), width("word"));
}

#[test]
fn boxes_can_have_a_shape() {
    let size = |css: &str, content: &str| {
        let html = format!("<!doctype html><body style='margin:0'><div id=a>{content}</div>");
        let (document, _, tree) = layout(&html, &format!("#a {{ {css} }} p {{ margin: 0 }}"));
        let rect = rect_for(&document, &tree, "a");
        (rect.width, rect.height)
    };
    assert_eq!(size("aspect-ratio: 2", ""), (800.0, 400.0));
    assert_eq!(size("aspect-ratio: 16/9; width: 160px", ""), (160.0, 90.0));
    assert_eq!(size("aspect-ratio: 2; height: 50px", ""), (100.0, 50.0));
    let both = "aspect-ratio: 2; width: 30px; height: 50px";
    assert_eq!(size(both, ""), (30.0, 50.0));
    let limited = "aspect-ratio: 1; width: 90px; max-height: 40px";
    assert_eq!(size(limited, ""), (90.0, 40.0));
    let inline = "aspect-ratio: 2; height: 50px; display: inline-block";
    assert_eq!(size(inline, ""), (100.0, 50.0));
    let float = "aspect-ratio: 2; height: 50px; float: right";
    assert_eq!(size(float, ""), (100.0, 50.0));

    // What the ratio includes depends on `box-sizing`, but not with `auto`.
    let padded = "padding: 10px; width: 100px; aspect-ratio:";
    assert_eq!(size(&format!("{padded} 2"), ""), (120.0, 70.0));
    let padded = format!("box-sizing: border-box; {padded}");
    assert_eq!(size(&format!("{padded} 2"), ""), (100.0, 50.0));
    assert_eq!(size(&format!("{padded} auto 2"), ""), (100.0, 60.0));

    // It grows with its content unless it is told otherwise.
    let high = "<p style='height:50px'></p>";
    let square = "aspect-ratio: 1; width: 20px;";
    assert_eq!(size(square, high), (20.0, 50.0));
    assert_eq!(
        size(&format!("{square} overflow: hidden"), high),
        (20.0, 20.0)
    );
    assert_eq!(size(&format!("{square} min-height: 0"), high), (20.0, 20.0));

    // Percentages inside refer to it.
    let html = "<!doctype html><div style='width:160px;aspect-ratio:16/9'>\
                <p id=a style='height:50%;margin:0'></p></div>";
    let (document, _, tree) = layout(html, "");
    assert_close(rect_for(&document, &tree, "a").height, 45.0);
}

#[test]
fn items_and_positioned_boxes_can_have_a_shape() {
    let (document, styles) = styled(
        "<!doctype html><body><div class=row style='width:300px'>\
         <i id=third></i><i></i><i></i></div>\
         <div class=row style='height:60px'><b id=thumb></b><img id=photo></div>\
         <div id=grid><i id=cell></i><i id=flat style='aspect-ratio:2'></i></div>\
         <div id=box><img id=cover style='width:100%;height:100%'><img id=middle>\
         <s id=wide style='inset:0'></s><s id=high style='top:0;bottom:0;aspect-ratio:1/2'></s>\
         <u id=center></u></div></body>",
        "body { margin: 0 } .row { display: flex } i { flex: 1; aspect-ratio: 1 } \
         b { aspect-ratio: 2 } #grid { display: grid; width: 300px; \
         grid-template-columns: 1fr 1fr } #box { position: relative; width: 200px; height: 300px } \
         #box * { position: absolute } #box img { inset: 0; margin: auto } s { aspect-ratio: 1 } \
         u { inset: 10px 20px 30px 40px; margin: auto; width: 40px; height: 60px }",
    );
    let mut images = ImageSizes::new();
    for (id, width, height) in [
        ("photo", 400.0, 100.0),
        ("cover", 400.0, 100.0),
        ("middle", 40.0, 20.0),
    ] {
        images.insert(by_id(&document, id), Size { width, height });
    }
    let tree = LayoutEngine::new(Viewport::new(800.0, 600.0))
        .layout_with_images(&document, &styles, &SimpleTextShaper, &images)
        .expect("layout should succeed");
    let top = |id| rect_for(&document, &tree, id).y;
    let (grid, frame) = (top("grid"), top("box"));
    assert_close(grid, 160.0);
    assert_close(frame, 310.0);
    for (id, x, y, width, height) in [
        ("third", 0.0, 0.0, 100.0, 100.0),
        ("thumb", 0.0, 100.0, 120.0, 60.0),
        ("photo", 120.0, 100.0, 240.0, 60.0),
        ("cell", 0.0, grid, 150.0, 150.0),
        ("flat", 150.0, grid, 150.0, 75.0),
        ("cover", 0.0, frame, 200.0, 300.0),
        ("middle", 80.0, frame + 140.0, 40.0, 20.0),
        ("wide", 0.0, frame, 200.0, 200.0),
        ("high", 0.0, frame, 150.0, 300.0),
        ("center", 90.0, frame + 110.0, 40.0, 60.0),
    ] {
        assert_eq!(
            rect_for(&document, &tree, id),
            Rect::new(x, y, width, height),
            "{id}"
        );
    }
}

#[test]
fn images_can_get_another_shape() {
    let (document, styles) = styled(
        "<!doctype html><body><img id=own style='aspect-ratio:auto 1'>\
         <img id=styled style='aspect-ratio:1'><img id=missing style='aspect-ratio:auto 1'>\
         <img id=high style='aspect-ratio:1/2;width:auto;height:50px'></body>",
        "img { display: block; width: 40px }",
    );
    let mut images = ImageSizes::new();
    for id in ["own", "styled", "high"] {
        let size = Size {
            width: 400.0,
            height: 100.0,
        };
        images.insert(by_id(&document, id), size);
    }
    let tree = LayoutEngine::new(Viewport::new(800.0, 600.0))
        .layout_with_images(&document, &styles, &SimpleTextShaper, &images)
        .expect("layout should succeed");
    for (id, width, height) in [
        ("own", 40.0, 10.0),
        ("styled", 40.0, 40.0),
        ("missing", 40.0, 40.0),
        ("high", 25.0, 50.0),
    ] {
        let rect = rect_for(&document, &tree, id);
        assert_eq!((rect.width, rect.height), (width, height), "{id}");
    }
}

#[test]
fn generated_boxes_take_part_in_layout() {
    let generated_text = |tree: &LayoutTree, kind: aegis_style::PseudoKind| {
        tree.boxes()
            .iter()
            .filter(|layout_box| layout_box.pseudo == Some(kind))
            .filter_map(|layout_box| layout_box.text.as_deref())
            .collect::<Vec<_>>()
            .join("|")
    };
    let (document, _styles, tree) = layout(
        "<!doctype html><body style='margin:0'>\
         <div id=a data-label='Hi'></div><div id=b></div></body>",
        "#a { font-size: 10px } \
         #a::before { content: attr(data-label); display: block; height: 3px } \
         #a::after { content: url(pic.png) '!'; display: block; height: 7px } \
         #b { height: 5px }",
    );
    // Inline generated text, with the attribute filled in. The image part of
    // `::after` shows nothing.
    assert_eq!(generated_text(&tree, PseudoKind::Before), "Hi");
    assert_eq!(generated_text(&tree, PseudoKind::After), "!");
    // The block `::before` and `::after` push the next box down.
    assert_close(rect_for(&document, &tree, "b").y, 10.0);
}

#[test]
fn sticky_boxes_follow_the_scrolling() {
    let (document, _styles, tree) = layout_with(
        "<!doctype html><body style='margin:0'>\
         <div style='height:500px'><div id=s></div></div><div style='height:2000px'></div></body>",
        "#s { position: sticky; top: 0; height: 50px }",
        800.0,
        600.0,
    );
    let mut tree = tree;
    let (stick_id, sticky) = {
        let stick = tree
            .box_for_node(by_id(&document, "s"))
            .expect("sticky box");
        (stick.id, stick.sticky.expect("sticky insets"))
    };
    assert_eq!(sticky.top, Some(0.0));
    assert_eq!(sticky.bottom, None);
    assert_eq!(tree.sticky_shift(stick_id).y, 0.0);

    assert!(tree.scroll_viewport_to(0.0, 100.0));
    assert_close(tree.sticky_shift(stick_id).y, 100.0);

    // It never leaves its parent.
    assert!(tree.scroll_viewport_to(0.0, 2400.0));
    assert_close(tree.sticky_shift(stick_id).y, 450.0);
}
