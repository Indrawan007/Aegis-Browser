use std::io::Cursor;
use std::sync::Arc;

use aegis_compositor::{DisplayItem, ImageBitmap, Rgba, decode_frame, encode_frame};
use aegis_core::Rect;
use aegis_dom::{Document, Focus, TextSelection};
use aegis_html::parse_document;
use aegis_layout::{BoxKind, Viewport};
use aegis_renderer::{
    Animation, CursorMove, ImageError, LinkedStylesheet, LoadedImage, RenderError, Renderer,
    decode_image, load_image, render_html,
};
use aegis_text::{FontFamily, Typeface};
use image::{ImageFormat, RgbImage};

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

#[test]
fn decorations_span_the_words_of_one_element() {
    let renderer = renderer(
        "<!doctype html><body style='margin:0;font:20px Arial'>\
         <a href=/><b>one</b> two</a> <a href=/>x</a> <s>y z</s></body>",
        "b { font-weight: normal; }",
        400.0,
        50.0,
    );
    let items = renderer.frame().expect("frame").layers[0]
        .display_list
        .items();
    let strokes: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::FillRect { rect, color } => Some((*rect, *color)),
            _ => None,
        })
        .collect();
    let link = Rgba::new(0, 0, 238, 255);
    let colors: Vec<_> = strokes.iter().map(|(_, color)| *color).collect();
    assert_eq!(colors, [link, link, Rgba::BLACK]);

    let typeface = Typeface::new(FontFamily::SansSerif, 400, false);
    let (first, second, strike) = (strokes[0].0, strokes[1].0, strokes[2].0);
    assert!((first.width - typeface.text_width("one two", 20.0)).abs() < 0.01);
    assert!((second.x - typeface.text_width("one two ", 20.0)).abs() < 0.01);
    let baseline = items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Text(text) => Some(text.origin.y),
            _ => None,
        })
        .expect("text");
    assert!(first.y > baseline && first.bottom() < baseline + 6.0);
    assert!(strike.y > baseline - 10.0 && strike.bottom() < baseline);
    // Underlines go below the glyphs, strikeouts above them.
    assert!(matches!(items.first(), Some(DisplayItem::FillRect { .. })));
    assert!(matches!(items.last(), Some(DisplayItem::FillRect { .. })));
}

#[test]
fn body_background_covers_the_canvas() {
    let html = "<!doctype html><body style='background:#0000ff'><p>x</p></body>";
    let blue = Rgba::new(0, 0, 255, 255);
    let image = renderer(html, "", 60.0, 80.0).rasterize().expect("raster");
    assert_eq!(image.pixel(0, 0), Some(blue));
    assert_eq!(image.pixel(59, 79), Some(blue));

    // A background on the root element wins; the body paints its own box.
    let image = renderer(html, "html { background: #ff0000; }", 60.0, 80.0)
        .rasterize()
        .expect("raster");
    assert_eq!(image.pixel(0, 0), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(image.pixel(50, 18), Some(blue));
}

#[test]
fn loaded_images_replace_their_placeholder() {
    let mut renderer = renderer(
        "<!doctype html><body style='margin:0'><img id=x></body>",
        "img { display: block }",
        20.0,
        20.0,
    );
    let node = renderer
        .document()
        .and_then(|document| document.get_element_by_id("x"))
        .expect("image");
    let placeholder = renderer.rasterize().expect("raster");
    assert_eq!(placeholder.pixel(5, 5), Some(Rgba::new(224, 224, 224, 255)));

    let green = Rgba::new(0, 255, 0, 255);
    let bitmap = ImageBitmap::from_rgba8(2, 3, &[0, 255, 0, 255].repeat(6)).expect("bitmap");
    renderer.set_image(node, Arc::new(bitmap));
    let update = renderer.render().expect("render");
    assert!(!update.restyled && update.relaid_out && update.repainted);
    let image = renderer.rasterize().expect("raster");
    assert_eq!(image.pixel(1, 2), Some(green));
    assert_eq!(image.pixel(2, 2), Some(Rgba::WHITE));
    assert_eq!(image.pixel(1, 3), Some(Rgba::WHITE));
}

fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let mut file = Cursor::new(Vec::new());
    RgbImage::from_pixel(width, height, image::Rgb([255, 0, 0]))
        .write_to(&mut file, format)
        .expect("encode");
    file.into_inner()
}

#[test]
fn decodes_bitmaps_within_the_pixel_limit() {
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Gif,
    ] {
        let file = encoded(16, 8, format);
        let image = decode_image(&file, 128).expect("decode");
        assert_eq!((image.width(), image.height()), (16, 8));
        assert!(matches!(
            decode_image(&file, 127),
            Err(ImageError::TooLarge { .. })
        ));
    }

    let png = encoded(16, 8, ImageFormat::Png);
    assert!(matches!(
        decode_image(&png[..png.len() / 2], 128),
        Err(ImageError::Invalid(_))
    ));
    for data in [&b"BM"[..], b"RIFF\0\0\0\0WAVE", b"<svg/>", b""] {
        assert!(matches!(
            decode_image(data, 128),
            Err(ImageError::UnsupportedFormat)
        ));
    }
}

const LOSSY: &[u8] = include_bytes!("images/lossy.webp");
const GLASS: &[u8] = include_bytes!("images/glass.webp");
const MOVING_GIF: &[u8] = include_bytes!("images/moving.gif");
const MOVING_WEBP: &[u8] = include_bytes!("images/moving.webp");

/// The colors of the left and the right half.
fn halves(image: ImageBitmap) -> [Rgba; 2] {
    let mut renderer = renderer(
        "<!doctype html><img id=x>",
        "* { margin: 0 } img { display: block }",
        8.0,
        4.0,
    );
    let document = renderer.document().expect("document");
    let node = document.get_element_by_id("x").expect("image");
    assert_eq!((image.width(), image.height()), (8, 4));
    renderer.set_image(node, Arc::new(image));
    renderer.render().expect("render");
    let image = renderer.rasterize().expect("raster");
    [1, 6].map(|x| image.pixel(x, 1).expect("pixel in range"))
}

#[test]
fn webp_images_can_be_lossy_and_transparent() {
    let [left, right] = halves(decode_image(LOSSY, 32).expect("decode"));
    // Lossy files only come close to the color.
    assert!(left.r > 240 && left.g < 15 && left.b < 15, "{left:?}");
    assert!(right.b > 240 && right.r < 15 && right.g < 15, "{right:?}");
    // Half red, half as it is.
    let [left, right] = halves(decode_image(GLASS, 32).expect("decode"));
    assert!(left.r > 240 && left.g.abs_diff(127) < 8, "{left:?}");
    assert_eq!(right, Rgba::WHITE);
    assert!(Animation::new(LOSSY.to_vec()).is_none());
    assert!(Animation::new(encoded(8, 4, ImageFormat::Png)).is_none());
}

#[test]
fn webp_pictures_cannot_be_larger_than_the_image() {
    // Width and height of the picture are the last four bytes of its header.
    let mut picture = LOSSY[12..].to_vec();
    picture[14..18].copy_from_slice(&[0xff, 0x3f, 0xff, 0x3f]);
    // The image has one pixel.
    let mut file = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    file.extend(&picture);
    let length = u32::try_from(file.len() - 8).expect("small file");
    file[4..8].copy_from_slice(&length.to_le_bytes());
    assert!(matches!(
        decode_image(&file, 1_000_000_000),
        Err(ImageError::TooLarge {
            width: 16383,
            height: 16383,
            limit: 1
        })
    ));

    let mut moving = MOVING_WEBP.to_vec();
    moving.extend(&LOSSY[12..]);
    assert!(Animation::new(moving.clone()).is_some());
    moving.extend(&picture);
    assert!(Animation::new(moving).is_none());
}

#[test]
fn moving_images_show_their_frames_in_turn() {
    let (red, green) = (Rgba::new(255, 0, 0, 255), Rgba::new(0, 255, 0, 255));
    // The second frame is only the right half. The third one shows nothing there.
    let expected = [
        ([red, red], 120),
        ([red, green], 100),
        ([red, Rgba::WHITE], 200),
    ];
    for file in [MOVING_GIF, MOVING_WEBP] {
        assert_eq!(
            halves(decode_image(file, 32).expect("decode")),
            expected[0].0
        );
        // It is shown twice.
        let frames: Vec<_> = Animation::new(file.to_vec()).expect("it moves").collect();
        assert_eq!(frames.len(), 6);
        for (index, frame) in frames.into_iter().enumerate() {
            let (colors, duration) = expected[index % 3];
            assert_eq!(frame.duration.as_millis(), duration, "{index}");
            assert_eq!(halves(frame.into_bitmap().expect("bitmap")), colors);
        }
        // What there is of a broken file is shown.
        let mut broken = file.to_vec();
        broken.truncate(file.len() - 8);
        let count = Animation::new(broken).into_iter().flatten().count();
        assert!(count <= 4, "{count}");
    }
    // One frame does not move.
    let still = Animation::new(encoded(8, 4, ImageFormat::Gif)).expect("a GIF file");
    assert!(still.count() <= 1);
}

#[test]
fn only_visible_bitmaps_move() {
    let mut renderer = renderer(
        "<!doctype html><img id=a><div></div><img id=b><p>",
        "* { margin: 0 } img { display: block; width: 10px; height: 10px } \
         div { height: 100px } p { height: 500px }",
        20.0,
        50.0,
    );
    let color = |value: [u8; 4]| Arc::new(ImageBitmap::from_rgba8(1, 1, &value).expect("bitmap"));
    let (old, new) = (color([255, 0, 0, 255]), color([0, 255, 0, 255]));
    let document = renderer.document().expect("document");
    let [first, second] = ["a", "b"].map(|id| document.get_element_by_id(id).expect("image"));
    renderer.set_image(first, Arc::clone(&old));
    renderer.set_image(second, Arc::clone(&new));
    renderer.render().expect("render");
    let visible: Vec<_> = renderer.visible_bitmaps().collect();
    assert!(visible.len() == 1 && Arc::ptr_eq(visible[0].0, &old));

    let area = visible[0].1;
    drop(visible);
    let blue = color([0, 0, 255, 255]);
    renderer.replace_bitmap(&old, &blue);
    assert!(!renderer.needs_render());
    let image = renderer.rasterize().expect("raster");
    assert_eq!(image.pixel(5, 5), Some(Rgba::new(0, 0, 255, 255)));
    let mut before = image.clone();
    renderer.replace_bitmap(&blue, &old);
    let part = renderer.rasterize_part(area).expect("raster");
    assert_eq!((part.left, part.top), (0, 0));
    assert!((10..13).contains(&part.image.width()) && (10..13).contains(&part.image.height()));
    assert!(before.replace(&part));
    assert_eq!(before, renderer.rasterize().expect("raster"));

    renderer.scroll_viewport_to(0.0, 100.0);
    renderer.render().expect("render");
    let visible: Vec<_> = renderer.visible_bitmaps().collect();
    assert!(visible.len() == 1 && Arc::ptr_eq(visible[0].0, &new));
}

#[test]
fn parts_look_like_the_whole_picture() {
    let page = renderer(
        "<!doctype html><h1>Some <u>text</u></h1><div id=a>in a <b>group</b></div>\
         <svg width=20 height=20><circle cx=10 cy=10 r=9 fill=red /></svg>",
        "* { margin: 3.3px } #a { opacity: 0.5; background: lime; overflow: hidden }",
        120.0,
        110.0,
    );
    let whole = page.rasterize().expect("raster");
    for (x, y, width, height) in [
        (0.0, 0.0, 120.0, 110.0),
        (17.5, 11.2, 40.1, 60.0),
        (100.0, 90.0, 50.0, 50.0),
        (31.0, 49.0, 1.0, 1.0),
    ] {
        let part = page.rasterize_part(Rect::new(x, y, width, height));
        let part = part.expect("raster");
        let mut both = whole.clone();
        assert!(both.replace(&part));
        assert_eq!(both, whole, "{x} {y}");
    }
    let outside = page.rasterize_part(Rect::new(120.0, 0.0, 5.0, 5.0));
    assert!(outside.is_err());
}

#[test]
fn jpeg_orientation_is_applied() {
    // An Exif segment whose only entry says "rotate by 90 degrees".
    let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let mut file = encoded(16, 8, ImageFormat::Jpeg);
    let mut segment = vec![0xff, 0xe1];
    segment.extend_from_slice(&(exif.len() as u16 + 2).to_be_bytes());
    segment.extend_from_slice(exif);
    file.splice(2..2, segment);

    let image = decode_image(&file, 128).expect("decode");
    assert_eq!((image.width(), image.height()), (8, 16));
}

#[test]
fn table_backgrounds_and_collapsed_borders_are_painted() {
    let page = renderer(
        "<!doctype html><body><table cellpadding=0 cellspacing=10><tr bgcolor=red>\
         <td width=20 height=20><td width=20></table>\
         <table class=c><tr><td><td class=blue></table>",
        "body { margin: 0 } .c { border-collapse: collapse } \
         .c td { width: 20px; height: 20px; padding: 0; border: 4px solid lime } \
         .c .blue { border-left: 6px solid blue }",
        100.0,
        100.0,
    );
    let image = page.rasterize().expect("raster");
    let pixel = |x, y| {
        let color = image.pixel(x, y).expect("pixel in range");
        (color.r, color.g, color.b)
    };
    assert_eq!(pixel(20, 20), (255, 0, 0));
    assert_eq!(pixel(35, 20), (255, 255, 255), "spacing between cells");
    assert_eq!(pixel(50, 20), (255, 0, 0));
    assert_eq!(pixel(2, 54), (0, 255, 0));
    assert_eq!(pixel(27, 54), (0, 0, 255), "the wider border wins");
    assert_eq!(pixel(35, 54), (255, 255, 255));
}

#[test]
fn inline_backgrounds_and_borders_are_painted_behind_text_decorations() {
    let page = renderer(
        "<!doctype html><body><u>a <span id=s>b</span></u>",
        "body { margin: 0; color: blue; font-size: 20px } \
         #s { background: yellow; border-left: 4px solid red; padding: 0 10px }",
        100.0,
        40.0,
    );
    let layout = page.layout().expect("layout");
    let part = layout
        .boxes()
        .iter()
        .rfind(|layout_box| layout_box.kind == BoxKind::Inline)
        .expect("inline box");
    let image = page.rasterize().expect("raster");
    let y = (part.rect.y + 5.0) as u32;
    let x = part.rect.x.ceil() as u32;
    assert_eq!(image.pixel(x + 1, y), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(image.pixel(x + 8, y), Some(Rgba::new(255, 255, 0, 255)));
    // The underline is not hidden by the background.
    let blue = Rgba::new(0, 0, 255, 255);
    let middle = part.content_rect.x + part.content_rect.width / 2.0;
    assert!((0..40).any(|y| image.pixel(middle as u32, y) == Some(blue)));
}

#[test]
fn opacity_applies_to_the_whole_element() {
    let page = renderer(
        "<!doctype html><body><div class=half><p></p><i></i></div>\
         <span style='opacity:50%'><b></b></span><div style='opacity:0'><p></p></div>",
        "body { margin: 0 } .half { opacity: .5; background: black } \
         p { margin: 0; height: 10px; width: 20px; background: black } \
         i { position: absolute; left: 50px; top: 30px; width: 9px; height: 9px; background: black } \
         b { display: inline-block; width: 10px; height: 10px; background: black;
             vertical-align: top }",
        80.0,
        60.0,
    );
    let image = page.rasterize().expect("raster");
    let gray = Some(Rgba::new(127, 127, 127, 255));
    assert_eq!(image.pixel(5, 5), gray, "overlapping backgrounds");
    assert_eq!(image.pixel(55, 35), gray, "positioned elsewhere");
    assert_eq!(image.pixel(5, 15), gray, "inline");
    assert_eq!(
        (20..60).find(|&y| image.pixel(5, y) != Some(Rgba::WHITE)),
        None,
        "invisible"
    );
}

const DRAWING: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10' \
     viewBox='0 0 1 1'><rect width='.5' height='1' fill='red'/>\
     <image href='/etc/passwd' width='1' height='1'/></svg>";

#[test]
fn svg_files_are_drawn_at_their_layout_size() {
    let mut page = renderer(
        "<!doctype html><body style='margin:0'><img id=a><img id=b width=40>",
        "",
        60.0,
        50.0,
    );
    let image = load_image(DRAWING.as_bytes(), 1).expect("SVG");
    assert!(matches!(image, LoadedImage::Svg(_)));
    for id in ["a", "b"] {
        let node = page.document().unwrap().get_element_by_id(id).unwrap();
        page.set_image(node, image.clone());
    }
    page.render().expect("render");
    let layout = page.layout().expect("layout");
    let widths: Vec<f32> = layout
        .boxes()
        .iter()
        .filter(|layout_box| layout_box.kind == BoxKind::Replaced)
        .map(|layout_box| layout_box.rect.width)
        .collect();
    assert_eq!(widths, [10.0, 40.0]);

    let image = page.rasterize().expect("raster");
    let red = Some(Rgba::new(255, 0, 0, 255));
    // Both stand on the baseline.
    assert_eq!(image.pixel(4, 29), Some(Rgba::WHITE));
    assert_eq!(image.pixel(4, 31), red);
    assert_eq!(image.pixel(5, 31), Some(Rgba::WHITE));
    // Sharp rather than scaled up from 10 pixels.
    assert_eq!(image.pixel(29, 30), red);
    assert_eq!(image.pixel(30, 30), Some(Rgba::WHITE));
}

#[test]
fn svg_elements_are_drawn() {
    let mut page = renderer(
        "<!doctype html><body style='margin:0;color:lime'><div style='width:20px;height:10px'>\
         <svg viewBox='0 0 2 1' style='opacity:.5'><defs><linearGradient id=g>\
         <stop stop-color=blue /></linearGradient></defs>\
         <rect id=r width=1 height=1 fill=currentColor /><g><rect x=1 width=1 height=1 \
         fill='url(#g)'/></g><rect class=hidden width=2 height=1 /></svg></div>\
         <svg width=5 height=5><not a <<drawing></svg>",
        ".hidden { display: none }",
        40.0,
        40.0,
    );
    let image = page.rasterize().expect("raster");
    assert_eq!(image.pixel(5, 5), Some(Rgba::new(127, 255, 127, 255)));
    assert_eq!(image.pixel(15, 5), Some(Rgba::new(127, 127, 255, 255)));

    let document = page.document_mut().expect("document");
    let rect = document.get_element_by_id("r").expect("rect");
    document
        .set_attribute(rect, "fill", "black")
        .expect("attribute");
    page.render().expect("render");
    let image = page.rasterize().expect("raster");
    assert_eq!(image.pixel(5, 5), Some(Rgba::new(127, 127, 127, 255)));
}

#[test]
fn invalid_svg_files_are_rejected() {
    let nested = format!(
        "<svg xmlns='http://www.w3.org/2000/svg'>{}{}</svg>",
        "<g>".repeat(5_000),
        "</g>".repeat(5_000)
    );
    for source in ["<svg", "<html><svg></html>", nested.as_str()] {
        assert!(
            matches!(
                load_image(source.as_bytes(), 1),
                Err(ImageError::InvalidSvg(_))
            ),
            "{}",
            &source[..source.len().min(60)]
        );
    }
}

#[test]
fn hostile_drawings_do_not_exhaust_the_machine() {
    let svg = |content: &str| {
        let source = format!("<svg xmlns='http://www.w3.org/2000/svg'>{content}</svg>");
        load_image(source.as_bytes(), 1)
    };
    let chain = |name: &str, attribute: &str, length: usize| {
        let links: String = (0..length)
            .map(|index| {
                format!(
                    "<{name} id='d{index}' width='9' height='9'>\
                     <rect width='9' height='9' {attribute}='url(#d{})'/></{name}>",
                    index + 1
                )
            })
            .collect();
        svg(&format!(
            "{links}<rect width='9' height='9' {attribute}='url(#d0)'/>"
        ))
    };
    for (name, attribute) in [
        ("pattern", "fill"),
        ("mask", "mask"),
        ("clipPath", "clip-path"),
    ] {
        assert!(chain(name, attribute, 5_000).is_err(), "{name}");
        // The longest chain that is accepted has to fit on the stack.
        let image = chain(name, attribute, 1_000).expect("SVG");
        let LoadedImage::Svg(image) = image else {
            panic!("not a drawing")
        };
        let _ = image.rasterize(10, 10);
    }

    // Every pattern paints with the next one ten times.
    let mut bomb = String::new();
    for index in 0..20 {
        let uses = format!("<rect width='9' height='9' fill='url(#p{})'/>", index + 1).repeat(10);
        bomb.push_str(&format!(
            "<pattern id='p{index}' width='1' height='1'>{uses}</pattern>"
        ));
    }
    bomb.push_str("<rect width='9' height='9' fill='url(#p0)'/>");
    let tile = "<pattern id='p' patternUnits='userSpaceOnUse' width='200000' height='200000'>\
                <rect width='9' height='9'/></pattern><rect width='9' height='9' fill='url(#p)'/>";
    assert!(svg(&bomb).is_err());
    let LoadedImage::Svg(image) = svg(tile).expect("SVG") else {
        panic!("not a drawing")
    };
    assert!(image.rasterize(100, 100).is_none());

    assert!(svg("<g id='a' mask='url(#m)'/><mask id='m'><use href='#a'/></mask>").is_err());
    // References that only look like they go around in circles.
    let harmless = "<style>.a{fill:url(#p)} rect{stroke:url('#g')}</style><g class='a'>\
         <pattern id='p' width='1' height='1'><path d='M0 0h9v9' fill='red'/></pattern>\
         <linearGradient id='g'><stop/></linearGradient><rect width='9' height='9'/></g>";
    assert!(svg(harmless).is_ok());
}

#[test]
fn mixed_directions_keep_every_character() {
    const PARTS: [&str; 24] = [
        "ab",
        "12",
        "بيت",
        "سنة٢٠٢٤",
        "אב",
        "(",
        ")",
        "،",
        "中文",
        "\u{200d}",
        "\u{202e}",
        "\u{2067}",
        "\u{2069}",
        "\u{202c}",
        "كَ",
        " ",
        " ",
        " ",
        "<u dir=rtl>",
        "<a class=box>",
        "<bdo dir=ltr>",
        "</u>",
        "</a>",
        "<br>",
    ];
    let visible = |text: &str| {
        let mut chars: Vec<char> = text
            .chars()
            .filter(|&ch| ch != '\u{200d}' && !ch.is_whitespace())
            .collect();
        chars.sort_unstable();
        chars
    };
    let mut state = 7_u32;
    let mut random = |limit: usize| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as usize % limit
    };
    for round in 0..60 {
        let mut html = String::from("<!doctype html><body dir=auto><p>");
        let mut expected = String::new();
        for _ in 0..random(80) {
            let part = PARTS[random(PARTS.len())];
            html.push_str(part);
            if !part.starts_with('<') {
                expected.push_str(part);
            }
        }
        let width = 10.0 + random(300) as f32;
        let css = ".box { padding: 0 3px; border: 1px solid; background: red }";
        let renderer = renderer(&html, css, width, 200.0);
        let mut painted = String::new();
        for layout_box in renderer.layout().expect("layout").boxes() {
            assert!(layout_box.rect.x.is_finite() && layout_box.rect.width >= 0.0);
            let Some(text) = &layout_box.text else {
                continue;
            };
            painted.push_str(text);
            let typeface = Typeface::new(FontFamily::Serif, 400, false);
            let drawn = typeface.text_width(text, 16.0);
            assert!(
                (layout_box.rect.width - drawn).abs() < 0.1,
                "{text:?}: {drawn} instead of {} in {html}",
                layout_box.rect.width
            );
        }
        assert_eq!(visible(&painted), visible(&expected), "{round}: {html}");
        renderer.rasterize().expect("rasterize");
    }
}

#[test]
fn floating_boxes_are_painted_above_blocks_and_below_text() {
    // The background of the paragraph starts below the floating box.
    let css = "body, p { margin: 0 } p { background: #00ff00; color: #000; height: 40px }
        #a { float: left; width: 30px; height: 20px; background: #ff0000 }
        #b { float: left; width: 30px; height: 20px; background: #0000ff; margin-left: -10px }";
    let html = "<!doctype html><body><div><div id=a></div><div id=b></div><p></p></div>
        <div style='float: right; width: 10px; height: 10px; background: #ffff00'>";
    let renderer = renderer(html, css, 100.0, 80.0);
    let image = renderer.rasterize().expect("rasterize");
    let color = |x: u32, y: u32| {
        let pixel = image.pixel(x, y).expect("pixel");
        (pixel.r, pixel.g, pixel.b)
    };
    assert_eq!(color(5, 5), (255, 0, 0));
    assert_eq!(color(25, 5), (0, 0, 255));
    assert_eq!(color(45, 5), (0, 0, 255));
    assert_eq!(color(60, 5), (0, 255, 0));
    assert_eq!(color(5, 30), (0, 255, 0));
    assert_eq!(color(95, 45), (255, 255, 0));
}

const TEAL: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>\
    <rect width='10' height='10' fill='#008080'/></svg>";

/// Name the colors of pixels: white, red, green, blue, or teal.
fn colors<const N: usize>(renderer: &Renderer, points: [(u32, u32); N]) -> String {
    let image = renderer.rasterize().expect("rasterize");
    points
        .map(|(x, y)| match image.pixel(x, y) {
            Some(Rgba::WHITE) => '.',
            Some(Rgba {
                r: 255, g: 0, b: 0, ..
            }) => 'r',
            Some(Rgba {
                r: 0, g: 128, b: 0, ..
            }) => 'g',
            Some(Rgba {
                r: 0, g: 0, b: 255, ..
            }) => 'b',
            Some(Rgba {
                r: 0,
                g: 128,
                b: 128,
                ..
            }) => 't',
            _ => '?',
        })
        .iter()
        .collect()
}

/// Render with a teal square in place of every image that stylesheets refer to.
fn with_style_images(html: &str, css: &str, width: f32, height: f32) -> Renderer {
    let mut renderer = renderer(html, css, width, height);
    let image = load_image(TEAL.as_bytes(), 0).expect("SVG");
    for url in renderer.missing_style_images() {
        renderer.set_style_image(url, image.clone());
    }
    assert!(renderer.missing_style_images().is_empty());
    let update = renderer.render().expect("render");
    assert!(update.repainted && !update.relaid_out);
    renderer
}

#[test]
fn background_images_are_placed_in_their_box() {
    let html = "<body style='margin:0'><div id=a></div>";
    let base = "#a { width: 40px; height: 30px; padding: 5px; border: 5px solid blue;";
    let points = [
        (2, 25),
        (7, 7),
        (12, 12),
        (20, 20),
        (25, 25),
        (47, 37),
        (52, 25),
    ];
    for (css, expected) in [
        ("background: url(a)", "btttttt"),
        ("background: url(a) no-repeat", "bttrrrr"),
        ("background: url(a) no-repeat content-box", "b.trrr."),
        ("background: url(a) no-repeat right bottom", "brrrrtr"),
        ("background: url(a) no-repeat center", "brrrtrr"),
        ("background: url(a) no-repeat center / cover", "btttttt"),
        ("background: url(a) no-repeat 0 0 / 20px", "btttrrr"),
        ("background: none, url(a) repeat-x", "bttrrrr"),
        ("background: url(a) repeat-y right", "brrrrtt"),
    ] {
        let page = with_style_images(html, &format!("{base} {css} red }}"), 60.0, 50.0);
        assert_eq!(colors(&page, points), expected, "{css}");
    }
    // Without the image, the color shows.
    let page = renderer(
        html,
        &format!("{base} background: url(a) red }}"),
        60.0,
        50.0,
    );
    assert_eq!(colors(&page, points), "brrrrrr");
}

#[test]
fn page_backgrounds_scroll_with_the_page() {
    let html = "<body style='margin:0; height:300px'>";
    let css = "html { background: url(a) no-repeat 0 20px / 10px }";
    let mut page = with_style_images(html, css, 40.0, 40.0);
    assert_eq!(colors(&page, [(5, 5), (5, 25), (15, 25)]), ".t.");
    assert!(page.scroll_viewport_to(0.0, 20.0));
    page.render().expect("render");
    assert_eq!(colors(&page, [(5, 5), (5, 25), (15, 5)]), "t..");
}

#[test]
fn only_images_that_can_show_are_requested() {
    let html = "<link id=s>
        <p id=a>1<p id=b>2<p style='display: none; background: url(c)'>3
        <p style='visibility: hidden; background: url(d)'>4<p style='background: url(a)'>5";
    let mut page = renderer(html, "", 100.0, 100.0);
    let link = page.document().and_then(|it| it.get_element_by_id("s"));
    let sheet = LinkedStylesheet {
        css: "#a { background: url(a) } #b { mask: url(b) }".into(),
        url: "http://x.test/y.css".into(),
    };
    page.set_linked_stylesheets([(link.expect("link"), sheet.into())].into());
    page.render().expect("render");
    let urls: Vec<_> = page
        .missing_style_images()
        .into_iter()
        .map(|url| (url.url.to_string(), url.base.map(|base| base.to_string())))
        .collect();
    let base = Some("http://x.test/y.css".to_owned());
    let expected = [
        ("a".to_owned(), base.clone()),
        ("b".to_owned(), base),
        ("a".to_owned(), None),
    ];
    assert_eq!(urls, expected);
}

#[test]
fn masks_cut_out_the_element() {
    let html = "<body style='margin:0'><div id=a><p style='margin:0; height:10px'></p></div>";
    let css = "#a { width: 20px; height: 20px; background: red;
        mask: url(a) no-repeat right / 10px } p { background: blue }";
    let points = [(5, 7), (15, 2), (15, 7), (15, 12), (15, 17)];
    // Nothing shows while the image is missing.
    assert_eq!(colors(&renderer(html, css, 30.0, 30.0), points), ".....");
    let page = with_style_images(html, css, 30.0, 30.0);
    assert_eq!(colors(&page, points), "..br.");
}

#[test]
fn boxes_overlap_in_the_order_of_their_stacking() {
    let css = "body { margin: 0 } div { width: 20px; height: 20px }
        .a { position: absolute; left: 0; top: 0 } .r { position: relative }
        .red { background: red } .green { background: green } .blue { background: blue }
        .up { margin-top: -20px }";
    for (html, expected) in [
        // Positioned boxes are in front of others, also if they come first.
        ("<div class='a red'></div><div class=blue></div>", 'r'),
        // Among each other, the order of the elements counts.
        ("<div class='a red'></div><div class='r blue'></div>", 'b'),
        (
            "<div class='a red' style='z-index:1'></div><div class='r blue'></div>",
            'r',
        ),
        (
            "<div class='a red' style='z-index:-1'></div><div class=blue></div>",
            'b',
        ),
        ("<div class='a red' style='z-index:-1'></div>", 'r'),
        // Without a position, `z-index` has no effect.
        (
            "<div class=red style='z-index:5'></div><div class='up blue'></div>",
            'b',
        ),
        // A context holds its content together.
        (
            "<div class='r' style='z-index:1'><div class='a red' style='z-index:9'></div></div>
             <div class='a blue' style='z-index:2'></div>",
            'b',
        ),
        (
            "<div class='r'><div class='a red' style='z-index:9'></div></div>
             <div class='a blue' style='z-index:2'></div>",
            'r',
        ),
        // Content behind a context stays in front of its background.
        (
            "<div class='r red' style='z-index:0'><div class='a green' style='z-index:-1'></div>
             </div>",
            'g',
        ),
        // Transforms, opacity, and flex items take part.
        (
            "<div class=red style='transform:translate(0)'></div><div class='up blue'></div>",
            'r',
        ),
        (
            "<div style='display:flex'><div class=red style='z-index:1'></div>
             <div class=blue style='margin-left:-20px'></div></div>",
            'r',
        ),
        (
            "<div class='red' style='position:fixed;top:0'></div><div class='r blue'
             style='z-index:1'></div>",
            'b',
        ),
    ] {
        let page = renderer(html, css, 40.0, 40.0);
        assert_eq!(colors(&page, [(10, 10)]), expected.to_string(), "{html}");
    }
}

#[test]
fn stacked_boxes_are_clipped_and_scrolled_by_their_ancestors() {
    let html = "<body style='margin:0'><div id=s><div id=x></div><div id=y></div></div>";
    let css = "#s { width: 20px; height: 20px; overflow: auto } #x { height: 10px }
        #y { position: relative; width: 50px; height: 50px; background: red }";
    let mut page = renderer(html, css, 60.0, 60.0);
    let points = [(5, 5), (5, 15), (5, 25), (25, 15)];
    assert_eq!(colors(&page, points), ".r..");
    let scroller = page.document().and_then(|it| it.get_element_by_id("s"));
    assert!(page.scroll_to(scroller.expect("scroller"), 0.0, 10.0));
    page.render().expect("render");
    assert_eq!(colors(&page, points), "rr..");

    // The clip does not apply to a box that it does not contain.
    let css = css.replace("relative", "absolute; top: 0");
    let page = renderer(html, &css, 60.0, 60.0);
    assert_eq!(colors(&page, [(25, 5), (25, 25)]), "rr");
}

#[test]
fn hidden_elements_keep_their_place_and_show_visible_children() {
    let html = "<body style='margin:0'><div id=a>abc<div id=b></div></div><div id=c></div>";
    let css = "div { height: 10px } #a { visibility: hidden; height: 40px; background: red;
        border: 5px solid blue } #b { visibility: visible; background: green } #c { background: blue }";
    let page = renderer(html, css, 40.0, 70.0);
    let b = page.document().and_then(|it| it.get_element_by_id("b"));
    let b = page
        .layout()
        .and_then(|it| it.box_for_node(b?))
        .expect("box");
    let y = b.rect.y as u32 + 5;
    assert_eq!(colors(&page, [(2, 2), (10, 8), (10, y), (10, 55)]), "..gb");
}

#[test]
fn deeply_nested_stacking_contexts_are_painted() {
    let html = "<div style='position:relative;z-index:0;overflow:auto;height:900px'>".repeat(100);
    let page = renderer(&html, "", 50.0, 50.0);
    page.rasterize().expect("rasterize");
}

/// The `id` of the element at a point of the viewport.
fn id_at(renderer: &Renderer, x: f32, y: f32) -> &str {
    let Some(node) = renderer.element_at(x, y) else {
        return "nothing";
    };
    let document = renderer.document().expect("document");
    let id = document.attribute(node, "id").expect("element");
    id.unwrap_or("no id")
}

#[test]
fn the_topmost_visible_element_is_found() {
    let mut renderer = renderer(
        "<html id=root><body id=body><div id=low></div><div id=high></div>\
         <div id=clip><div id=long></div></div><div id=open></div><div id=hidden></div>\
         <div id=moved></div></body></html>",
        "body { margin: 0 } div { height: 20px; width: 40px }
         #low, #high { position: absolute; top: 0; left: 0 }
         #low { z-index: 2; width: 20px } #high { z-index: 1 }
         #clip { overflow: hidden; margin-top: 20px } #long { height: 100px }
         #open { pointer-events: none } #hidden { visibility: hidden }
         #moved { transform: translate(50px, 0) }",
        100.0,
        200.0,
    );
    renderer.render().expect("render");
    assert_eq!(id_at(&renderer, 10.0, 10.0), "low");
    assert_eq!(id_at(&renderer, 30.0, 10.0), "high");
    assert_eq!(id_at(&renderer, 10.0, 30.0), "long");
    // Behind the clip, then behind elements that the pointer does not see.
    assert_eq!(id_at(&renderer, 10.0, 50.0), "body");
    assert_eq!(id_at(&renderer, 10.0, 70.0), "body");
    assert_eq!(id_at(&renderer, 10.0, 90.0), "body");
    assert_eq!(id_at(&renderer, 60.0, 90.0), "moved");
    assert_eq!(id_at(&renderer, 60.0, 500.0), "nothing");
}

#[test]
fn words_of_links_are_found_also_after_scrolling() {
    let mut renderer = renderer(
        "<html><body><p id=p>word <a id=a href=x>link</a></p><div></div>\
         <a id=fixed>fixed</a></body></html>",
        "body { margin: 0 } p { margin: 0 0 0 0; padding-top: 50px } div { height: 500px }
         #fixed { position: fixed; top: 0; left: 0 }",
        200.0,
        100.0,
    );
    renderer.render().expect("render");
    let link = renderer.document().unwrap().get_element_by_id("a").unwrap();
    let words = renderer.layout().unwrap().boxes();
    let word = words.iter().find(|word| word.node == Some(link));
    let place = word.expect("word").rect;
    let (x, y) = (place.x + 3.0, place.y + place.height / 2.0);
    assert_eq!(id_at(&renderer, x, y), "a");
    assert_eq!(id_at(&renderer, 3.0, y), "p");
    assert_eq!(id_at(&renderer, 3.0, 8.0), "fixed");
    renderer.scroll_viewport_to(0.0, 30.0);
    renderer.render().expect("render");
    assert_eq!(id_at(&renderer, x, y - 30.0), "a");
    assert_eq!(id_at(&renderer, 3.0, 8.0), "fixed");
}

#[test]
fn the_wheel_scrolls_what_is_below_it() {
    let mut renderer = renderer(
        "<html><body><div id=box><div></div></div><div id=cut><div></div></div><p></p></body></html>",
        "body { margin: 0 } #box, #cut { height: 50px; overflow: auto } #cut { overflow: hidden }
         #box div, #cut div { height: 80px } p { height: 500px }",
        100.0,
        100.0,
    );
    let mut scroll = |y, dy| {
        renderer.render().expect("render");
        renderer.scroll_at(10.0, y, 0.0, dy);
        let element = renderer.document().unwrap().get_element_by_id("box");
        let layout = renderer.layout().unwrap();
        (
            layout.scroll_offset(element.unwrap()).y,
            layout.viewport_scroll().y,
        )
    };
    assert_eq!(scroll(10.0, 20.0), (20.0, 0.0));
    assert_eq!(scroll(10.0, 20.0), (30.0, 0.0));
    // It is at its end.
    assert_eq!(scroll(10.0, 5.0), (30.0, 5.0));
    // The user cannot scroll what is only cut off.
    assert_eq!(scroll(60.0, 5.0), (30.0, 10.0));
}

#[test]
fn form_controls_show_their_state() {
    let html = "<!doctype html><body><input id=text value=mmm><input id=empty placeholder=mmm>
         <input type=password id=hint placeholder=mmm>
         <input type=checkbox id=toggle><input type=password id=secret value=iii>
         <select id=list><option>i<option>mmmmmmmmmm</select>";
    let css = "body { margin: 0 } body * { display: block; width: 60px; height: 20px;
         margin: 0; padding: 2px; border: 1px solid blue; background: white; color: black }
         #toggle { width: 20px }";
    let mut page = renderer(html, css, 80.0, 160.0);
    let find = |page: &Renderer, id: &str| {
        let document = page.document().expect("document");
        document.get_element_by_id(id).expect("control")
    };
    let picture = |page: &mut Renderer| {
        page.render().expect("render");
        page.rasterize().expect("raster")
    };
    // How many dark pixels are inside of a control.
    let ink = |page: &mut Renderer, id: &str| {
        let area = page.element_area(find(page, id)).expect("area");
        let image = picture(page);
        let columns = area.x as u32 + 2..area.right() as u32 - 2;
        let is_dark = |&(x, y): &(u32, u32)| image.pixel(x, y).unwrap().r < 128;
        columns
            .flat_map(|x| (area.y as u32 + 2..area.bottom() as u32 - 2).map(move |y| (x, y)))
            .filter(is_dark)
            .count()
    };
    let text = find(&page, "text");
    let full = ink(&mut page, "text");
    assert!(full > 20, "{full}");
    let hidden = ink(&mut page, "secret");
    page.document_mut().unwrap().set_control_text(text, "");
    assert_eq!(ink(&mut page, "text"), 0);
    // A placeholder is lighter than a text.
    assert!(ink(&mut page, "empty") < full);
    // It is no secret.
    let row = |page: &mut Renderer, id: &str| {
        let area = page.element_area(find(page, id)).expect("area");
        let image = picture(page);
        let pixels = (0..80).flat_map(|x| (2..18).map(move |y| (x, area.y as u32 + y)));
        pixels.map(|(x, y)| image.pixel(x, y)).collect::<Vec<_>>()
    };
    assert_eq!(row(&mut page, "hint"), row(&mut page, "empty"));
    let secret = find(&page, "secret");
    let document = page.document_mut().unwrap();
    document.set_control_text(secret, "mmm");
    assert_eq!(ink(&mut page, "secret"), hidden);

    let toggle = find(&page, "toggle");
    let off = picture(&mut page);
    page.document_mut().unwrap().set_checked(toggle, true);
    assert_ne!(off.to_rgba8(), picture(&mut page).to_rgba8());

    let list = find(&page, "list");
    let short = ink(&mut page, "list");
    let document = page.document_mut().unwrap();
    let long = document.options(list)[1];
    document.select_option(list, Some(long));
    assert!(ink(&mut page, "list") > short);
}

#[test]
fn places_in_texts_are_found() {
    let html = "<!doctype html><body><input id=line value='iiii mmmm'><textarea id=area>iiii
mmmm nnnn</textarea>";
    let css =
        "body { margin: 0 } input, textarea { display: block; margin: 0; border: 0; padding: 0;
         font: 10px/12px sans-serif; width: 40px; height: 12px } textarea { height: 40px }";
    let mut page = renderer(html, css, 80.0, 80.0);
    let document = page.document().expect("document");
    let line = document.get_element_by_id("line").expect("input");
    let area = document.get_element_by_id("area").expect("textarea");
    assert_eq!(page.text_place_at(line, 0.0, 5.0), Some(0));
    assert_eq!(page.text_place_at(area, 0.0, 17.0), Some(0));
    assert_eq!(page.text_place_at(area, 39.0, 17.0), Some(4));
    assert_eq!(page.text_place_at(area, 0.0, 30.0), Some(5));
    let step = |step, place| page.move_text_cursor(area, place, step);
    assert_eq!(step(CursorMove::Down, 0), Some(5));
    // The last words do not fit into the second line.
    assert_eq!(step(CursorMove::Down, 5), Some(10));
    assert_eq!(step(CursorMove::Up, 5), Some(0));
    assert_eq!(step(CursorMove::LineStart, 7), Some(5));
    assert_eq!(step(CursorMove::LineEnd, 0), Some(4));

    // The end of a long line becomes visible with the text cursor.
    let document = page.document_mut().expect("document");
    document.set_text_selection(line, TextSelection::at(9));
    document.set_focus(Some(Focus {
        node: line,
        by_keyboard: true,
    }));
    page.render().expect("render");
    assert!(page.text_place_at(line, 0.0, 5.0) > Some(1));
    assert_eq!(page.text_place_at(line, 39.0, 5.0), Some(9));
}

#[test]
fn images_fit_into_their_boxes() {
    const RED: Rgba = Rgba::new(255, 0, 0, 255);
    const BLUE: Rgba = Rgba::new(0, 0, 255, 255);
    // The left half is red, and the right one is blue.
    let row = [[255, 0, 0, 255].repeat(10), [0, 0, 255, 255].repeat(10)].concat();
    let bitmap = ImageBitmap::from_rgba8(20, 10, &row.repeat(10)).expect("bitmap");
    let bitmap = LoadedImage::from(Arc::new(bitmap));
    let drawing = "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'>\
                   <path fill='#f00' d='M0 0h10v10H0z'/><path fill='#00f' d='M10 0h10v10H10z'/></svg>";
    let drawing = load_image(drawing.as_bytes(), 0).expect("SVG");
    for image in [bitmap, drawing] {
        let pixels = |css: &str, places: [(u32, u32); 3]| {
            let mut renderer = renderer(
                "<!doctype html><img id=x>",
                &format!(
                    "* {{ margin: 0 }} img {{ display: block; width: 10px; height: 10px; {css} }}"
                ),
                40.0,
                40.0,
            );
            let document = renderer.document().expect("document");
            let node = document.get_element_by_id("x").expect("image");
            renderer.set_image(node, image.clone());
            renderer.render().expect("render");
            let image = renderer.rasterize().expect("raster");
            places.map(|(x, y)| image.pixel(x, y).expect("pixel in range"))
        };
        // A drawing keeps its shape even if its box has another one.
        let row = [(2, 5), (7, 5), (12, 5)];
        assert_eq!(pixels("", row), [RED, BLUE, Rgba::WHITE]);
        assert_eq!(pixels("object-fit: cover", row), [RED, BLUE, Rgba::WHITE]);
        let left = "object-fit: cover; object-position: 0";
        assert_eq!(pixels(left, row), [RED, RED, Rgba::WHITE]);
        let right = "object-fit: none; object-position: right top";
        assert_eq!(pixels(right, row), [BLUE, BLUE, Rgba::WHITE]);

        let column = [(2, 1), (2, 5), (2, 9)];
        let contain = [Rgba::WHITE, RED, Rgba::WHITE];
        assert_eq!(pixels("object-fit: contain", column), contain);
        assert_eq!(pixels("object-fit: scale-down", column), contain);
        // It is never larger than it is.
        let large = "object-fit: scale-down; width: 40px; height: 40px";
        let places = [(5, 20), (15, 20), (25, 20)];
        assert_eq!(pixels(large, places), [Rgba::WHITE, RED, BLUE]);
    }
}

#[test]
fn round_corners_cut_the_box_and_its_content() {
    let render = |html: &str, css: &str| {
        let css = format!("body {{ margin: 0 }} div {{ width: 40px; height: 40px }} {css}");
        let mut renderer = renderer(html, &css, 60.0, 60.0);
        renderer.render().expect("render");
        renderer
    };
    let html = "<body id=body><div id=a><div id=b></div></div>";
    let places = [(2, 2), (20, 1), (37, 2), (20, 20), (2, 37), (37, 37)];
    let round = "#a { border-radius: 50%; background: red }";
    assert_eq!(colors(&render(html, round), places), ".r.r..");
    let one = "#a { border-radius: 20px 0 / 20px; background: linear-gradient(red, red) }";
    assert_eq!(colors(&render(html, one), places), ".rrrr.");
    // The content covers the corners unless the box cuts it off.
    let square = "#a { border-radius: 50% } #b { background: red }";
    assert_eq!(colors(&render(html, square), places), "rrrrrr");
    let cut = format!("{square} #a {{ overflow: hidden }}");
    assert_eq!(colors(&render(html, &cut), places), ".r.r..");
    // That holds for positioned content, too.
    let layered = format!("{cut} #a, #b {{ position: relative }}");
    assert_eq!(colors(&render(html, &layered), places), ".r.r..");
    // The border stays visible. Its inner edge is round as well.
    let border = "#a { box-sizing: border-box; border: 5px solid blue; border-radius: 50%;
                       overflow: hidden } #b { background: red }";
    let renderer = render(html, border);
    assert_eq!(colors(&renderer, places), ".b.r..");
    assert_eq!(
        colors(&renderer, [(2, 20), (37, 20), (20, 7), (8, 8)]),
        "bbrb"
    );

    // The mouse pointer does not find what is cut off.
    let renderer = render(html, &cut);
    assert_eq!(id_at(&renderer, 20.0, 20.0), "b");
    assert_eq!(id_at(&renderer, 2.0, 2.0), "body");
    let renderer = render(html, round);
    assert_eq!(id_at(&renderer, 1.0, 38.0), "b");

    // Images do not need `overflow`.
    let image = "<body><img id=a style='display: block; border-radius: 50%'>";
    let renderer = render(image, "img { width: 40px; height: 40px }");
    assert_eq!(colors(&renderer, places), ".?.?..");

    // An inline element on two lines is round at its ends.
    let css = "body { font: 20px/30px sans-serif } span { background: red; border-radius: 9px }";
    let corners = |html: &str| -> Vec<String> {
        let renderer = render(html, css);
        let document = renderer.document().expect("document");
        let node = document.get_element_by_id("a").expect("span");
        let boxes = renderer.layout().expect("layout").boxes_for_node(node);
        let rects = boxes.map(|part| part.rect);
        rects
            .map(|rect| {
                let (left, right) = (rect.x as u32 + 1, rect.right() as u32 - 2);
                let (top, bottom) = (rect.y as u32 + 1, rect.bottom() as u32 - 2);
                let places = [(left, top), (right, top), (right, bottom), (left, bottom)];
                colors(&renderer, places)
            })
            .collect()
    };
    let two_lines = "<body><span id=a>&nbsp;&nbsp;<br>&nbsp;&nbsp;</span>";
    assert_eq!(corners(two_lines), [".rr.", "r..r"]);
    let one_line = "<body><span id=a>&nbsp;&nbsp;&nbsp;</span>";
    assert_eq!(corners(one_line), ["...."]);
}

#[test]
fn shadows_and_gradients_are_painted() {
    let render = |css: &str| {
        let css = format!(
            "body {{ margin: 0 }}
             div {{ position: absolute; left: 10px; top: 10px; width: 20px; height: 20px; {css} }}"
        );
        let mut renderer = renderer("<div></div>", &css, 60.0, 60.0);
        renderer.render().expect("render");
        renderer
    };
    let places = [(8, 20), (12, 20), (20, 20), (28, 20), (32, 20), (36, 20)];
    let shadow = |css: &str| colors(&render(css), places);
    // Nothing shows behind the box, even if it is transparent.
    assert_eq!(shadow("box-shadow: 4px 0 red"), "....r.");
    assert_eq!(shadow("box-shadow: 0 0 0 4px red"), "r...r.");
    // The first shadow is on top.
    assert_eq!(
        shadow("box-shadow: 0 0 0 4px red, 0 0 0 10px blue"),
        "r...rb"
    );
    assert_eq!(shadow("box-shadow: inset 5px 0 red"), ".r....");
    let both = "background: green; box-shadow: inset 0 0 0 4px red, 4px 0 blue";
    assert_eq!(shadow(both), ".rgrb.");
    assert_eq!(shadow("box-shadow: 0 0 6px 2px red"), "?...??");

    let halves = "linear-gradient(to right, red 50%, blue 50%)";
    assert_eq!(shadow(&format!("background: {halves}")), ".rbb..");
    assert_eq!(
        shadow(&format!("background: {halves} 0 / 10px 100%")),
        ".rrb.."
    );
    assert_eq!(
        shadow(&format!(
            "background: {halves} 0 / 10px 100% no-repeat green"
        )),
        ".rgg.."
    );
    let radial = "background: radial-gradient(circle 5px, red 99%, blue)";
    assert_eq!(shadow(radial), ".brb..");
    let conic = "background: conic-gradient(red 50%, blue 0)";
    assert_eq!(shadow(conic), ".brr..");
    let mask = "background: red; mask: linear-gradient(to right, #000 50%, #0000 50%)";
    assert_eq!(shadow(mask), ".r....");
    // Gradients are not requested.
    let css = "div { background: linear-gradient(red, blue), url(a.png) }";
    let mut renderer = renderer("<div>a</div>", css, 60.0, 60.0);
    renderer.render().expect("render");
    assert_eq!(renderer.missing_style_images().len(), 1);
}

#[test]
fn generated_and_sticky_boxes_are_painted() {
    // A block `::before` with a background paints above the element's own.
    let painted = renderer(
        "<body style='margin:0'><div id=a></div></body>",
        "#a { height: 20px; background: blue } \
         #a::before { content: ''; display: block; height: 10px; background: red }",
        40.0,
        40.0,
    );
    assert_eq!(colors(&painted, [(5, 5), (5, 15)]), "rb");

    // A sticky box stays at the top of the viewport while scrolling.
    let mut sticky = renderer(
        "<body style='margin:0'><div style='height:200px'><div id=s></div></div></body>",
        "#s { position: sticky; top: 0; height: 20px; background: red }",
        40.0,
        40.0,
    );
    assert_eq!(colors(&sticky, [(5, 5), (5, 30)]), "r.");
    assert!(sticky.scroll_viewport_to(0.0, 50.0));
    sticky.render().expect("render");
    assert_eq!(colors(&sticky, [(5, 5), (5, 25)]), "r.");
}
