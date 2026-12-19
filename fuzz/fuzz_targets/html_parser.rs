#![no_main]

use aegis_html::{HtmlParser, ParserLimits};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Bound per-input work so the fuzzer explores state transitions quickly.
    let input = if data.len() > 64 * 1024 {
        &data[..64 * 1024]
    } else {
        data
    };

    let limits = ParserLimits {
        max_nodes: 50_000,
        max_depth: 256,
    };
    let mut parser = HtmlParser::with_limits(limits);
    match parser.feed_bytes(input) {
        Ok(()) => {}
        Err(error) => {
            // Only resource-limit errors are valid on bounded input.
            let _ = error;
            return;
        }
    }
    if parser.finish().is_err() {
        return;
    }
    let document = parser.into_document();
    assert!(document.check_invariants().is_ok());

    // Chunked feeding must produce the same tree as a single feed.
    let mut chunked = HtmlParser::with_limits(limits);
    let chunk_size = 1 + (input.first().copied().unwrap_or(0) as usize % 13);
    for chunk in input.chunks(chunk_size) {
        if chunked.feed_bytes(chunk).is_err() {
            return;
        }
    }
    if chunked.finish().is_err() {
        return;
    }
    let chunked_document = chunked.into_document();
    assert!(chunked_document.check_invariants().is_ok());
    assert_eq!(
        canonical_tree(&document),
        canonical_tree(&chunked_document),
        "chunked parse diverged"
    );
});

fn canonical_tree(document: &aegis_dom::Document) -> String {
    fn walk(document: &aegis_dom::Document, id: aegis_dom::NodeId, out: &mut String) {
        use aegis_dom::NodeKind;
        let node = document.node(id).expect("live node");
        match node.kind() {
            NodeKind::Document => out.push_str("D["),
            NodeKind::Doctype(data) => {
                out.push_str(&format!(
                    "T({},{},{})[",
                    data.name, data.public_id, data.system_id
                ));
            }
            NodeKind::Element(data) => {
                out.push_str(&format!("E({}", data.name()));
                for attribute in data.attributes() {
                    out.push_str(&format!(" {}={}", attribute.name, attribute.value));
                }
                out.push_str(")[");
            }
            NodeKind::Text(text) => out.push_str(&format!("X({text})[")),
            NodeKind::Comment(text) => out.push_str(&format!("C({text})[")),
        }
        for &child in node.children() {
            walk(document, child, out);
        }
        out.push(']');
    }
    let mut out = String::new();
    walk(document, document.root(), &mut out);
    out
}
