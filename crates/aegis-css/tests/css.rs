use aegis_css::{
    Color, ColorScheme, Length, LengthComparison, LengthContext, LengthUnit, MediaContext,
    MediaFeature, MediaQueryList, MediaType, NthPattern, PseudoClass, Rule, SelectorList,
    SimpleSelector, Specificity, Stylesheet, Token, tokenize,
};

fn parse_selector(input: &str) -> SelectorList {
    SelectorList::parse_str(input).unwrap_or_else(|| panic!("selector did not parse: {input}"))
}

#[test]
fn tokenizer_emits_core_token_kinds() {
    assert_eq!(
        tokenize("a{color:#fff;width:10.5px;opacity:50%;margin:-2em 0 .5e2}"),
        vec![
            Token::Ident("a".to_owned()),
            Token::LeftBrace,
            Token::Ident("color".to_owned()),
            Token::Colon,
            Token::Hash {
                value: "fff".to_owned(),
                id: true,
            },
            Token::Semicolon,
            Token::Ident("width".to_owned()),
            Token::Colon,
            Token::Dimension {
                value: 10.5,
                integer: false,
                unit: "px".to_owned(),
            },
            Token::Semicolon,
            Token::Ident("opacity".to_owned()),
            Token::Colon,
            Token::Percentage(50.0),
            Token::Semicolon,
            Token::Ident("margin".to_owned()),
            Token::Colon,
            Token::Dimension {
                value: -2.0,
                integer: true,
                unit: "em".to_owned(),
            },
            Token::Whitespace,
            Token::Number {
                value: 0.0,
                integer: true,
            },
            Token::Whitespace,
            Token::Number {
                value: 50.0,
                integer: false,
            },
            Token::RightBrace,
        ]
    );
}

#[test]
fn tokenizer_handles_escapes_comments_strings_and_urls() {
    assert_eq!(
        tokenize(r#""a\"b" '\41 B' /* c */ url( img.png ) url("q.png")"#),
        vec![
            Token::String("a\"b".to_owned()),
            Token::Whitespace,
            Token::String("AB".to_owned()),
            Token::Whitespace,
            Token::Whitespace,
            Token::Url("img.png".to_owned()),
            Token::Whitespace,
            Token::Function("url".to_owned()),
            Token::String("q.png".to_owned()),
            Token::RightParen,
        ]
    );
    assert_eq!(tokenize("/* unterminated"), Vec::new());
    assert_eq!(tokenize("url(bad url)"), vec![Token::BadUrl]);
    assert_eq!(
        tokenize("'line\nbreak'"),
        vec![
            Token::BadString,
            Token::Whitespace,
            Token::Ident("break".to_owned()),
            // EOF inside a string emits a (possibly empty) string token.
            Token::String(String::new()),
        ]
    );
    // Escaped ')' inside a bad URL does not terminate the bad-url token.
    assert_eq!(
        tokenize("url(a\"b\\)c) after"),
        vec![
            Token::BadUrl,
            Token::Whitespace,
            Token::Ident("after".to_owned()),
        ]
    );
}

#[test]
fn parser_builds_rules_declarations_and_media() {
    let sheet = Stylesheet::parse(
        "body { color: red; margin: 0 auto !important; }\n\
         @media (min-width: 600px) { .a > #b { display: flex } }\n\
         c { width: 10px }",
    );
    assert_eq!(sheet.rules.len(), 3);
    let Rule::Style(first) = &sheet.rules[0] else {
        panic!("expected style rule");
    };
    assert_eq!(first.selectors.0.len(), 1);
    assert_eq!(first.declarations.len(), 2);
    assert_eq!(first.declarations[0].name, "color");
    assert!(!first.declarations[0].important);
    assert_eq!(first.declarations[1].name, "margin");
    assert!(first.declarations[1].important);
    assert_eq!(first.declarations[1].value.len(), 3);

    let Rule::Media(media) = &sheet.rules[1] else {
        panic!("expected media rule");
    };
    let context = MediaContext {
        width: 800.0,
        ..MediaContext::default()
    };
    assert!(media.query.matches(&context));
    assert!(!media.query.matches(&MediaContext {
        width: 500.0,
        ..MediaContext::default()
    }));
    assert_eq!(media.rules.len(), 1);
}

#[test]
fn malformed_css_is_recovered_or_ignored_without_panic() {
    let inputs = [
        "",
        "a { color: }",
        "a { color red }",
        "a { color: red",
        "@media { a { color: red } }",
        "@media (min-width: ) { a { color: red } }",
        "a > { color: red }",
        "a { color: rgb(1, 2) }",
        "a { unknown: ??? }",
        "}}}]]])",
        "<!-- a { color: red } -->",
        "a { b: c; ; ; d: e }",
        "a { content: \"unterminated",
    ];
    for input in inputs {
        let sheet = Stylesheet::parse(input);
        let _ = sheet.rules.len();
    }

    let sheet =
        Stylesheet::parse("a { color: red } @media screen { b { color: blue } } c { width: 10px }");
    assert_eq!(sheet.rules.len(), 3);
}

#[test]
fn selector_specificity_and_ast() {
    let list = parse_selector(r#"#id .a[href^="https"]:not(.x) > p::before"#);
    assert_eq!(list.0.len(), 1);
    let selector = &list.0[0];
    assert_eq!(selector.specificity, Specificity::new(1, 3, 2));
    assert!(selector.has_pseudo_element());
    assert_eq!(selector.compounds.len(), 3);
    assert_eq!(selector.combinators.len(), 2);

    let list = parse_selector("div, .a, #b");
    assert_eq!(list.0.len(), 3);
    assert_eq!(list.0[0].specificity, Specificity::new(0, 0, 1));
    assert_eq!(list.0[1].specificity, Specificity::new(0, 1, 0));
    assert_eq!(list.0[2].specificity, Specificity::new(1, 0, 0));

    let list = parse_selector(":is(#a, .b) .c");
    assert_eq!(list.0[0].specificity, Specificity::new(1, 1, 0));
    let list = parse_selector(":where(#a, .b) .c");
    assert_eq!(list.0[0].specificity, Specificity::new(0, 1, 0));

    assert!(SelectorList::parse_str("").is_none());
    assert!(SelectorList::parse_str("div >").is_none());
    assert!(SelectorList::parse_str(":unknown").is_none());
    assert!(SelectorList::parse_str("#123").is_none());
    assert!(SelectorList::parse_str("a::before span").is_none());
}

#[test]
fn nth_child_patterns() {
    let selector = parse_selector("li:nth-child(2n+1)");
    let PseudoClass::NthChild(pattern) = nth_pseudo(&selector) else {
        panic!("expected nth-child");
    };
    assert_eq!(*pattern, NthPattern { a: 2, b: 1 });
    assert!(pattern.matches(1));
    assert!(pattern.matches(3));
    assert!(!pattern.matches(2));

    let selector = parse_selector("li:nth-child(-n+3)");
    let PseudoClass::NthChild(pattern) = nth_pseudo(&selector) else {
        panic!("expected nth-child");
    };
    assert!(pattern.matches(1));
    assert!(pattern.matches(3));
    assert!(!pattern.matches(4));

    let selector = parse_selector("li:nth-child(odd)");
    let PseudoClass::NthChild(pattern) = nth_pseudo(&selector) else {
        panic!("expected nth-child");
    };
    assert_eq!(*pattern, NthPattern { a: 2, b: 1 });

    let selector = parse_selector("li:nth-child(n)");
    let PseudoClass::NthChild(pattern) = nth_pseudo(&selector) else {
        panic!("expected nth-child");
    };
    assert_eq!(*pattern, NthPattern { a: 1, b: 0 });
}

fn nth_pseudo(list: &SelectorList) -> &PseudoClass {
    for simple in &list.0[0].compounds[0].simples {
        if let SimpleSelector::PseudoClass(pseudo) = simple {
            return pseudo;
        }
    }
    panic!("no pseudo-class");
}

#[test]
fn attribute_selectors_parse_operators_and_flags() {
    let list = parse_selector(
        r#"[href][target=_blank][class~="a b"][lang|=en][href^=https][src$=".png"][title*=x i]"#,
    );
    let simples = &list.0[0].compounds[0].simples;
    assert_eq!(simples.len(), 7);
    assert!(matches!(
        simples[0],
        SimpleSelector::Attribute(aegis_css::AttributeSelector { operator: None, .. })
    ));
    assert!(matches!(
        &simples[6],
        SimpleSelector::Attribute(aegis_css::AttributeSelector {
            case_insensitive: true,
            ..
        })
    ));
}

#[test]
fn media_queries_evaluate_types_ranges_and_preferences() {
    let query = MediaQueryList::parse_str("screen and (min-width: 600px)").expect("query");
    assert!(query.matches(&MediaContext {
        width: 800.0,
        ..MediaContext::default()
    }));
    assert!(!query.matches(&MediaContext {
        width: 500.0,
        ..MediaContext::default()
    }));

    let query = MediaQueryList::parse_str("(width >= 600px)").expect("query");
    assert!(query.matches(&MediaContext {
        width: 600.0,
        ..MediaContext::default()
    }));
    assert!(!query.matches(&MediaContext {
        width: 599.0,
        ..MediaContext::default()
    }));

    for text in [
        "(max-width: calc(1120px - 1px))",
        "(width <= min(1119px, 100em))",
    ] {
        let query = MediaQueryList::parse_str(text).expect("query");
        let matches = |width| {
            query.matches(&MediaContext {
                width,
                ..MediaContext::default()
            })
        };
        assert_eq!([1119.0, 1120.0].map(matches), [true, false], "{text}");
    }

    let query = MediaQueryList::parse_str("print, (prefers-color-scheme: dark)").expect("query");
    assert!(query.matches(&MediaContext {
        color_scheme: ColorScheme::Dark,
        ..MediaContext::default()
    }));
    assert!(!query.matches(&MediaContext {
        color_scheme: ColorScheme::Light,
        ..MediaContext::default()
    }));
    assert!(query.matches(&MediaContext {
        media_type: MediaType::Print,
        color_scheme: ColorScheme::Light,
        ..MediaContext::default()
    }));

    let query = MediaQueryList::parse_str("not screen").expect("query");
    assert!(!query.matches(&MediaContext::default()));

    let query = MediaQueryList::parse_str("(orientation: landscape)").expect("query");
    assert!(query.matches(&MediaContext::default()));
    let query = MediaQueryList::parse_str("(height < 500px)").expect("query");
    assert!(query.matches(&MediaContext {
        height: 400.0,
        ..MediaContext::default()
    }));
    let feature = MediaFeature::Width(LengthComparison::Eq, 100.0);
    assert!(feature.matches(&MediaContext {
        width: 100.0,
        ..MediaContext::default()
    }));
}

#[test]
fn colors_and_lengths_parse_and_resolve() {
    let parse_color = |text: &str| Color::parse(&aegis_css::parse_component_values(text));

    assert_eq!(parse_color("#fff"), Some(Color::rgb(255, 255, 255)));
    assert_eq!(parse_color("#ff000080"), Some(Color::rgba(255, 0, 0, 128)));
    assert_eq!(parse_color("red"), Some(Color::rgb(255, 0, 0)));
    assert_eq!(parse_color("rebeccapurple"), Some(Color::rgb(102, 51, 153)));
    assert_eq!(parse_color("rgb(255, 0, 0)"), Some(Color::rgb(255, 0, 0)));
    assert_eq!(
        parse_color("rgba(255, 0, 0, 50%)"),
        Some(Color::rgba(255, 0, 0, 128))
    );
    assert_eq!(
        parse_color("rgb(255 0 0 / 0.5)"),
        Some(Color::rgba(255, 0, 0, 128))
    );
    assert_eq!(
        parse_color("hsl(0, 100%, 50%)"),
        Some(Color::rgb(255, 0, 0))
    );
    assert_eq!(
        parse_color("hsl(120 100% 25%)"),
        Some(Color::rgb(0, 128, 0))
    );
    assert_eq!(parse_color("not-a-color"), None);
    assert_eq!(parse_color("#12"), None);

    let context = LengthContext {
        font_size: 16.0,
        root_font_size: 20.0,
        viewport_width: 1000.0,
        viewport_height: 500.0,
    };
    let length = |text: &str| Length::parse(&aegis_css::parse_component_values(text));
    assert_eq!(length("10px"), Some(Length::new(10.0, LengthUnit::Px)));
    assert_eq!(length("0"), Some(Length::new(0.0, LengthUnit::Px)));
    assert_eq!(
        length("2em").and_then(|value| value.to_px(&context)),
        Some(32.0)
    );
    assert_eq!(
        length("2rem").and_then(|value| value.to_px(&context)),
        Some(40.0)
    );
    assert_eq!(
        length("10vw").and_then(|value| value.to_px(&context)),
        Some(100.0)
    );
    assert_eq!(
        length("1in").and_then(|value| value.to_px(&context)),
        Some(96.0)
    );
    assert_eq!(length("10"), None);
    assert_eq!(length("10furlong"), None);
}

#[test]
fn deterministic_malformed_fuzz_smoke() {
    let alphabet = b"abc{}[]():;,@#.%/*!\\\"' 0123456789-+\n\r\t<>&";
    let mut state = 0x1234_5678_u64;
    for _ in 0..2000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let len = (state as usize) % 96;
        let mut input = String::with_capacity(len);
        for _ in 0..len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            input.push(alphabet[(state as usize) % alphabet.len()] as char);
        }
        let sheet = Stylesheet::parse(&input);
        let _ = sheet.rules.len();
        let _ = SelectorList::parse_str(&input);
        let _ = MediaQueryList::parse_str(&input);
        let _ = Color::parse(&aegis_css::parse_component_values(&input));
    }
}

#[test]
fn corpus_stylesheets_parse_deterministically() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/css");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("css corpus dir")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "css"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "css corpus should contain fixtures");
    for path in files {
        let input = std::fs::read_to_string(&path).expect("read css fixture");
        let first = Stylesheet::parse(&input);
        let second = Stylesheet::parse(&input);
        assert_eq!(first, second, "parse is deterministic for {path:?}");
        // Every fixture is valid enough to produce at least one rule.
        assert!(!first.rules.is_empty(), "no rules parsed from {path:?}");
    }
}
