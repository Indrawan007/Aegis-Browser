use aegis_html::{Token, TokenAttribute, Tokenizer};

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokenizer = Tokenizer::new();
    tokenizer.feed_str(input);
    tokenizer.finish();
    let mut tokens = Vec::new();
    while let Some(token) = tokenizer.next_token() {
        tokens.push(token);
    }
    tokens
}

fn merged(mut tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    for token in tokens.drain(..) {
        if let Token::Characters(text) = token {
            if let Some(Token::Characters(previous)) = out.last_mut() {
                previous.push_str(&text);
                continue;
            }
            out.push(Token::Characters(text));
        } else {
            out.push(token);
        }
    }
    out
}

fn chunked(input: &str, chunk_size: usize) -> Vec<Token> {
    let mut tokenizer = Tokenizer::new();
    let chars: Vec<char> = input.chars().collect();
    for chunk in chars.chunks(chunk_size) {
        let text: String = chunk.iter().collect();
        tokenizer.feed_str(&text);
    }
    tokenizer.finish();
    let mut tokens = Vec::new();
    while let Some(token) = tokenizer.next_token() {
        tokens.push(token);
    }
    merged(tokens)
}

fn attr(name: &str, value: &str) -> TokenAttribute {
    TokenAttribute {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn text_entities_and_numeric_references() {
    assert_eq!(
        tokenize("a &amp; b &#65; &#x42; &unknown; &notit; &#0; &#x1F600;"),
        vec![Token::Characters(
            "a & b A B &unknown; \u{00AC}it; \u{FFFD} \u{1F600}".to_owned()
        )]
    );
    // Legacy forms without semicolons decode in text, and C1 codes map per spec.
    assert_eq!(
        tokenize("&copy &nbsp &#128 &#x80"),
        vec![Token::Characters(
            "\u{00A9} \u{00A0} \u{20AC} \u{20AC}".to_owned()
        )]
    );
    // Numeric references without digits are literal text.
    assert_eq!(
        tokenize("&#; &#x;"),
        vec![Token::Characters("&#; &#x;".to_owned())]
    );
}

#[test]
fn tags_attributes_and_case_normalization() {
    assert_eq!(
        tokenize("<DIV ID=x class='a b' data-y=\"c&amp;d\" disabled>t</DIV>"),
        vec![
            Token::StartTag {
                name: "div".to_owned(),
                attributes: vec![
                    attr("id", "x"),
                    attr("class", "a b"),
                    attr("data-y", "c&d"),
                    attr("disabled", ""),
                ],
                self_closing: false,
            },
            Token::Characters("t".to_owned()),
            Token::EndTag {
                name: "div".to_owned(),
            },
        ]
    );
}

#[test]
fn duplicate_attributes_first_wins_and_self_closing_flag() {
    assert_eq!(
        tokenize("<br/><input a=1 a=2 B = '3' />text"),
        vec![
            Token::StartTag {
                name: "br".to_owned(),
                attributes: Vec::new(),
                self_closing: true,
            },
            Token::StartTag {
                name: "input".to_owned(),
                attributes: vec![attr("a", "1"), attr("b", "3")],
                self_closing: true,
            },
            Token::Characters("text".to_owned()),
        ]
    );
}

#[test]
fn comments_bogus_comments_and_cdata() {
    assert_eq!(
        tokenize("<!--a--!><!----><!---><?pi?><!x><![CDATA[y]]><!--unclosed"),
        vec![
            Token::Comment("a".to_owned()),
            Token::Comment(String::new()),
            Token::Comment(String::new()),
            Token::Comment("?pi?".to_owned()),
            Token::Comment("x".to_owned()),
            Token::Comment("[CDATA[y]]".to_owned()),
            Token::Comment("unclosed".to_owned()),
        ]
    );
    // Comment terminators at chunk boundaries behave the same as whole input.
    for input in ["<!--a-->", "<!-->", "<!--->", "<!--a--!>", "<!--a-b--c-->"] {
        let expected = merged(tokenize(input));
        for size in 1..=3 {
            assert_eq!(
                chunked(input, size),
                expected,
                "input={input:?} size={size}"
            );
        }
    }
}

#[test]
fn doctype_variants() {
    assert_eq!(
        tokenize("<!DOCTYPE html>"),
        vec![Token::Doctype {
            name: Some("html".to_owned()),
            public_id: None,
            system_id: None,
            force_quirks: false,
        }]
    );
    assert_eq!(
        tokenize("<!doctype html PUBLIC \"pub\" 'sys'>"),
        vec![Token::Doctype {
            name: Some("html".to_owned()),
            public_id: Some("pub".to_owned()),
            system_id: Some("sys".to_owned()),
            force_quirks: false,
        }]
    );
    assert_eq!(
        tokenize("<!doctype>"),
        vec![Token::Doctype {
            name: None,
            public_id: None,
            system_id: None,
            force_quirks: true,
        }]
    );
    assert_eq!(
        tokenize("<!doctype html SYSTEM 'sys'>"),
        vec![Token::Doctype {
            name: Some("html".to_owned()),
            public_id: None,
            system_id: Some("sys".to_owned()),
            force_quirks: false,
        }]
    );
}

#[test]
fn nul_replacement_newline_normalization_and_eof_cleanup() {
    assert_eq!(
        tokenize("a\0b\r\nc\rd"),
        vec![Token::Characters("a\u{FFFD}b\nc\nd".to_owned())]
    );
    assert_eq!(
        tokenize("a < b > c"),
        vec![Token::Characters("a < b > c".to_owned())]
    );
    assert_eq!(tokenize("<div"), Vec::new());
    assert_eq!(tokenize("</"), vec![Token::Characters("</".to_owned())]);
    assert_eq!(tokenize("&amp"), vec![Token::Characters("&".to_owned())]);
    assert_eq!(tokenize("<!--"), vec![Token::Comment(String::new())]);
}

#[test]
fn multi_char_attributes_and_attribute_entity_rules() {
    assert_eq!(
        tokenize("<a title=\"&notit;&amp=1&amp;x\" href='?a=1&b=2'>"),
        vec![Token::StartTag {
            name: "a".to_owned(),
            attributes: vec![attr("title", "&notit;&amp=1&x"), attr("href", "?a=1&b=2")],
            self_closing: false,
        }]
    );
    // Unquoted values stop at whitespace or '>'.
    assert_eq!(
        tokenize("<p a=1 b=two>c"),
        vec![
            Token::StartTag {
                name: "p".to_owned(),
                attributes: vec![attr("a", "1"), attr("b", "two")],
                self_closing: false,
            },
            Token::Characters("c".to_owned()),
        ]
    );
}

#[test]
fn character_boundary_chunking_preserves_tokens() {
    let inputs = [
        "plain text &amp; more",
        "<div id=x class='a b'>hello<br>world</div>",
        "<!DOCTYPE html PUBLIC \"pub\" 'sys'><!-- c --><p>&notit; &#x1F600;</p>",
        "<a title=\"&amp;x&#65;\">t</a>",
        "<!--> <!---> <!x> <?pi?>",
        "a\0b\r\nc\rd&copy",
    ];
    for input in inputs {
        let expected = merged(tokenize(input));
        for size in 1..=5 {
            assert_eq!(
                chunked(input, size),
                expected,
                "input={input:?} size={size}"
            );
        }
    }
}
