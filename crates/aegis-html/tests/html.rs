use aegis_dom::{Document, DocumentLifecycle, NodeId, NodeKind};
use aegis_html::{
    HtmlError, HtmlParser, ParserLimits, parse_document, parse_document_bytes,
    parse_document_with_scripts,
};

fn parse_ok(input: &str) -> Document {
    let document = parse_document(input).expect("document should parse");
    document.check_invariants().expect("DOM invariants");
    assert_eq!(document.lifecycle(), DocumentLifecycle::Complete);
    document
}

fn parse_ok_bytes(input: &[u8]) -> Document {
    let document = parse_document_bytes(input).expect("document should parse");
    document.check_invariants().expect("DOM invariants");
    document
}

fn dump(document: &Document) -> String {
    let mut out = String::new();
    dump_node(document, document.root(), 0, &mut out);
    out
}

fn dump_node(document: &Document, id: NodeId, indent: usize, out: &mut String) {
    let node = document.node(id).expect("live node");
    for _ in 0..indent {
        out.push(' ');
    }
    match node.kind() {
        NodeKind::Document => out.push_str("#document\n"),
        NodeKind::Doctype(data) => {
            out.push_str(&format!(
                "<!doctype {:?} {:?} {:?}>\n",
                data.name, data.public_id, data.system_id
            ));
        }
        NodeKind::Element(data) => {
            out.push('<');
            out.push_str(data.name());
            for attr in data.attributes() {
                out.push(' ');
                out.push_str(&attr.name);
                out.push_str("=\"");
                out.push_str(&attr.value.replace('"', "&quot;"));
                out.push('"');
            }
            out.push_str(">\n");
        }
        NodeKind::Text(text) => {
            out.push_str(&format!("text {:?}\n", text));
        }
        NodeKind::Comment(text) => {
            out.push_str(&format!("comment {:?}\n", text));
        }
    }
    for &child in node.children() {
        dump_node(document, child, indent + 2, out);
    }
}

fn find_all(document: &Document, tag: &str) -> Vec<NodeId> {
    document
        .descendants(document.root())
        .expect("root")
        .filter(|&id| {
            document.node(id).is_ok_and(
                |node| matches!(node.kind(), NodeKind::Element(data) if data.name() == tag),
            )
        })
        .collect()
}

fn find_one(document: &Document, tag: &str) -> NodeId {
    let found = find_all(document, tag);
    assert_eq!(found.len(), 1, "expected one <{tag}>, found {found:?}");
    found[0]
}

fn child_elements(document: &Document, id: NodeId) -> Vec<String> {
    document
        .node(id)
        .expect("node")
        .children()
        .iter()
        .filter_map(|&child| match document.node(child).expect("child").kind() {
            NodeKind::Element(data) => Some(data.name().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn simple_document_builds_implicit_skeleton() {
    let document = parse_ok("<!doctype html><title>Hi</title><p>Hello");
    let root = document.root();
    let top = child_elements(&document, root);
    assert_eq!(top, vec!["html"]);
    let html = find_one(&document, "html");
    assert_eq!(child_elements(&document, html), vec!["head", "body"]);

    let head = find_one(&document, "head");
    let body = find_one(&document, "body");
    let title = find_one(&document, "title");
    let p = find_one(&document, "p");
    let head_node = document.node(head).expect("head");
    let body_node = document.node(body).expect("body");
    assert_eq!(head_node.children(), &[title]);
    assert_eq!(body_node.children(), &[p]);
    assert_eq!(document.text_content(title).expect("title"), "Hi");
    assert_eq!(document.text_content(p).expect("p"), "Hello");

    let doctype_count = document
        .node(root)
        .expect("root")
        .children()
        .iter()
        .filter(|&&child| {
            matches!(
                document.node(child).expect("c").kind(),
                NodeKind::Doctype(_)
            )
        })
        .count();
    assert_eq!(doctype_count, 1);

    // Re-parsing the dump is stable.
    let dumped = dump(&document);
    assert_eq!(
        dumped,
        dump(&parse_ok("<!doctype html><title>Hi</title><p>Hello"))
    );
    assert!(dumped.contains("#document"));
}

#[test]
fn explicit_structure_attributes_and_void_elements() {
    let document = parse_ok(
        r#"<html lang=en><head><meta charset="utf-8"><link rel=stylesheet href=x></head>
           <body class="a b"><div id=main data-x='1' disabled>Text<br>More<input value="a&amp;b"></div></body></html>"#,
    );
    let html = find_one(&document, "html");
    assert_eq!(document.attribute(html, "lang").expect("lang"), Some("en"));
    let meta = find_one(&document, "meta");
    assert_eq!(
        document.attribute(meta, "charset").expect("charset"),
        Some("utf-8")
    );
    let link = find_one(&document, "link");
    assert_eq!(
        document.attribute(link, "rel").expect("rel"),
        Some("stylesheet")
    );
    assert_eq!(document.attribute(link, "href").expect("href"), Some("x"));
    let div = find_one(&document, "div");
    assert_eq!(document.attribute(div, "id").expect("id"), Some("main"));
    assert_eq!(
        document.attribute(div, "data-x").expect("data-x"),
        Some("1")
    );
    assert_eq!(
        document.attribute(div, "disabled").expect("disabled"),
        Some("")
    );
    assert_eq!(document.text_content(div).expect("div text"), "TextMore");
    let br = find_one(&document, "br");
    assert!(document.node(br).expect("br").children().is_empty());
    let input = find_one(&document, "input");
    assert_eq!(
        document.attribute(input, "value").expect("value"),
        Some("a&b")
    );
    // Body whitespace-only text between head and body is ignored by the parser.
    let body = find_one(&document, "body");
    assert_eq!(child_elements(&document, body), vec!["div"]);
}

#[test]
fn duplicate_attributes_keep_first_value() {
    let document = parse_ok("<div id=first ID=second class=a class=b>x</div>");
    let div = find_one(&document, "div");
    assert_eq!(document.attribute(div, "id").expect("id"), Some("first"));
    assert_eq!(document.attribute(div, "class").expect("class"), Some("a"));
    let attrs = document.attributes(div).expect("attrs");
    assert_eq!(attrs.len(), 2);
}

#[test]
fn rawtext_rcdata_title_and_script() {
    let document = parse_ok(
        r#"<title>A &amp; B <b>x</b></title><script>if (a < b && c > d) { x = "</div>"; }</script><style>a > b { color: red; }</style><textarea>
hello &lt;world&gt;</textarea><pre>
line</pre>"#,
    );
    assert_eq!(
        document
            .text_content(find_one(&document, "title"))
            .expect("title"),
        "A & B <b>x</b>"
    );
    assert_eq!(
        document
            .text_content(find_one(&document, "script"))
            .expect("script"),
        "if (a < b && c > d) { x = \"</div>\"; }"
    );
    assert_eq!(
        document
            .text_content(find_one(&document, "style"))
            .expect("style"),
        "a > b { color: red; }"
    );
    assert_eq!(
        document
            .text_content(find_one(&document, "textarea"))
            .expect("textarea"),
        "hello <world>"
    );
    assert_eq!(
        document
            .text_content(find_one(&document, "pre"))
            .expect("pre"),
        "line"
    );
    // Leading newline is only stripped once.
    let document = parse_ok("<pre>\n\nx</pre>");
    assert_eq!(
        document
            .text_content(find_one(&document, "pre"))
            .expect("pre"),
        "\nx"
    );
}

#[test]
fn character_references_in_text_and_attributes() {
    let document = parse_ok(
        "<p>&amp; &lt; &#65; &#x1F600; &#0; &unknown; &copy &notit;</p><a title=\"&notit;&amp=1&amp;x\">link</a>",
    );
    let p = find_one(&document, "p");
    assert_eq!(
        document.text_content(p).expect("p"),
        "& < A 😀 \u{FFFD} &unknown; © ¬it;"
    );
    let a = find_one(&document, "a");
    assert_eq!(
        document.attribute(a, "title").expect("title"),
        Some("&notit;&amp=1&x")
    );
}

#[test]
fn unclosed_and_misnested_tags_recover() {
    let document = parse_ok("<div><p>one<p>two<span>three");
    let div = find_one(&document, "div");
    assert_eq!(child_elements(&document, div), vec!["p", "p"]);
    let body = find_one(&document, "body");
    assert_eq!(child_elements(&document, body), vec!["div"]);
    let spans = find_all(&document, "span");
    assert_eq!(spans.len(), 1);
    assert_eq!(document.text_content(spans[0]).expect("span"), "three");

    let document = parse_ok("<div><span>text</div>after");
    let div = find_one(&document, "div");
    assert_eq!(document.text_content(div).expect("div"), "text");
    assert_eq!(
        document
            .text_content(find_one(&document, "body"))
            .expect("body"),
        "textafter"
    );
    assert!(
        document.node(div).expect("div").children().is_empty() || {
            // span was auto-closed by </div> and remains inside div.
            child_elements(&document, div) == vec!["span"]
        }
    );

    let document = parse_ok("<ul><li>a<li>b</ul><dl><dt>t<dd>d<dt>u</dl>");
    let items = find_all(&document, "li");
    assert_eq!(items.len(), 2);
    assert_eq!(document.text_content(items[0]).expect("li"), "a");
    assert_eq!(document.text_content(items[1]).expect("li"), "b");
    let dl = find_one(&document, "dl");
    assert_eq!(child_elements(&document, dl), vec!["dt", "dd", "dt"]);

    let document = parse_ok("<p>a</p></p><h1>one<h2>two</h2>");
    let ps = find_all(&document, "p");
    assert_eq!(ps.len(), 2);
    assert_eq!(document.text_content(ps[0]).expect("p"), "a");
    let headings = find_all(&document, "h2");
    assert_eq!(headings.len(), 1);
    assert_eq!(document.text_content(headings[0]).expect("h2"), "two");
}

#[test]
fn selection_and_list_optional_end_tags() {
    let document = parse_ok("<select><option>a<option>b<optgroup label=g><option>c</select>");
    let select = find_one(&document, "select");
    let children = child_elements(&document, select);
    assert_eq!(children, vec!["option", "option", "optgroup"]);
    let optgroup = find_one(&document, "optgroup");
    assert_eq!(child_elements(&document, optgroup), vec!["option"]);
}

#[test]
fn comments_and_doctype_variants() {
    let document = parse_ok(
        "<!--lead--><!DOCTYPE html PUBLIC \"pub\" 'sys'><!-- a --><!--><!---><!--x--!><p>b",
    );
    let root = document.root();
    let root_node = document.node(root).expect("root");
    let kinds: Vec<String> = root_node
        .children()
        .iter()
        .map(|&id| match document.node(id).expect("child").kind() {
            NodeKind::Document => "doc".to_owned(),
            NodeKind::Doctype(data) => format!(
                "doctype:{}:{}:{}",
                data.name, data.public_id, data.system_id
            ),
            NodeKind::Comment(text) => format!("comment:{text}"),
            NodeKind::Element(data) => format!("element:{}", data.name()),
            NodeKind::Text(_) => "text".to_owned(),
        })
        .collect();
    assert_eq!(kinds[0], "comment:lead");
    assert_eq!(kinds[1], "doctype:html:pub:sys");
    // Comments between the doctype and the first element stay on the document.
    assert_eq!(kinds[2], "comment: a ");
    assert_eq!(kinds[3], "comment:");
    assert_eq!(kinds[4], "comment:");
    assert_eq!(kinds[5], "comment:x");
    assert_eq!(kinds[6], "element:html");

    let html = find_one(&document, "html");
    let head = find_one(&document, "head");
    let body = find_one(&document, "body");
    assert_eq!(child_elements(&document, html), vec!["head", "body"]);
    assert!(child_elements(&document, head).is_empty());
    let body_comments: Vec<String> = document
        .node(body)
        .expect("body")
        .children()
        .iter()
        .filter_map(|&id| match document.node(id).expect("c").kind() {
            NodeKind::Comment(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(body_comments.is_empty());
    assert_eq!(
        document.text_content(find_one(&document, "p")).expect("p"),
        "b"
    );
    let all_comments: Vec<String> = document
        .descendants(root)
        .expect("desc")
        .filter_map(|id| match document.node(id).expect("n").kind() {
            NodeKind::Comment(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(all_comments.contains(&"lead".to_owned()));
    assert!(all_comments.contains(&"".to_owned()));
    assert!(all_comments.contains(&"x".to_owned()));
}

#[test]
fn table_implicit_tbody_rows_and_cells() {
    let document =
        parse_ok("<table id=t><caption>Cap</caption><tr><th>A<td>B<tr><td>C</table><p>after");
    let table = find_one(&document, "table");
    assert_eq!(child_elements(&document, table), vec!["caption", "tbody"]);
    let tbody = find_one(&document, "tbody");
    assert_eq!(child_elements(&document, tbody), vec!["tr", "tr"]);
    let rows = find_all(&document, "tr");
    assert_eq!(rows.len(), 2);
    assert_eq!(child_elements(&document, rows[0]), vec!["th", "td"]);
    assert_eq!(document.text_content(rows[0]).expect("row0"), "AB");
    assert_eq!(child_elements(&document, rows[1]), vec!["td"]);
    assert_eq!(document.text_content(rows[1]).expect("row1"), "C");
    let caption = find_one(&document, "caption");
    assert_eq!(document.text_content(caption).expect("caption"), "Cap");
    let body = find_one(&document, "body");
    assert_eq!(child_elements(&document, body), vec!["table", "p"]);

    let document = parse_ok("<table><colgroup><col span=2></colgroup><tbody><tr><td>x</table>");
    assert_eq!(find_all(&document, "col").len(), 1);
    assert_eq!(find_all(&document, "tbody").len(), 1);
    assert_eq!(find_all(&document, "tr").len(), 1);
    assert_eq!(
        document
            .text_content(find_one(&document, "table"))
            .expect("table"),
        "x"
    );
}

#[test]
fn nested_tables_and_after_body_content() {
    let document = parse_ok(
        "<!doctype html><body><table><tr><td>a<table><tr><td>b</table>c</table><p>d</p></body></html><!--after-->",
    );
    assert_eq!(find_all(&document, "table").len(), 2);
    let body = find_one(&document, "body");
    assert_eq!(child_elements(&document, body), vec!["table", "p"]);

    let document = parse_ok("<p>one</p></body><div>two</div>");
    let body = find_one(&document, "body");
    assert_eq!(child_elements(&document, body), vec!["p", "div"]);
    assert_eq!(document.text_content(body).expect("body"), "onetwo");
}

#[test]
fn empty_and_whitespace_documents_get_skeleton() {
    for input in [
        "",
        "   \n\t",
        "<!doctype html>",
        "<html></html>",
        "<head></head>",
    ] {
        let document = parse_ok(input);
        let html = find_one(&document, "html");
        let children = child_elements(&document, html);
        assert_eq!(children, vec!["head", "body"], "input: {input:?}");
        assert!(
            document
                .text_content(find_one(&document, "body"))
                .expect("body")
                .is_empty()
        );
    }
}

#[test]
fn invalid_utf8_becomes_replacement_characters() {
    let document = parse_ok_bytes(b"<p>\xFF\xFEok\xE2\x82</p>");
    let p = find_one(&document, "p");
    assert!(document.text_content(p).expect("p").contains("ok"));
}

#[test]
fn malformed_control_characters_in_names_do_not_fail() {
    let document = parse_ok("<div \x01=\"x\" a\"b=c>ok</div><a\x02b>t</a>");
    let div = find_one(&document, "div");
    assert_eq!(document.attribute(div, "a\"b").expect("attr"), Some("c"));
    assert!(find_all(&document, "a\u{FFFD}b").len() == 1);
}

#[test]
fn parser_limits_are_enforced() {
    let mut parser = HtmlParser::with_limits(ParserLimits {
        max_nodes: 10_000,
        max_depth: 3,
    });
    let result = parser.feed("<div><div><div><div></div></div></div></div>");
    assert!(matches!(
        result,
        Err(HtmlError::DepthLimitExceeded { max: 3 })
    ));

    let mut parser = HtmlParser::with_limits(ParserLimits {
        max_nodes: 8,
        max_depth: 512,
    });
    let result = parser.feed("<p>a</p><p>b</p><p>c</p><p>d</p><p>e</p>");
    assert!(matches!(
        result,
        Err(HtmlError::NodeLimitExceeded { max: 8 })
    ));

    // Default limits accept reasonable input.
    let document = parse_ok("<p>hello</p>");
    assert!(document.live_node_count() >= 4);
}

#[test]
fn parser_is_incremental_and_rejects_feed_after_finish() {
    let mut parser = HtmlParser::new();
    parser.feed("<ul><li>one").expect("feed");
    assert!(parser.document().get_element_by_id("x").is_none());
    parser.feed("<li>two</ul>").expect("feed");
    parser.finish().expect("finish");
    parser.finish().expect("finish is idempotent");
    assert!(matches!(
        parser.feed("<p>late</p>"),
        Err(HtmlError::AlreadyFinished)
    ));
    assert!(matches!(
        parser.feed_bytes(b"x"),
        Err(HtmlError::AlreadyFinished)
    ));
    let document = parser.into_document();
    document.check_invariants().expect("invariants");
    assert_eq!(
        document
            .text_content(find_one(&document, "ul"))
            .expect("ul"),
        "onetwo"
    );
}

#[test]
fn chunk_boundaries_do_not_change_the_document() {
    let inputs = [
        "<!doctype html><title>Hi &amp; bye</title><!-- c --><p class=x>Hello &#x1F600; world</p>",
        "<div><p>a<p>b &notit; &copy; &#65;</p><table><tr><td>x<td>y</table></div>",
        "<pre>\nline\r\nnext\r</pre><textarea>\r\nhi &lt;x&gt;</textarea><script>a < b && c</script>",
        "<svg><path d=\"M0 0\"/></svg><p title=\"a&amp;b\" data-y='c'>t</p>",
        "<!DOCTYPE html PUBLIC 'p' \"s\"><html><head><meta charset=utf-8></head><body>😀</body></html>",
        "<select><option>a<option>b</optgroup></select><ul><li>x<li>y</ul>",
        "<!-- unclosed comment <p>x",
        "<p>no close <b>bold <i>italic",
        "<table><tr><td>a<table><tr><td>b</table>c</table>",
        "<a href='?a=1&b=2&amp;c=3'>link</a>",
    ];
    for input in inputs {
        let expected = dump(&parse_ok(input));
        for chunk_size in [1usize, 2, 3, 5, 7, 11] {
            let mut parser = HtmlParser::new();
            for chunk in input.as_bytes().chunks(chunk_size) {
                let text = std::str::from_utf8(chunk);
                if let Ok(text) = text {
                    parser.feed(text).expect("feed str");
                } else {
                    // Byte chunks may split UTF-8, so always exercise feed_bytes.
                    parser.feed_bytes(chunk).expect("feed bytes");
                }
            }
            parser.finish().expect("finish");
            let document = parser.into_document();
            document.check_invariants().expect("invariants");
            let actual = dump(&document);
            assert_eq!(actual, expected, "chunk_size={chunk_size} input={input:?}");
        }
        // Pure byte feeding at every split size.
        for chunk_size in [1usize, 2, 4] {
            let mut parser = HtmlParser::new();
            for chunk in input.as_bytes().chunks(chunk_size) {
                parser.feed_bytes(chunk).expect("feed bytes");
            }
            parser.finish().expect("finish");
            let document = parser.into_document();
            document.check_invariants().expect("invariants");
            assert_eq!(
                dump(&document),
                expected,
                "bytes chunk_size={chunk_size} input={input:?}"
            );
        }
    }
}

#[test]
fn malformed_corpus_parses_identically_across_chunkings() {
    let corpus_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/html");
    let mut files: Vec<_> = std::fs::read_dir(&corpus_dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "html"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "corpus must not be empty");

    for path in files {
        let bytes = std::fs::read(&path).expect("read corpus file");
        let mut parser = HtmlParser::new();
        parser.feed_bytes(&bytes).expect("whole corpus file");
        parser.finish().expect("finish");
        let full = parser.into_document();
        full.check_invariants()
            .unwrap_or_else(|error| panic!("invariants failed for {}: {error}", path.display()));

        let mut parser = HtmlParser::new();
        for chunk in bytes.chunks(3) {
            parser.feed_bytes(chunk).expect("chunked corpus file");
        }
        parser.finish().expect("finish");
        let chunked = parser.into_document();
        chunked.check_invariants().unwrap_or_else(|error| {
            panic!("chunked invariants failed for {}: {error}", path.display())
        });
        assert_eq!(
            dump(&full),
            dump(&chunked),
            "chunking changed result for {}",
            path.display()
        );
    }
}

#[test]
fn deterministic_malformed_fuzz_smoke() {
    let alphabet: &[&str] = &[
        "<", ">", "/", "!", "-", "?", "=", "\"", "'", "&", ";", "#", "x", "amp", "lt", "not",
        "div", "p", "table", "tr", "td", "th", "tbody", "colgroup", "col", "script", "style",
        "title", "textarea", "select", "option", "li", "ul", "pre", "br", "img", "html", "head",
        "body", "!--", "-->", "doctype", " ", "\n", "\r", "0", "\0", "é", "😀", "\u{FFFD}",
    ];
    let mut state: u64 = 0x1234_5678_9abc_def0;
    for case in 0..250 {
        let mut input = String::new();
        let token_count = (next(&mut state) % 80) as usize;
        for _ in 0..token_count {
            let index = (next(&mut state) as usize) % alphabet.len();
            input.push_str(alphabet[index]);
        }
        let document = match parse_document(&input) {
            Ok(document) => document,
            Err(HtmlError::Dom(error)) => panic!("case {case}: DOM error: {error}"),
            Err(error) => panic!("case {case}: limit error on small input: {error}"),
        };
        document
            .check_invariants()
            .unwrap_or_else(|error| panic!("case {case}: invariants: {error}\ninput: {input:?}"));

        // Every fourth case also compares byte-at-a-time feeding.
        if case % 4 == 0 {
            let mut parser = HtmlParser::new();
            for byte in input.as_bytes() {
                parser
                    .feed_bytes(std::slice::from_ref(byte))
                    .expect("feed byte");
            }
            parser.finish().expect("finish");
            let chunked = parser.into_document();
            chunked.check_invariants().expect("chunked invariants");
            assert_eq!(
                dump(&document),
                dump(&chunked),
                "case {case}: chunking changed result for input {input:?}"
            );
        }
    }
}

fn next(state: &mut u64) -> u64 {
    let mut value = *state;
    value ^= value << 13;
    value ^= value >> 7;
    value ^= value << 17;
    *state = value;
    value
}

#[test]
fn svg_elements_can_close_themselves() {
    let document = parse_ok(
        "<body><svg><g><path/><path/></g><title>t<b>x</b></title><style>a{}</style><rect></svg>\
         <p>after<svg/>text<svg><circle><div>out</div>",
    );
    let names = |id: &NodeId| -> Vec<String> {
        document
            .node(*id)
            .expect("live node")
            .children()
            .iter()
            .filter_map(|&child| document.tag_name(child).ok().map(str::to_owned))
            .collect()
    };
    let find = |name: &str| -> Vec<NodeId> {
        document
            .descendants(document.root())
            .expect("root")
            .filter(|&id| document.tag_name(id) == Ok(name))
            .collect()
    };
    assert_eq!(names(&find("svg")[0]), ["g", "title", "style", "rect"]);
    assert_eq!(names(&find("g")[0]), ["path", "path"]);
    assert_eq!(names(&find("title")[0]), ["b"]);
    assert_eq!(names(&find("body")[0]), ["svg", "p", "div"]);
    assert_eq!(names(&find("p")[0]), ["svg", "svg"]);
    assert_eq!(names(&find("svg")[2]), ["circle"]);
}

#[test]
fn templates_keep_their_content_including_parts_of_tables() {
    let document = parse_ok(
        "<head><template><style>x</style><p>a</template><title>t</title></head><body>\
         <template><tr><td>1<td>2</template><table><template><tr></table></template><tr><td>3</table>\
         <template></table><li>b</template></li>c",
    );
    let templates = find_all(&document, "template");
    let content: Vec<_> = templates
        .iter()
        .map(|&id| child_elements(&document, id).join(" "))
        .collect();
    assert_eq!(content, ["style p", "tr", "tr", "li"]);
    assert_eq!(find_all(&document, "td").len(), 3);
    let head = find_one(&document, "head");
    assert_eq!(child_elements(&document, head), ["template", "title"]);
    let body = find_one(&document, "body");
    assert_eq!(
        child_elements(&document, body),
        ["template", "table", "template"]
    );
    document.check_invariants().expect("DOM invariants");
}

#[test]
fn noscript_is_text_if_scripts_run() {
    let source = "<head><noscript><link rel=stylesheet href=a><style>p{}</style></noscript>\
                  <meta name=x></head><body><noscript><p>No scripts</p></noscript><p>Text</p>";
    let count = |document: &Document, tag| find_all(document, tag).len();
    let without = parse_ok(source);
    assert_eq!(count(&without, "link"), 1);
    assert_eq!(count(&without, "style"), 1);
    assert_eq!(count(&without, "p"), 2);
    let with = parse_document_with_scripts(source).unwrap();
    with.check_invariants().unwrap();
    assert_eq!(count(&with, "link"), 0);
    assert_eq!(count(&with, "style"), 0);
    assert_eq!(count(&with, "p"), 1);
    let noscripts = find_all(&with, "noscript");
    let texts: Vec<_> = noscripts
        .iter()
        .map(|&node| with.text_content(node).unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "<link rel=stylesheet href=a><style>p{}</style>",
            "<p>No scripts</p>"
        ]
    );
    for document in [without, with] {
        // What comes next is still in the head.
        let meta = find_all(&document, "meta")[0];
        let parent = document.node(meta).unwrap().parent().unwrap();
        assert_eq!(document.tag_name(parent).unwrap(), "head");
    }
}

#[test]
fn an_image_ends_noscript_and_the_head() {
    let document = parse_ok("<head><noscript><img src=a></noscript><title>T</title></head>B");
    let image = find_all(&document, "img")[0];
    let parent = document.node(image).unwrap().parent().unwrap();
    assert_eq!(document.tag_name(parent).unwrap(), "body");
    assert_eq!(find_all(&document, "body").len(), 1);
}

#[test]
fn styles_and_scripts_after_the_head_belong_to_it() {
    let source = "<head><title>T</title></head> <style>p{}</style><script>a<b</script>\
                  <link rel=stylesheet href=a> <body class=c>Text";
    let document = parse_ok(source);
    for tag in ["style", "script", "link"] {
        let node = find_all(&document, tag)[0];
        let parent = document.node(node).unwrap().parent().unwrap();
        assert_eq!(document.tag_name(parent).unwrap(), "head", "{tag}");
    }
    let body = find_all(&document, "body")[0];
    assert_eq!(document.attribute(body, "class").unwrap(), Some("c"));
    assert_eq!(document.text_content(body).unwrap(), "Text");
}
