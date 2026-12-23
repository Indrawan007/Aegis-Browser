use aegis_compositor::{DisplayItem, Rgba, decode_frame, encode_frame};
use aegis_dom::Document;
use aegis_html::parse_document;
use aegis_layout::{BoxKind, Viewport};
use aegis_renderer::{RenderError, Renderer, render_html};

fn renderer(html: &str, css: &str, width: f32, height: f32) -> Renderer {
    let mut renderer = Renderer::new(Viewport::new(width, height));
    if !css.is_empty() {
        renderer.add_author_css(css);
    }
    renderer.load_html(html).expect("HTML should parse");
    renderer.render().expect("render should succeed");
    renderer
}

#[test]
fn end_to_end_pipeline_paints_background_and_text() {
    let renderer = renderer(
        "<!doctype html><body style='margin:0'>\
         <div id=box>Hi</div></body>",
        "#box { width: 24px; height: 16px; background: #ff0000; color: #000000; \
                font-size: 10px; }",
        32.0,
        24.0,
    );
    let layout = renderer.layout().expect("layout");
    let document = renderer.document().expect("document");
    let box_id = document.get_element_by_id("box").expect("box id");
    let layout_box = layout.box_for_node(box_id).expect("box layout");
    assert_eq!(layout_box.rect.width, 24.0);
    assert_eq!(layout_box.rect.height, 16.0);
    assert!(renderer.styles().is_some());
    assert!(renderer.frame().is_some());

    let image = renderer.rasterize().expect("rasterize");
    assert_eq!(image.width(), 32);
    assert_eq!(image.height(), 24);
    // Background is red at a pixel away from the text glyphs.
    assert_eq!(image.pixel(20, 12), Some(Rgba::new(255, 0, 0, 255)));
    // Outside the box is the default white frame background.
    assert_eq!(image.pixel(28, 20), Some(Rgba::WHITE));
    // The text run exists in the display list.
    let frame = renderer.frame().expect("frame");
    let has_text = frame.layers[0]
        .display_list
        .items()
        .iter()
        .any(|item| matches!(item, DisplayItem::Text(_)));
    assert!(has_text);
    assert!(matches!(image.pixel(28, 20), Some(pixel) if pixel == Rgba::WHITE));
}

#[test]
fn style_elements_are_collected_with_viewport_media_context() {
    let mut renderer = Renderer::new(Viewport::new(80.0, 60.0));
    renderer
        .load_html(
            "<!doctype html><head><style>\
             @media (min-width: 100px) { #box { width: 50px; } }\
             #box { height: 10px; background: #00ff00; }\
             </style></head><body style='margin:0'><div id=box></div></body>",
        )
        .expect("parse");
    renderer.render().expect("render at 80px");
    let document = renderer.document().expect("document");
    let box_id = document.get_element_by_id("box").expect("box");
    let width = renderer
        .layout()
        .expect("layout")
        .box_for_node(box_id)
        .expect("box layout")
        .rect
        .width;
    // Width is auto at 80px viewport; media query does not match.
    assert_eq!(width, 80.0);

    renderer.set_viewport(Viewport::new(120.0, 60.0));
    let update = renderer.render().expect("render at 120px");
    assert!(update.restyled && update.relaid_out && update.repainted);
    let width = renderer
        .layout()
        .expect("layout")
        .box_for_node(box_id)
        .expect("box layout")
        .rect
        .width;
    assert_eq!(width, 50.0);
    let image = renderer.rasterize().expect("rasterize");
    assert_eq!(image.pixel(10, 5), Some(Rgba::new(0, 255, 0, 255)));
}

#[test]
fn frame_encoding_roundtrip_matches_renderer_frame() {
    let renderer = renderer(
        "<!doctype html><body style='margin:0'><div id=box></div></body>",
        "#box { width: 10px; height: 10px; background: #123456; border: 1px solid #000; }",
        20.0,
        20.0,
    );
    let frame = renderer.frame().expect("frame");
    let bytes = encode_frame(frame).expect("encode");
    let decoded = decode_frame(&bytes).expect("decode");
    assert_eq!(&decoded, frame);
}

#[test]
fn renderer_is_clean_when_nothing_is_dirty() {
    let mut renderer = renderer(
        "<!doctype html><body style='margin:0'><p>hello</p></body>",
        "",
        100.0,
        80.0,
    );
    let update = renderer.render().expect("second render");
    assert!(!update.restyled);
    assert!(!update.relaid_out);
    assert!(!update.repainted);
    assert!(!update.did_work());
}

#[test]
fn dom_mutation_invalidates_and_rebuilds_layout_and_pixels() {
    let mut renderer = renderer(
        "<!doctype html><body id=body style='margin:0'></body>",
        "",
        40.0,
        40.0,
    );
    let initial_height = renderer.layout().expect("layout").document_height();
    assert_eq!(initial_height, 0.0);

    let child = {
        let document = renderer.document_mut().expect("document");
        let body = document.get_element_by_id("body").expect("body");
        let child = document.create_element("div").expect("create div");
        document
            .set_attribute(
                child,
                "style",
                "width: 20px; height: 15px; background: #0000ff;",
            )
            .expect("set style");
        document.append_child(body, child).expect("append child");
        child
    };
    let update = renderer.render().expect("render after mutation");
    assert!(update.restyled);
    assert!(update.relaid_out);
    assert!(update.repainted);

    let box_ = renderer
        .layout()
        .expect("layout")
        .box_for_node(child)
        .expect("new box laid out");
    assert_eq!(box_.rect.width, 20.0);
    assert_eq!(box_.rect.height, 15.0);
    assert_eq!(renderer.layout().expect("layout").document_height(), 15.0);
    let image = renderer.rasterize().expect("raster");
    assert_eq!(image.pixel(5, 5), Some(Rgba::new(0, 0, 255, 255)));
    // Dirty state was consumed by the render.
    let update = renderer.render().expect("clean render");
    assert!(!update.did_work());
}

#[test]
fn viewport_scroll_repaints_without_relayout_and_fixed_stays_put() {
    let mut renderer = renderer(
        "<!doctype html><body style='margin:0'>\
         <div style='height:20px;background:#ff0000'></div>\
         <div style='height:80px;background:#0000ff'></div>\
         <div id=fixed style='position:fixed;left:0;top:0;width:10px;height:10px;background:#00ff00'></div>\
         </body>",
        "",
        20.0,
        40.0,
    );
    let before = renderer.rasterize().expect("raster before");
    // Fixed green box paints above the red flow at top-left; red elsewhere.
    assert_eq!(before.pixel(1, 1), Some(Rgba::new(0, 255, 0, 255)));
    assert_eq!(before.pixel(15, 5), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(before.pixel(15, 25), Some(Rgba::new(0, 0, 255, 255)));

    assert!(renderer.scroll_viewport_to(0.0, 10.0));
    let update = renderer.render().expect("repaint after scroll");
    assert!(!update.restyled);
    assert!(!update.relaid_out);
    assert!(update.repainted);
    let after = renderer.rasterize().expect("raster after");
    // Fixed green stays at the viewport top-left.
    assert_eq!(after.pixel(1, 1), Some(Rgba::new(0, 255, 0, 255)));
    // Content moved up by 10px: red 0..20 became -10..10, blue starts at 10.
    assert_eq!(after.pixel(15, 5), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(after.pixel(15, 15), Some(Rgba::new(0, 0, 255, 255)));

    // A no-op scroll succeeds and must not dirty the pipeline.
    assert!(renderer.scroll_viewport_by(0.0, 0.0));
    let update = renderer.render().expect("clean render");
    assert!(!update.did_work());
}

#[test]
fn internal_scroll_container_paints_with_clip_and_translation() {
    let mut renderer = renderer(
        "<!doctype html><body style='margin:0'>\
         <div id=scroll>\
           <div style='height:20px;background:#ff0000'></div>\
           <div style='height:40px;background:#0000ff'></div>\
         </div></body>",
        "#scroll { width: 20px; height: 20px; overflow: auto; }",
        20.0,
        20.0,
    );
    let before = renderer.rasterize().expect("raster before");
    assert_eq!(before.pixel(5, 5), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(before.pixel(5, 15), Some(Rgba::new(255, 0, 0, 255)));

    let document = renderer.document().expect("document");
    let scroll = document.get_element_by_id("scroll").expect("scroll");
    assert!(renderer.scroll_to(scroll, 0.0, 15.0));
    let update = renderer.render().expect("render after inner scroll");
    assert!(!update.restyled);
    assert!(!update.relaid_out);
    assert!(update.repainted);
    let after = renderer.rasterize().expect("raster after");
    // Content moved up 15px inside the 20x20 clipped container:
    // red covers -15..5, so only the top rows stay red.
    assert_eq!(after.pixel(5, 1), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(after.pixel(5, 15), Some(Rgba::new(0, 0, 255, 255)));
    let box_ = renderer
        .layout()
        .expect("layout")
        .box_for_node(scroll)
        .expect("scroll layout");
    assert!(box_.scrollable_y);
    assert_eq!(box_.scroll_height, 60.0);
}

#[test]
fn load_document_and_convenience_render_html_work() {
    let document: Document =
        parse_document("<!doctype html><body style='margin:0'><div id=d></div></body>")
            .expect("parse");
    let mut renderer = Renderer::new(Viewport::new(30.0, 20.0));
    renderer.load_document(document);
    renderer.add_author_css("#d { width: 15px; height: 5px; background: #ffffff; }");
    renderer.render().expect("render");
    let box_ = {
        let document = renderer.document().expect("document");
        let node = document.get_element_by_id("d").expect("d");
        renderer
            .layout()
            .expect("layout")
            .box_for_node(node)
            .expect("box")
            .rect
    };
    assert_eq!(box_.width, 15.0);
    assert_eq!(box_.height, 5.0);

    let mut rendered = render_html(
        "<!doctype html><body style='margin:0'><div id=d></div></body>",
        "#d { width: 7px; height: 3px; }",
        Viewport::new(10.0, 10.0),
    )
    .expect("render_html");
    let update = rendered.render().expect("second render");
    assert!(!update.did_work());
}

#[test]
fn scrolling_offsets_survive_relayout_and_clamp() {
    let mut renderer = renderer(
        "<!doctype html><body style='margin:0'>\
         <div id=scroll><div id=content></div></div></body>",
        "#scroll { width: 50px; height: 50px; overflow: auto; } \
         #content { width: 50px; height: 200px; }",
        100.0,
        100.0,
    );
    let document = renderer.document().expect("document");
    let scroll = document.get_element_by_id("scroll").expect("scroll");
    assert!(renderer.scroll_to(scroll, 0.0, 120.0));
    renderer.render().expect("paint scroll");

    // Trigger a relayout by changing the content height through the DOM.
    let content = renderer
        .document()
        .expect("document")
        .get_element_by_id("content")
        .unwrap();
    renderer
        .document_mut()
        .expect("document")
        .set_attribute(content, "style", "width:50px;height:100px")
        .expect("mutate");
    let update = renderer.render().expect("relayout");
    assert!(update.restyled && update.relaid_out && update.repainted);
    let offset = renderer.layout().expect("layout").scroll_offset(scroll);
    // New max is 100 - 50 = 50, so the previous 120 offset clamps to 50.
    assert_eq!(offset.y, 50.0);
}

#[test]
fn malformed_html_and_css_still_render_products() {
    let mut renderer = Renderer::new(Viewport::new(64.0, 48.0));
    renderer.add_author_css("}}} #x { display: ???; width: calc(1px); } @media ((( {");
    renderer
        .load_html(
            "<div id=x><span>broken<b>text<p>no close<img width=bad height=-1>\
             <div style='display:flex'>bare flex text</div>",
        )
        .expect("lenient parse");
    let update = renderer.render().expect("lenient render");
    assert!(update.repainted);
    let image = renderer.rasterize().expect("rasterize malformed page");
    assert_eq!(image.width(), 64);
    assert_eq!(image.height(), 48);
    assert!(
        renderer
            .layout()
            .expect("layout")
            .boxes()
            .iter()
            .all(|box_| {
                box_.rect.x.is_finite()
                    && box_.rect.y.is_finite()
                    && box_.rect.width.is_finite()
                    && box_.rect.height.is_finite()
            })
    );

    let empty = Renderer::new(Viewport::new(10.0, 10.0));
    assert!(matches!(empty.rasterize(), Err(RenderError::NoFrame)));

    let mut no_doc = Renderer::new(Viewport::new(10.0, 10.0));
    assert!(matches!(no_doc.render(), Err(RenderError::NoDocument)));

    let mut bad_viewport = Renderer::new(Viewport::new(0.0, 10.0));
    bad_viewport.load_html("<p>x</p>").expect("parse");
    assert!(matches!(
        bad_viewport.render(),
        Err(RenderError::InvalidViewport)
    ));
}

#[test]
fn layout_paint_handles_nested_lists_and_images() {
    let renderer = renderer(
        "<!doctype html><body style='margin:0'>\
         <div id=wrap><ul><li>item</li></ul><img id=img width=10 height=8></div></body>",
        "#wrap { width: 60px; } li { height: 12px; } img { background: #cccccc; }",
        80.0,
        80.0,
    );
    let layout = renderer.layout().expect("layout");
    let document = renderer.document().expect("document");
    let wrap = layout
        .box_for_node(document.get_element_by_id("wrap").unwrap())
        .expect("wrap box");
    assert_eq!(wrap.rect.width, 60.0);
    assert!(wrap.rect.height > 20.0);
    let image_node = document.get_element_by_id("img").unwrap();
    let image_box = layout.box_for_node(image_node).expect("image box");
    assert_eq!(image_box.kind, BoxKind::Replaced);
    assert_eq!(image_box.rect.width, 10.0);
    assert_eq!(image_box.rect.height, 8.0);
    let frame = renderer.frame().expect("frame");
    let has_image = frame.layers[0]
        .display_list
        .items()
        .iter()
        .any(|item| matches!(item, DisplayItem::Image { .. }));
    assert!(has_image);
}

#[test]
fn golden_page_layout_and_pixels_match_expected_hashes() {
    const GOLDEN_HTML: &str = include_str!("corpus/golden.html");
    const GOLDEN_CSS: &str = include_str!("corpus/golden.css");

    let renderer = renderer(GOLDEN_HTML, GOLDEN_CSS, 80.0, 60.0);
    let document = renderer.document().expect("document");
    let layout = renderer.layout().expect("layout");

    let mut layout_hash = 0xcbf2_9ce4_8422_2325_u64;
    for element_id in ["app", "side", "main", "a", "b", "c", "d"] {
        let node = document.get_element_by_id(element_id).expect("fixture id");
        let layout_box = layout.box_for_node(node).expect("fixture layout box");
        let rect = layout_box.rect;
        for value in [rect.x, rect.y, rect.width, rect.height] {
            for byte in value.to_bits().to_le_bytes() {
                layout_hash ^= u64::from(byte);
                layout_hash = layout_hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }

    let image = renderer.rasterize().expect("rasterize golden page");
    let mut pixel_hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in image.to_rgba8() {
        pixel_hash ^= u64::from(byte);
        pixel_hash = pixel_hash.wrapping_mul(0x0000_0100_0000_01b3);
    }

    assert_eq!(
        layout_hash, 0x0af8_0c7b_a9bd_7f57,
        "layout hash {layout_hash:#018x}"
    );
    assert_eq!(
        pixel_hash, 0x0ac6_ebd5_b27e_efd7,
        "pixel hash {pixel_hash:#018x}"
    );

    // Sanity sample points so a corrupted hash does not hide a blank image.
    assert_eq!(image.pixel(1, 1), Some(Rgba::new(0x33, 0x66, 0x99, 255)));
    assert_eq!(image.pixel(25, 1), Some(Rgba::new(0xf0, 0xf0, 0xf0, 255)));
    assert_eq!(image.pixel(30, 10), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(image.pixel(60, 10), Some(Rgba::new(0, 255, 0, 255)));
    assert_eq!(image.pixel(30, 35), Some(Rgba::new(0, 0, 255, 255)));
    assert_eq!(image.pixel(60, 35), Some(Rgba::new(255, 255, 0, 255)));
}

#[test]
fn layout_measures_the_font_that_is_painted() {
    let renderer = renderer(
        "<!doctype html><body style='margin:0'>\
         <div id=narrow>iiii</div><div id=wide>WWWW</div>\
         <div id=mono1>iiii</div><div id=mono2>WWWW</div>\
         <div id=tall>x</div></body>",
        "div { font: 20px Unknown, Arial; } #narrow, #wide, #mono1, #mono2 { display: inline-block; } \
         #mono1, #mono2 { font-family: monospace; } #tall { line-height: 60px; }",
        400.0,
        200.0,
    );
    let document = renderer.document().expect("document");
    let layout = renderer.layout().expect("layout");
    let rect = |id| {
        let node = document.get_element_by_id(id).expect("id");
        layout.box_for_node(node).expect("box").rect
    };
    assert!(rect("narrow").width < rect("wide").width / 2.0);
    assert_eq!(rect("mono1").width, rect("mono2").width);

    let texts: Vec<_> = renderer.frame().expect("frame").layers[0]
        .display_list
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(texts[0].font_family, "sans-serif");
    assert_eq!(texts[2].font_family, "monospace");

    // Half-leading puts the glyph in the middle of a tall line.
    let tall = rect("tall");
    assert_eq!(tall.height, 60.0);
    let baseline = texts[4].origin.y - tall.y;
    assert!((35.0..40.0).contains(&baseline), "{baseline}");
}
