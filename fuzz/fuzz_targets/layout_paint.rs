#![no_main]

use aegis_compositor::{
    CompositorError, Rgba, SoftwareRasterizer, decode_frame, encode_frame,
};
use aegis_html::{HtmlParser, ParserLimits};
use aegis_layout::{LayoutEngine, Viewport};
use aegis_renderer::{FontShaper, paint::build_frame};
use aegis_style::StyleEngine;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Reserve roughly half the input for HTML and half for an author stylesheet.
    let input = if data.len() > 64 * 1024 {
        &data[..64 * 1024]
    } else {
        data
    };
    let (html_bytes, css_bytes) = input.split_at(input.len() / 2);
    let html = String::from_utf8_lossy(html_bytes);
    let css = String::from_utf8_lossy(css_bytes);

    let limits = ParserLimits {
        max_nodes: 5_000,
        max_depth: 64,
    };
    let mut parser = HtmlParser::with_limits(limits);
    if parser.feed(&html).is_err() {
        return;
    }
    if parser.finish().is_err() {
        return;
    }
    let document = parser.into_document();
    assert!(document.check_invariants().is_ok());

    let mut engine = StyleEngine::new();
    engine.add_author_css(&css);
    let Ok(styles) = engine.compute_styles(&document) else {
        return;
    };

    let viewport = Viewport::new(64.0, 64.0);
    let engine = LayoutEngine::new(viewport);
    let Ok(layout) = engine.layout_with_shaper(&document, &styles, &FontShaper) else {
        return;
    };
    for layout_box in layout.boxes() {
        assert!(layout_box.rect.x.is_finite());
        assert!(layout_box.rect.y.is_finite());
        assert!(layout_box.rect.width.is_finite());
        assert!(layout_box.rect.height.is_finite());
        assert!(layout_box.rect.width >= 0.0);
        assert!(layout_box.rect.height >= 0.0);
        assert!(layout_box.scroll_width.is_finite());
        assert!(layout_box.scroll_height.is_finite());
    }

    let frame = match build_frame(&document, &styles, &layout, Rgba::WHITE) {
        Ok(frame) => frame,
        Err(CompositorError::LimitExceeded(_)) => return,
        Err(error) => panic!("layout produced an invalid frame: {error}"),
    };
    let encoded = encode_frame(&frame).expect("validated frame must encode");
    let decoded = decode_frame(&encoded).expect("encoded frame must decode");
    assert_eq!(decoded, frame);

    let image = SoftwareRasterizer::new()
        .rasterize(&frame)
        .expect("validated frame must rasterize");
    assert_eq!(image.width(), 64);
    assert_eq!(image.height(), 64);
});
