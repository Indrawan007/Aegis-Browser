#![no_main]

use aegis_html::{HtmlParser, ParserLimits};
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
        max_nodes: 20_000,
        max_depth: 128,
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
    engine.add_user_css(&css);
    let Ok(styles) = engine.compute_styles(&document) else {
        return;
    };
    for (node, style) in styles.iter() {
        assert!(document.node(node).is_ok_and(|node| node.is_element()));
        assert!(style.font_size.is_finite());
    }
});
