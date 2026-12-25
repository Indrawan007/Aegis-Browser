use aegis_css::{Color, ColorScheme, MediaContext, MediaType};
use aegis_dom::{Document, NodeId};
use aegis_html::parse_document;
use aegis_style::{
    AlignItems, AlignSelf, BorderStyle, BoxArea, BoxSizing, Clear, ComputedStyle, Direction,
    Display, FlexBasis, FlexDirection, FlexWrap, Float, FontStyle, GridAutoFlow, GridTemplate,
    ImageRepeat, ImageSize, JustifyContent, LineHeight, ListStyleType, MarginValue, Overflow,
    PaddingValue, PseudoKind, Size, StyleEngine, TextAlign, TrackSize, UnicodeBidi, VerticalAlign,
    WhiteSpace,
};

fn parse(html: &str) -> Document {
    let document = parse_document(html).expect("HTML should parse");
    document.check_invariants().expect("DOM invariants");
    document
}

fn by_id(document: &Document, id: &str) -> NodeId {
    document.get_element_by_id(id).expect("element id exists")
}

fn computed_for_with_engine(engine: &StyleEngine, document: &Document, id: &str) -> ComputedStyle {
    let id = by_id(document, id);
    engine.compute_style(document, id).expect("style computes")
}

fn computed(html: &str, css: &str, id: &str) -> ComputedStyle {
    let document = parse(html);
    let mut engine = StyleEngine::new();
    engine.add_author_css(css);
    computed_for_with_engine(&engine, &document, id)
}

fn computed_with_media(html: &str, css: &str, id: &str, media: MediaContext) -> ComputedStyle {
    let document = parse(html);
    let mut engine = StyleEngine::with_media(media);
    engine.add_author_css(css);
    computed_for_with_engine(&engine, &document, id)
}

#[test]
fn user_agent_defaults_apply() {
    let document = parse(
        "<!doctype html><html id=root><head><style id=s></style></head>\
         <body id=body><h1 id=h>Title</h1><p id=p>text <strong id=b>bold</strong>\
         <em id=i>em</em></p><div id=d></div><custom id=c></custom>\
         <table id=t><tr id=tr><td id=td>cell</td></tr></table></body></html>",
    );
    let engine = StyleEngine::new();
    let styles = engine.compute_styles(&document).expect("styles");

    let html = styles.get(by_id(&document, "root")).expect("html style");
    assert_eq!(html.display, Display::Block);
    let body = styles.get(by_id(&document, "body")).expect("body style");
    assert_eq!(body.display, Display::Block);
    assert_eq!(body.margin_top, MarginValue::Px(8.0));
    assert_eq!(body.margin_right, MarginValue::Px(8.0));
    assert_eq!(body.margin_bottom, MarginValue::Px(8.0));
    assert_eq!(body.margin_left, MarginValue::Px(8.0));

    let style_el = styles.get(by_id(&document, "s")).expect("style style");
    assert_eq!(style_el.display, Display::None);
    let h1 = styles.get(by_id(&document, "h")).expect("h1 style");
    assert_eq!(h1.display, Display::Block);
    assert_eq!(h1.font_size, 32.0);
    assert_eq!(h1.font_weight, 700);
    let p = styles.get(by_id(&document, "p")).expect("p style");
    assert_eq!(p.display, Display::Block);
    let b = styles.get(by_id(&document, "b")).expect("strong style");
    assert_eq!(b.font_weight, 700);
    let i = styles.get(by_id(&document, "i")).expect("em style");
    assert_eq!(i.font_style, FontStyle::Italic);
    let div = styles.get(by_id(&document, "d")).expect("div style");
    assert_eq!(div.display, Display::Block);
    let custom = styles.get(by_id(&document, "c")).expect("custom style");
    assert_eq!(custom.display, Display::Inline);
    let table = styles.get(by_id(&document, "t")).expect("table style");
    assert_eq!(table.display, Display::Table);
    let tr = styles.get(by_id(&document, "tr")).expect("tr style");
    assert_eq!(tr.display, Display::TableRow);
    let td = styles.get(by_id(&document, "td")).expect("td style");
    assert_eq!(td.display, Display::TableCell);
}

#[test]
fn cascade_origins_importance_specificity_and_source_order() {
    let html = "<div id=x class='a b' style='color: navy'><span id=y class=a>text</span></div>";

    // Inline beats ID specificity for normal declarations.
    let s = computed(html, "#x { color: red; } .a { color: green; }", "x");
    assert_eq!(s.color, Color::rgb(0, 0, 128));

    // Author !important beats inline normal.
    let s = computed(
        "<div id=x style='color: navy'>x</div>",
        "#x { color: red !important; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));

    // Inline !important beats author !important.
    let s = computed(
        "<div id=x style='color: navy !important'>x</div>",
        "#x { color: red !important; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 0, 128));

    // Specificity ordering: ID > class/attribute/pseudo-class > type.
    let s = computed(
        "<div id=x class=a data-k=v>x</div>",
        "div { color: red; } [data-k] { color: green; } .a { color: blue; } #x { color: purple; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(128, 0, 128));

    // Source order resolves ties and later !important wins within an origin.
    let s = computed(
        "<div id=x class=a>x</div>",
        ".a { color: red; } .a { color: blue; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 0, 255));
    let s = computed(
        "<div id=x class=a>x</div>",
        ".a { color: red !important; } .a { color: blue !important; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 0, 255));

    // User normal beats UA normal; user important beats author important; UA
    // important beats user important.
    let document = parse("<p id=p>x</p>");
    let mut engine = StyleEngine::new();
    engine.add_user_css("p { color: green; }");
    let s = computed_for_with_engine(&engine, &document, "p");
    assert_eq!(s.color, Color::rgb(0, 128, 0));

    let document = parse("<p id=p>x</p>");
    let mut engine = StyleEngine::new();
    engine.add_user_css("p { color: green !important; }");
    engine.add_author_css("p { color: red !important; }");
    let s = computed_for_with_engine(&engine, &document, "p");
    assert_eq!(s.color, Color::rgb(0, 128, 0));
}

#[test]
fn invalid_and_unsupported_declarations_are_ignored_safely() {
    let s = computed(
        "<div id=x class=a>x</div>",
        ".a { color: red; } #x { color: definitely-not-a-color; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));

    // Invalid higher-priority shorthand must not erase a valid longhand.
    let s = computed(
        "<div id=x class=a>x</div>",
        ".a { margin-top: 4px; padding-left: 7px; } #x { margin: 1px bogus; padding: -2px; }",
        "x",
    );
    assert_eq!(s.margin_top, MarginValue::Px(4.0));
    assert_eq!(s.padding_left, PaddingValue::Px(7.0));

    // Unknown property and malformed declaration block do not panic.
    let s = computed(
        "<div id=x style='unknown-prop: 10px; color: teal; broken; width: 5px !important'>x</div>",
        "totally-unknown: value; @media (min-width: 1px) { #x { height: 3px } }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 128, 128));
    assert_eq!(s.width, Size::Px(5.0));
    assert_eq!(s.height, Size::Px(3.0));
}

#[test]
fn shorthand_expansion_and_component_values() {
    let s = computed(
        "<div id=x>x</div>",
        "#x { margin: 1px 2px 3px 4px; padding: 10px 20px; \
         border: 2px solid rgb(1, 2, 3); overflow: hidden auto; }",
        "x",
    );
    assert_eq!(s.margin_top, MarginValue::Px(1.0));
    assert_eq!(s.margin_right, MarginValue::Px(2.0));
    assert_eq!(s.margin_bottom, MarginValue::Px(3.0));
    assert_eq!(s.margin_left, MarginValue::Px(4.0));
    assert_eq!(s.padding_top, PaddingValue::Px(10.0));
    assert_eq!(s.padding_right, PaddingValue::Px(20.0));
    assert_eq!(s.padding_bottom, PaddingValue::Px(10.0));
    assert_eq!(s.padding_left, PaddingValue::Px(20.0));
    assert_eq!(s.border_top_width, 2.0);
    assert_eq!(s.border_bottom_width, 2.0);
    assert_eq!(s.border_left_style, BorderStyle::Solid);
    assert_eq!(s.border_top_color, Color::rgb(1, 2, 3));
    assert_eq!(s.overflow_x, Overflow::Hidden);
    assert_eq!(s.overflow_y, Overflow::Auto);

    // Later longhand overrides earlier shorthand and vice versa by source order.
    let s = computed(
        "<div id=x>x</div>",
        "#x { border: 1px solid red; border-left-width: 9px; border-color: blue; }",
        "x",
    );
    assert_eq!(s.border_top_width, 1.0);
    assert_eq!(s.border_left_width, 9.0);
    assert_eq!(s.border_top_color, Color::rgb(0, 0, 255));
    assert_eq!(s.border_left_color, Color::rgb(0, 0, 255));

    let s = computed(
        "<div id=x>x</div>",
        "#x { border-width: 1px 2px; border-style: solid dashed; border-color: red green blue; }",
        "x",
    );
    assert_eq!(s.border_top_width, 1.0);
    assert_eq!(s.border_right_width, 2.0);
    assert_eq!(s.border_bottom_width, 1.0);
    assert_eq!(s.border_left_width, 2.0);
    assert_eq!(s.border_top_style, BorderStyle::Solid);
    assert_eq!(s.border_right_style, BorderStyle::Dashed);
    assert_eq!(s.border_bottom_style, BorderStyle::Solid);
    assert_eq!(s.border_left_style, BorderStyle::Dashed);
    assert_eq!(s.border_top_color, Color::rgb(255, 0, 0));
    assert_eq!(s.border_right_color, Color::rgb(0, 128, 0));
    assert_eq!(s.border_bottom_color, Color::rgb(0, 0, 255));
    assert_eq!(s.border_left_color, Color::rgb(0, 128, 0));

    // Shorthand with auto/none resets all its longhands.
    let s = computed(
        "<div id=x>x</div>",
        "#x { margin: 5px; margin: auto 2px; border: 3px solid red; border: none; }",
        "x",
    );
    assert_eq!(s.margin_top, MarginValue::Auto);
    assert_eq!(s.margin_right, MarginValue::Px(2.0));
    assert_eq!(s.margin_bottom, MarginValue::Auto);
    assert_eq!(s.margin_left, MarginValue::Px(2.0));
    assert_eq!(s.border_top_style, BorderStyle::None);
    assert_eq!(s.border_top_width, 0.0);
    assert_eq!(s.border_top_color, s.color);
}

#[test]
fn background_font_overflow_flow_and_grid_properties() {
    let s = computed(
        "<div id=x>x</div>",
        "#x { background: #112233; display: flex; flex-flow: column wrap; \
              flex: 2 0 30px; justify-content: space-between; align-items: center; \
              align-self: flex-end; order: -3; overflow: auto; }",
        "x",
    );
    assert_eq!(s.background_color, Color::rgb(0x11, 0x22, 0x33));
    assert_eq!(s.display, Display::Flex);
    assert_eq!(s.flex_direction, FlexDirection::Column);
    assert_eq!(s.flex_wrap, FlexWrap::Wrap);
    assert_eq!(s.flex_grow, 2.0);
    assert_eq!(s.flex_shrink, 0.0);
    assert_eq!(s.flex_basis, FlexBasis::Px(30.0));
    assert_eq!(s.justify_content, JustifyContent::SpaceBetween);
    assert_eq!(s.align_items, AlignItems::Center);
    assert_eq!(s.align_self, AlignSelf::FlexEnd);
    assert_eq!(s.order, -3);
    assert_eq!(s.overflow_x, Overflow::Auto);
    assert_eq!(s.overflow_y, Overflow::Auto);

    let s = computed(
        "<div id=x>x</div>",
        "#x { font: italic bold 20px/1.5 'Open Sans', serif; text-align: center; \
              display: grid; grid-template-columns: 80px 1fr auto; \
              grid-template-rows: minmax unsupported; grid-auto-flow: column dense; \
              gap: 4px 8px; }",
        "x",
    );
    assert_eq!(s.font_style, FontStyle::Italic);
    assert_eq!(s.font_weight, 700);
    assert_eq!(s.font_size, 20.0);
    assert_eq!(s.line_height, LineHeight::Number(1.5));
    assert_eq!(
        s.font_family,
        vec!["Open Sans".to_owned(), "serif".to_owned()]
    );
    assert_eq!(s.text_align, TextAlign::Center);
    assert_eq!(s.display, Display::Grid);
    assert_eq!(
        s.grid_template_columns,
        GridTemplate::Tracks(vec![
            TrackSize::Px(80.0),
            TrackSize::Fr(1.0),
            TrackSize::Auto
        ])
    );
    // Invalid value for grid-template-rows is ignored while other declarations apply.
    assert_eq!(s.grid_template_rows, GridTemplate::None);
    assert_eq!(s.grid_auto_flow, GridAutoFlow::ColumnDense);
    assert_eq!(s.row_gap, PaddingValue::Px(4.0));
    assert_eq!(s.column_gap, PaddingValue::Px(8.0));

    let s = computed(
        "<div id=x>x</div>",
        "#x { background: red url(bg.png) no-repeat center / cover; font: normal 400 12px/2 Arial; }",
        "x",
    );
    assert_eq!(s.background_color, Color::rgb(255, 0, 0));
    assert_eq!(s.font_family, vec!["Arial".to_owned()]);
    assert_eq!(s.font_weight, 400);
    assert_eq!(s.font_size, 12.0);
    assert_eq!(s.line_height, LineHeight::Number(2.0));
}

#[test]
fn inheritance_and_css_wide_keywords() {
    let s = computed(
        "<div id=p><span id=c>text</span></div>",
        "#p { color: red; font-size: 20px; font-family: Arial, sans-serif; \
              text-align: right; line-height: 1.5; border: 2px solid blue; \
              background-color: yellow; padding: 5px; margin: 6px; } \
         #c { }",
        "c",
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));
    assert_eq!(s.font_size, 20.0);
    assert_eq!(
        s.font_family,
        vec!["Arial".to_owned(), "sans-serif".to_owned()]
    );
    assert_eq!(s.text_align, TextAlign::Right);
    assert_eq!(s.line_height, LineHeight::Number(1.5));
    // Non-inherited properties keep initial values on the child.
    assert_eq!(s.border_top_width, 0.0);
    assert_eq!(s.border_top_style, BorderStyle::None);
    assert_eq!(s.border_top_color, s.color);
    assert_eq!(s.background_color, Color::TRANSPARENT);
    assert_eq!(s.padding_top, PaddingValue::Px(0.0));
    assert_eq!(s.margin_top, MarginValue::Px(0.0));

    // Explicit inherit/initial/unset.
    let s = computed(
        "<div id=p><span id=c>x</span></div>",
        "#p { color: red; border-color: lime; width: 100px; } \
         #c { color: inherit; border-color: inherit; width: unset; padding: initial; }",
        "c",
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));
    assert_eq!(s.border_top_color, Color::rgb(0, 255, 0));
    assert_eq!(s.width, Size::Auto);
    assert_eq!(s.padding_top, PaddingValue::Px(0.0));

    let s = computed(
        "<div id=p><span id=c>x</span></div>",
        "#p { color: red; } #c { color: initial; width: 10px; } \
         #p2 { width: 50px; } span { width: 2px; }",
        "c",
    );
    assert_eq!(s.color, Color::BLACK);
    assert_eq!(s.width, Size::Px(10.0));
}

#[test]
fn relative_lengths_font_size_and_percentages_resolve() {
    let html = "<html id=root><body id=body><div id=p><span id=c>x</span></div></body></html>";
    let s = computed(
        html,
        "html { font-size: 20px; } \
         #p { font-size: 2em; width: 3em; margin-left: 2rem; padding-top: 10vh; \
              border: 0.5em solid; height: 50%; } \
         #c { font-size: 50%; margin-top: 10%; padding-left: 1vw; }",
        "p",
    );
    // Root 20px, #p 2em = 40px, width 3em = 120px, rem 2 * 20 = 40px, 10vh of 768 = 76.8px.
    assert_eq!(s.font_size, 40.0);
    assert_eq!(s.width, Size::Px(120.0));
    assert_eq!(s.margin_left, MarginValue::Px(40.0));
    assert_eq!(s.padding_top, PaddingValue::Px(76.8));
    assert_eq!(s.border_top_width, 20.0);
    assert_eq!(s.height, Size::Percent(50.0));

    let document = parse(html);
    let mut engine = StyleEngine::with_media(MediaContext {
        width: 1000.0,
        height: 500.0,
        ..MediaContext::default()
    });
    engine.add_author_css(
        "html { font-size: 20px; } #p { font-size: 2em; } #c { font-size: 50%; margin-top: 10%; padding-left: 1vw; }",
    );
    let s = computed_for_with_engine(&engine, &document, "c");
    assert_eq!(s.font_size, 20.0);
    assert_eq!(s.margin_top, MarginValue::Percent(10.0));
    assert_eq!(s.padding_left, PaddingValue::Px(10.0));

    // Absolute units: 1in = 96px, 1pt = 4/3px, 1pc = 16px, 1cm = 96/2.54px.
    let s = computed(
        "<div id=x>x</div>",
        "#x { width: 1in; height: 12pt; margin-top: 1pc; padding-left: 2.54cm; }",
        "x",
    );
    assert_eq!(s.width, Size::Px(96.0));
    assert_eq!(s.height, Size::Px(16.0));
    assert_eq!(s.margin_top, MarginValue::Px(16.0));
    assert_eq!(s.padding_left, PaddingValue::Px(96.0));
}

#[test]
fn css_variables_substitute_inherit_and_fallback() {
    let s = computed(
        "<div id=p><span id=c>x</span></div>",
        ":root { --brand: #123456; --space: 12px; --pad: var(--space); } \
         #p { --brand: rgb(10, 20, 30); --border: 1px solid var(--brand); } \
         #c { --local: 4px; color: var(--brand, red); padding-top: var(--pad, 99px); \
              margin-top: var(--missing, 7px); border: var(--border); \
              width: var(--local); }",
        "c",
    );
    assert_eq!(s.color, Color::rgb(10, 20, 30));
    assert_eq!(s.padding_top, PaddingValue::Px(12.0));
    assert_eq!(s.margin_top, MarginValue::Px(7.0));
    assert_eq!(s.border_top_width, 1.0);
    assert_eq!(s.border_top_style, BorderStyle::Solid);
    assert_eq!(s.border_top_color, Color::rgb(10, 20, 30));
    assert_eq!(s.width, Size::Px(4.0));
    assert_eq!(
        s.custom_properties.get("--pad").map(String::as_str),
        Some("12px")
    );
    assert_eq!(
        s.custom_properties.get("--brand").map(String::as_str),
        Some("rgb(10, 20, 30)")
    );

    // Missing variable without fallback is invalid at computed-value time:
    // non-inherited property becomes initial, inherited property inherits.
    let s = computed(
        "<div id=p><span id=c>x</span></div>",
        "#p { color: red; width: 80px; margin-top: 5px; } \
         #c { color: var(--none); width: var(--none); margin-top: var(--none); }",
        "c",
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));
    assert_eq!(s.width, Size::Auto);
    assert_eq!(s.margin_top, MarginValue::Px(0.0));

    // Cycles resolve to invalid, allowing outer fallback.
    let s = computed(
        "<div id=p><span id=c>x</span></div>",
        "#p { --a: var(--b); --b: var(--a); } \
         #c { color: var(--a, teal); width: var(--missing); height: 12px; }",
        "c",
    );
    assert_eq!(s.color, Color::rgb(0, 128, 128));
    assert_eq!(s.width, Size::Auto);
    assert_eq!(s.height, Size::Px(12.0));
}

#[test]
fn inline_style_attribute_is_cascaded() {
    let s = computed(
        "<div id=x style='color: red; margin: 1px 2px; width: 30px !important'>x</div>",
        "#x { color: blue !important; width: 99px; margin-left: 9px; }",
        "x",
    );
    // Author !important beats inline normal; inline !important beats author normal.
    assert_eq!(s.color, Color::rgb(0, 0, 255));
    assert_eq!(s.width, Size::Px(30.0));
    // Inline shorthand beats author normal longhand.
    assert_eq!(s.margin_left, MarginValue::Px(2.0));

    // Malformed inline style is ignored safely.
    let s = computed(
        "<div id=x style='color: ; margin: 1px bogus; height: 7px'>x</div>",
        "#x { color: green; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 128, 0));
    assert_eq!(s.height, Size::Px(7.0));
}

#[test]
fn selector_matching_integration() {
    let html = "<div id=wrap class=wrap>\
        <p id=first class='item a' data-x='Hello world' lang=en-US>one</p>\
        <p id=second class=item>two</p>\
        <span id=third class=item>three</span>\
        <ul id=list><li id=li1>a</li><li id=li2>b</li><li id=li3>c</li><li id=li4>d</li></ul>\
        <div id=empty></div><div id=space> </div>\
        <a id=link href='https://example.test'>link</a>\
        <input id=checked type=checkbox checked><input id=disabled disabled>\
        <button id=enabled>ok</button>\
        <div id=parent><span id=only>only</span></div>\
        <span id=clickable>pseudo</span>\
        </div>";
    let css = "\
        .wrap > .item.a { color: red; } \
        p + p { color: green; } \
        p ~ span { color: blue; } \
        p[data-x='hello world' i] { background-color: yellow; } \
        p[lang|=en] { margin-top: 1px; } \
        [class~=a] { padding-top: 2px; } \
        [data-x^='Hello'] { margin-left: 3px; } \
        [data-x$='world'] { margin-right: 4px; } \
        [data-x*='lo wo'] { padding-left: 5px; } \
        p:first-child { width: 11px; } \
        p:last-of-type { width: 12px; } \
        li:nth-child(2n+1) { height: 20px; } \
        li:nth-last-child(2) { width: 21px; } \
        li:first-of-type { margin-top: 6px; } \
        li:last-of-type { margin-bottom: 7px; } \
        #only:only-child { order: 5; } \
        div:empty { border-top-style: solid; } \
        #space:empty { border-bottom-style: solid; } \
        #link:any-link { color: purple; } \
        #checked:checked { width: 31px; } \
        #disabled:disabled { width: 32px; } \
        #enabled:enabled { width: 33px; } \
        #clickable:hover { width: 99px; } \
        #clickable:focus { width: 98px; } \
        #clickable:not(.missing) { width: 34px; } \
        #clickable:is(.missing, span) { height: 35px; } \
        #clickable:where(span) { padding-top: 9px; } \
        #clickable::before { width: 77px; } \
        :root { height: 500px; }";
    let document = parse(html);
    let mut engine = StyleEngine::new();
    engine.add_author_css(css);
    let styles = engine.compute_styles(&document).expect("styles");
    let get = |id: &str| styles.get(by_id(&document, id)).expect("style").clone();

    let first = get("first");
    assert_eq!(first.color, Color::rgb(255, 0, 0));
    assert_eq!(first.background_color, Color::rgb(255, 255, 0));
    assert_eq!(first.margin_top, MarginValue::Px(1.0));
    assert_eq!(first.margin_left, MarginValue::Px(3.0));
    assert_eq!(first.margin_right, MarginValue::Px(4.0));
    assert_eq!(first.padding_top, PaddingValue::Px(2.0));
    assert_eq!(first.padding_left, PaddingValue::Px(5.0));
    assert_eq!(first.width, Size::Px(11.0));

    let second = get("second");
    assert_eq!(second.color, Color::rgb(0, 128, 0));
    assert_eq!(second.width, Size::Px(12.0));

    let third = get("third");
    assert_eq!(third.color, Color::rgb(0, 0, 255));

    let li1 = get("li1");
    assert_eq!(li1.height, Size::Px(20.0));
    assert_eq!(li1.margin_top, MarginValue::Px(6.0));
    let li2 = get("li2");
    assert_eq!(li2.height, Size::Auto);
    let li3 = get("li3");
    assert_eq!(li3.height, Size::Px(20.0));
    assert_eq!(li3.width, Size::Px(21.0));
    let li4 = get("li4");
    assert_eq!(li4.height, Size::Auto);
    assert_eq!(li4.margin_bottom, MarginValue::Px(7.0));

    assert_eq!(get("only").order, 5);
    assert_eq!(get("empty").border_top_style, BorderStyle::Solid);
    // Whitespace text content prevents :empty.
    assert_eq!(get("space").border_top_style, BorderStyle::None);
    assert_eq!(get("link").color, Color::rgb(128, 0, 128));
    assert_eq!(get("checked").width, Size::Px(31.0));
    assert_eq!(get("disabled").width, Size::Px(32.0));
    assert_eq!(get("enabled").width, Size::Px(33.0));

    let clickable = get("clickable");
    // Dynamic pseudo-classes do not match static computed style.
    assert_eq!(clickable.width, Size::Px(34.0));
    assert_eq!(clickable.height, Size::Px(35.0));
    // :where contributes zero specificity, so the earlier padding rule from
    // `.item`? Here there is no competing rule; the value still applies.
    assert_eq!(clickable.padding_top, PaddingValue::Px(9.0));
    let document_element = document.document_element().expect("html element");
    assert_eq!(
        styles.get(document_element).expect("html style").height,
        Size::Px(500.0)
    );
}

#[test]
fn where_and_not_specificity_follow_selector_rules() {
    let html = "<div id=x class=a>x</div>";
    // :where() is zero specificity, so a type selector later/earlier with
    // higher specificity wins over it even if :where appears later.
    let s = computed(html, "div { color: red; } :where(#x) { color: blue; }", "x");
    assert_eq!(s.color, Color::rgb(255, 0, 0));
    let s = computed(
        html,
        "#x:where(.missing) { color: red; } .a { color: blue; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 0, 255));
    // :is() takes the highest specificity of its arguments.
    let s = computed(
        html,
        ":is(#nope, .a) { color: red; } #x { color: blue; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(0, 0, 255));
    // :not() counts its argument specificity.
    let s = computed(
        html,
        "#x:not(.missing) { color: red; } .a { color: blue; }",
        "x",
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));
}

#[test]
fn media_queries_filter_rules() {
    let html = "<div id=x>x</div>";
    let css = "\
        #x { color: red; } \
        @media (min-width: 600px) { #x { color: green; } } \
        @media (max-width: 500px) { #x { height: 10px; } } \
        @media screen and (orientation: portrait) { #x { width: 20px; } } \
        @media print { #x { margin-top: 5px; } } \
        @media (prefers-color-scheme: dark) { #x { background-color: black; } } \
        @media (width >= 800px) { #x { padding-top: 3px; } } \
        @media (height < 700px) { #x { padding-left: 4px; } }";

    let s = computed_with_media(
        html,
        css,
        "x",
        MediaContext {
            width: 800.0,
            height: 768.0,
            ..MediaContext::default()
        },
    );
    assert_eq!(s.color, Color::rgb(0, 128, 0));
    assert_eq!(s.height, Size::Auto);
    assert_eq!(s.width, Size::Auto);
    assert_eq!(s.margin_top, MarginValue::Px(0.0));
    assert_eq!(s.background_color, Color::TRANSPARENT);
    assert_eq!(s.padding_top, PaddingValue::Px(3.0));
    assert_eq!(s.padding_left, PaddingValue::Px(0.0));

    let s = computed_with_media(
        html,
        css,
        "x",
        MediaContext {
            width: 500.0,
            height: 600.0,
            media_type: MediaType::Print,
            color_scheme: ColorScheme::Dark,
        },
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));
    assert_eq!(s.height, Size::Px(10.0));
    assert_eq!(s.width, Size::Auto);
    assert_eq!(s.margin_top, MarginValue::Px(5.0));
    assert_eq!(s.background_color, Color::BLACK);
    assert_eq!(s.padding_top, PaddingValue::Px(0.0));
    assert_eq!(s.padding_left, PaddingValue::Px(4.0));

    // Portrait screen viewport applies orientation but not print rules.
    let s = computed_with_media(
        html,
        css,
        "x",
        MediaContext {
            width: 500.0,
            height: 600.0,
            media_type: MediaType::Screen,
            color_scheme: ColorScheme::Dark,
        },
    );
    assert_eq!(s.color, Color::rgb(255, 0, 0));
    assert_eq!(s.height, Size::Px(10.0));
    assert_eq!(s.width, Size::Px(20.0));
    assert_eq!(s.margin_top, MarginValue::Px(0.0));
    assert_eq!(s.background_color, Color::BLACK);
    assert_eq!(s.padding_top, PaddingValue::Px(0.0));
    assert_eq!(s.padding_left, PaddingValue::Px(4.0));
}

#[test]
fn engine_api_reports_errors_and_manages_stylesheets_and_media() {
    let document = parse("<div id=x>x</div>");
    let engine = StyleEngine::new();
    let root = document.root();
    let error = engine
        .compute_style(&document, root)
        .expect_err("root not element");
    assert!(matches!(error, aegis_style::StyleError::NotElement(_)));
    let text = document
        .node(by_id(&document, "x"))
        .expect("node")
        .children()[0];
    assert!(matches!(
        engine.compute_style(&document, text),
        Err(aegis_style::StyleError::NotElement(_))
    ));

    let mut engine = StyleEngine::new();
    engine.add_author_css("#x { color: red; }");
    let styled = engine.compute_styles(&document).expect("styles");
    assert_eq!(styled.len(), 4); // html, head, body, div
    assert!(styled.get(root).is_none());
    let _ = engine.media();
    engine.set_media(MediaContext {
        width: 320.0,
        ..MediaContext::default()
    });
    engine.clear_author_stylesheets();
    let cleared = engine.compute_styles(&document).expect("styles");
    assert_eq!(
        cleared.get(by_id(&document, "x")).expect("x").color,
        Color::BLACK
    );
}

#[test]
fn malformed_css_and_html_fuzz_smoke_is_deterministic_and_panic_free() {
    let css_alphabet = b"abc0123#.-:;,{}[]()@!%'\"\\/* \n\t<>+-=~|$^";
    let html_alphabet = b"<>/=\"' abc0123#.-:;\n";
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..400 {
        let css_len = (next() as usize) % 120;
        let mut css = String::with_capacity(css_len);
        for _ in 0..css_len {
            css.push(css_alphabet[(next() as usize) % css_alphabet.len()] as char);
        }
        let html_len = (next() as usize) % 80;
        let mut html = String::from("<div id='x' style='");
        for _ in 0..html_len {
            html.push(html_alphabet[(next() as usize) % html_alphabet.len()] as char);
        }
        html.push_str("'>");
        html.push_str(&format!("<span id='y' class='{}'>", css_len % 5));
        html.push_str("</span></div>");
        let Ok(document) = parse_document(&html) else {
            continue;
        };
        document.check_invariants().expect("invariants");
        let mut engine = StyleEngine::new();
        engine.add_author_css(&css);
        engine.add_user_css(&css);
        let Ok(styles) = engine.compute_styles(&document) else {
            continue;
        };
        for (_, style) in styles.iter() {
            assert!(style.font_size.is_finite());
            let _ = (
                style.display,
                style.padding_top.clone(),
                style.grid_template_columns.clone(),
            );
        }
    }
}

#[test]
fn user_agent_spacing_and_link_decoration_apply() {
    let p = computed("<p id=x>text</p>", "", "x");
    assert_eq!(p.margin_top, MarginValue::Px(16.0));
    assert_eq!(p.margin_bottom, MarginValue::Px(16.0));
    let h2 = computed("<h2 id=x>text</h2>", "h2 { font-size: 100px; }", "x");
    assert_eq!(h2.margin_top, MarginValue::Px(83.0));
    let list = "<ul id=outer><li><ol id=inner><li>x</li></ol></li></ul>";
    let outer = computed(list, "", "outer");
    assert_eq!(outer.margin_top, MarginValue::Px(16.0));
    assert_eq!(outer.padding_left, PaddingValue::Px(40.0));
    assert_eq!(computed(list, "", "inner").margin_top, MarginValue::Px(0.0));
}

#[test]
fn text_decoration_applies_to_descendants_but_not_to_atomic_inlines() {
    let document = parse(
        "<a id=link href=/><b id=bold>x</b><span id=atomic>x</span></a>\
         <a id=plain href=/ style='text-decoration: none'>x</a><a id=anchor>x</a>\
         <s id=struck><u id=both>x</u></s>",
    );
    let mut engine = StyleEngine::new();
    engine.add_author_css("#atomic { display: inline-block; }");
    let styles = engine.compute_styles(&document).expect("styles");
    let lines = |id| {
        let style = styles.get(by_id(&document, id)).expect("style");
        (style.underline, style.line_through)
    };
    let link = Some(by_id(&document, "link"));
    assert_eq!(lines("link"), (link, None));
    assert_eq!(lines("bold"), (link, None));
    for id in ["atomic", "plain", "anchor"] {
        assert_eq!(lines(id), (None, None), "{id}");
    }
    assert_eq!(
        lines("both"),
        (
            Some(by_id(&document, "both")),
            Some(by_id(&document, "struck"))
        )
    );
}

#[test]
fn text_decoration_values_parse() {
    for (value, underline, line_through) in [
        ("underline", true, false),
        ("underline dotted rgb(255, 0, 0) 2px", true, false),
        ("line-through UNDERLINE", true, true),
        ("none", false, false),
        ("initial", false, false),
        // Invalid values leave the user-agent underline.
        ("underline wibble", true, false),
        ("12", true, false),
    ] {
        let style = computed(
            "<a id=x href=/>x</a>",
            &format!("a {{ text-decoration: {value}; }}"),
            "x",
        );
        let line = style.text_decoration_line;
        assert_eq!(
            (line.underline, line.line_through),
            (underline, line_through),
            "{value}"
        );
    }
}

#[test]
fn image_size_attributes_are_weaker_than_author_css() {
    let html = "<img id=x width=40 height=' 50% '>";
    let style = computed(html, "", "x");
    assert_eq!(style.width, Size::Px(40.0));
    assert_eq!(style.height, Size::Percent(50.0));
    let style = computed(html, "* { height: auto; max-width: 100%; }", "x");
    assert_eq!(style.width, Size::Px(40.0));
    assert_eq!(style.height, Size::Auto);
    assert_eq!(style.max_width, Size::Percent(100.0));

    for invalid in ["", "wide", "-5", "1.2.3"] {
        let html = format!("<img id=x width='{invalid}'>");
        assert_eq!(computed(&html, "", "x").width, Size::Auto, "{invalid}");
    }
    let div = computed("<div id=x width=40></div>", "", "x");
    assert_eq!(div.width, Size::Auto);
}

#[test]
fn table_attributes_and_list_styles_map_to_css() {
    let html = "<!doctype html><body><center id=center><table id=t cellspacing=4 cellpadding=7 \
                border=1 width='85%' bgcolor='#f60'><tr height=9><td id=c align=right valign=top \
                bgcolor='#FF6600'></table></center><ol id=o type=i><li></ol>";
    let table = computed(html, "", "t");
    assert_eq!(table.display, Display::Table);
    assert_eq!(table.width, Size::Percent(85.0));
    assert_eq!(table.background_color, Color::rgb(255, 102, 0));
    assert_eq!(table.border_spacing.horizontal, 4.0);
    assert_eq!(table.border_top_width, 1.0);
    assert_eq!(table.text_align, TextAlign::Start);
    assert_eq!(
        computed(html, "", "center").text_align,
        TextAlign::LegacyCenter
    );

    let cell = computed(html, "", "c");
    assert_eq!(cell.padding_left, PaddingValue::Px(7.0));
    assert_eq!(cell.text_align, TextAlign::LegacyRight);
    assert_eq!(cell.vertical_align, VerticalAlign::Top);
    assert_eq!(cell.background_color, Color::rgb(255, 102, 0));
    // Style sheets are stronger than attributes.
    let cell = computed(html, "td { padding: 1px; text-align: left }", "c");
    assert_eq!(cell.padding_left, PaddingValue::Px(1.0));
    assert_eq!(cell.text_align, TextAlign::Left);

    assert_eq!(
        computed(html, "", "o").list_style_type,
        ListStyleType::LowerRoman
    );
    let list = computed(html, "ol { list-style: square inside }", "o");
    assert_eq!(list.list_style_type, ListStyleType::Square);
    let light = computed(html, "ol { color: light-dark(#eee, #222) }", "o");
    assert_eq!(light.color, Color::rgb(238, 238, 238));
}

#[test]
fn opacity_is_clamped_and_not_inherited() {
    let html = "<div id=outer><p id=inner></p></div>";
    for (value, expected) in [
        ("0.25", 0.25),
        ("60%", 0.6),
        ("7", 1.0),
        ("-1", 0.0),
        ("x", 1.0),
    ] {
        let css = format!("#outer {{ opacity: {value} }}");
        assert_eq!(computed(html, &css, "outer").opacity, expected, "{value}");
        assert_eq!(computed(html, &css, "inner").opacity, 1.0);
    }
}

#[test]
fn dir_attribute_sets_the_direction() {
    let direction = |html: &str| computed(html, "", "x").direction;
    for (html, expected) in [
        ("<p id=x>", Direction::Ltr),
        ("<div dir=RTL><p id=x></p></div>", Direction::Rtl),
        ("<div dir=rtl><p id=x dir=ltr></p></div>", Direction::Ltr),
        ("<p id=x dir=other>", Direction::Ltr),
        ("<p id=x dir=auto>12 \u{645}\u{631} a</p>", Direction::Rtl),
        ("<p id=x dir=auto>1 a \u{645}</p>", Direction::Ltr),
        ("<p id=x dir=auto><b>\u{645}</b></p>", Direction::Rtl),
        // Isolated parts do not count.
        ("<p id=x dir=auto><bdi>\u{645}</bdi>a</p>", Direction::Ltr),
        ("<p dir=ltr><bdi id=x>\u{645}</bdi></p>", Direction::Rtl),
    ] {
        assert_eq!(direction(html), expected, "{html}");
    }
    let bidi = |html: &str| computed(html, "", "x").unicode_bidi;
    assert_eq!(bidi("<b id=x>"), UnicodeBidi::Normal);
    assert_eq!(bidi("<b id=x dir=rtl>"), UnicodeBidi::Isolate);
    assert_eq!(bidi("<bdo id=x dir=rtl>"), UnicodeBidi::IsolateOverride);
    // Style sheets are stronger, and the property is inherited.
    let html = "<div id=y dir=rtl><p id=x></p></div>";
    let css = "#y { direction: ltr; unicode-bidi: embed }";
    assert_eq!(computed(html, css, "x").direction, Direction::Ltr);
    assert_eq!(computed(html, css, "x").unicode_bidi, UnicodeBidi::Normal);
    assert_eq!(computed(html, css, "y").unicode_bidi, UnicodeBidi::Embed);
}

#[test]
fn flow_relative_properties_follow_the_direction() {
    let css = "p { margin-inline-start: 1px; padding-inline: 2px 3px; inset-inline-end: 4px;
                   border-inline-start: 5px solid red; margin-block: 6px 7px;
                   border-inline-width: 8px 9px; padding-inline-end: var(--none, 10px) }";
    let ltr = computed("<p id=x>", css, "x");
    let rtl = computed("<p id=x dir=rtl>", css, "x");
    assert_eq!(ltr.margin_left, MarginValue::Px(1.0));
    assert_eq!(rtl.margin_right, MarginValue::Px(1.0));
    assert_eq!(
        (ltr.padding_left, ltr.padding_right),
        (PaddingValue::Px(2.0), PaddingValue::Px(10.0))
    );
    assert_eq!(
        (rtl.padding_right, rtl.padding_left),
        (PaddingValue::Px(2.0), PaddingValue::Px(10.0))
    );
    assert_eq!(
        (ltr.right, rtl.left),
        (MarginValue::Px(4.0), MarginValue::Px(4.0))
    );
    // The right border has no style in left-to-right text, and so no width.
    assert_eq!((ltr.border_left_width, ltr.border_right_width), (8.0, 0.0));
    assert_eq!((rtl.border_right_width, rtl.border_left_width), (8.0, 0.0));
    assert_eq!(rtl.margin_bottom, MarginValue::Px(7.0));

    // Physical and flow-relative declarations override each other in order.
    let later = "p { margin-left: 1px; margin-inline-start: 2px } #x { margin: 3px }";
    assert_eq!(
        computed("<p id=x>", later, "x").margin_left,
        MarginValue::Px(3.0)
    );
    assert_eq!(
        computed("<p id=y>", later, "y").margin_left,
        MarginValue::Px(2.0)
    );
    // Lists are indented on the side of their markers.
    let list = computed("<ul id=x dir=rtl>", "", "x");
    assert_eq!(list.padding_right, PaddingValue::Px(40.0));
    assert_eq!(list.padding_left, PaddingValue::Px(0.0));
    // Invalid at computed-value time, and invalid.
    let list = computed("<ul id=x>", "ul { padding-inline-start: var(--none) }", "x");
    assert_eq!(list.padding_left, PaddingValue::Px(0.0));
    let list = computed("<ul id=x>", "ul { padding-inline: 1px 2px 3px }", "x");
    assert_eq!(list.padding_left, PaddingValue::Px(40.0));
}

#[test]
fn math_functions_and_box_model_properties() {
    let css = "div { font-size: 20px }
        #x { width: calc(100% - 2em); height: calc(10px * 3); margin: calc(1rem + 1px) auto;
             max-height: 50%; min-height: 1em; box-sizing: border-box; white-space: pre-wrap;
             padding: max(4px, 1vw) min(10%, 30px); border: calc(1px + 1px) solid;
             opacity: calc(1 / 4); line-height: calc(1 + 0.5); font-size: calc(100% + 4px);
             flex: calc(1 + 1) 1 calc(50% - 10px); order: calc(3 * 2) }";
    let style = computed("<div><p id=x></div>", css, "x");
    // The font size of the parent is 20px, that of the element 24px.
    assert_eq!(style.font_size, 24.0);
    let Size::Calc(width) = &style.width else {
        panic!("{:?}", style.width);
    };
    assert_eq!(width.resolve(300.0), 252.0);
    assert_eq!(style.height, Size::Px(30.0));
    assert_eq!(style.margin_top, MarginValue::Px(17.0));
    assert_eq!(style.margin_left, MarginValue::Auto);
    assert_eq!(style.max_height, Size::Percent(50.0));
    assert_eq!(style.min_height, Size::Px(24.0));
    assert_eq!(style.box_sizing, BoxSizing::BorderBox);
    assert_eq!(style.white_space, WhiteSpace::PreWrap);
    let PaddingValue::Calc(padding) = &style.padding_left else {
        panic!("{:?}", style.padding_left);
    };
    assert_eq!(padding.resolve(200.0), 20.0);
    assert_eq!(padding.resolve(1000.0), 30.0);
    assert_eq!(style.border_top_width, 2.0);
    assert_eq!(style.opacity, 0.25);
    assert_eq!(style.line_height, LineHeight::Number(1.5));
    assert_eq!((style.flex_grow, style.order), (2.0, 6));
    assert!(matches!(style.flex_basis, FlexBasis::Calc(_)));

    // Invalid declarations leave the previous one in place.
    let css = "p { width: 5px; width: calc(1px + 2); height: 5px; height: calc(-5px);
                   border: 1px solid; border-width: calc(1% + 1px); white-space: foo }";
    let style = computed("<p id=x>", css, "x");
    assert_eq!(style.width, Size::Px(5.0));
    assert_eq!(style.height, Size::Px(0.0));
    assert_eq!(style.border_top_width, 1.0);
    assert_eq!(style.white_space, WhiteSpace::Normal);

    // `white-space` is inherited, and `box-sizing` is not.
    let html = "<pre style='box-sizing: border-box'><b id=x></b></pre>
                <table><tr><td nowrap id=y></table>";
    let bold = computed(html, "", "x");
    assert_eq!(bold.white_space, WhiteSpace::Pre);
    assert_eq!(bold.box_sizing, BoxSizing::ContentBox);
    assert_eq!(computed(html, "", "y").white_space, WhiteSpace::NoWrap);
}

#[test]
fn rules_apply_in_order_whatever_they_are_found_by() {
    let style = |css: &str| {
        let html = "<div id=a class='b c b' title=x>x</div>";
        let document = aegis_html::parse_document(html).expect("document");
        let mut engine = StyleEngine::new();
        engine.add_author_css(css);
        let element = document.get_element_by_id("a").expect("element");
        let style = engine.compute_style(&document, element).expect("style");
        (style.color, style.order)
    };
    let red = style("p { color: red }").0;
    let green = Color::rgb(0, 128, 0);
    assert_ne!(red, green);
    // The later one of two that are equally specific.
    assert_eq!(style(".c { color: red } .b { color: green }").0, green);
    assert_eq!(style(".b { color: red } [title] { color: green }").0, green);
    assert_eq!(style("[title] { color: red } .c { color: green }").0, green);
    // The more specific one.
    assert_eq!(style("DIV { color: green } * { color: red }").0, green);
    assert_eq!(
        style("#a { color: green } .b.c[title] { color: red }").0,
        green
    );
    assert_eq!(
        style("i, div.c, #z { color: green } .b, i { color: red }").0,
        green
    );
    // Rules for other media do not count, and those after them do.
    let css =
        "@media print { .b { order: 1 } } @media screen { .b { order: 2 } } .b::after { order: 3 }";
    assert_eq!(style(css).1, 2);
}

#[test]
fn elements_share_and_change_custom_properties() {
    let html = "<div id=a><p id=b><i id=c></i></p></div>";
    let document = aegis_html::parse_document(html).expect("document");
    let mut engine = StyleEngine::new();
    engine.add_author_css(
        "#a { --x: 1px; --y: var(--x) 2px; --z: 3 } \
         #b { --x: 5px; --new: var(--y) var(--x); --z: initial; --bad: var(--bad) }",
    );
    let properties = |id: &str| {
        let element = document.get_element_by_id(id).expect("element");
        let style = engine.compute_style(&document, element).expect("style");
        let properties = style.custom_properties.iter();
        let properties = properties.map(|(name, value)| format!("{name}:{}", value.trim()));
        properties.collect::<Vec<_>>().join("; ")
    };
    assert_eq!(properties("a"), "--x:1px; --y:1px 2px; --z:3");
    // Variables are replaced where they are declared.
    assert_eq!(properties("b"), "--new:1px 2px 5px; --x:5px; --y:1px 2px");
    assert_eq!(properties("c"), properties("b"));
}

#[test]
fn math_functions_work_with_custom_properties() {
    let css = ":root { --gap: 10px; --side: calc(var(--gap) * 2 + 5%) }
        #x { width: calc(100% - var(--side)); height: calc(-1 * (var(--gap) - 30px));
             margin-left: var(--side); padding-left: calc(var(--none, 3px) + 1px) }";
    let style = computed("<p id=x>", css, "x");
    let Size::Calc(width) = &style.width else {
        panic!("{:?}", style.width);
    };
    assert_eq!(width.resolve(200.0), 170.0);
    assert_eq!(style.height, Size::Px(20.0));
    let MarginValue::Calc(margin) = &style.margin_left else {
        panic!("{:?}", style.margin_left);
    };
    assert_eq!(margin.resolve(200.0), 30.0);
    assert_eq!(style.padding_left, PaddingValue::Px(4.0));
}

#[test]
fn float_and_clear_apply() {
    let css = "#a { float: left; clear: both } #b { float: right; position: absolute }
        #c { float: inline-end } #d { float: middle }";
    let html = "<div id=around style='float: left'><span id=a></span><span id=b></span>
        <b id=c></b><b id=d></b></div>";
    let style = |id| computed(html, css, id);
    assert_eq!(
        (style("a").float, style("a").clear),
        (Float::Left, Clear::Both)
    );
    // Floating boxes are blocks, and absolutely positioned ones do not float.
    assert_eq!(style("a").display, Display::Block);
    assert_eq!(style("b").float, Float::None);
    assert!(style("c").float.is_left(true));
    assert!(!style("c").float.is_left(false));
    // Neither property is inherited.
    assert_eq!(style("d").float, Float::None);
    assert_eq!(style("d").display, Display::Inline);

    let html = "<img id=a align=right><table id=b align=left></table><table id=c align=center>
        </table><br id=d clear=all><br id=e clear=left>";
    let style = |id| computed(html, "", id);
    assert_eq!(style("a").float, Float::Right);
    assert_eq!(style("b").float, Float::Left);
    assert_eq!(style("c").float, Float::None);
    assert_eq!(style("c").margin_left, MarginValue::Auto);
    assert_eq!(
        (style("d").clear, style("e").clear),
        (Clear::Both, Clear::Left)
    );
}

#[test]
fn clearfix_is_recognized() {
    let clear_after = |css: &str| computed("<div class=row id=x></div>", css, "x").clear_after;
    for css in [
        ".row::after { content: ''; display: table; clear: both }",
        ".row:after { content: '.'; display: block; height: 0; clear: both }",
        ".row:before, .row:after { content: ' '; display: table } .row:after { clear: both }",
        "div:after { clear: left } #x::after { content: ''; display: block; clear: both }",
    ] {
        assert_eq!(clear_after(css), Clear::Both, "{css}");
    }
    for css in [
        ".row::after { display: table; clear: both }",
        ".row::after { content: none; display: table; clear: both }",
        ".row::after { content: ''; clear: both }",
        ".row::before { content: ''; display: table; clear: both }",
        ".other::after { content: ''; display: table; clear: both }",
        ".row { content: ''; clear: both }",
        ".row::after { content: ''; display: table; clear: both } #x::after { clear: none }",
        ".row::after { content: ''; display: block; clear: both; position: absolute }",
    ] {
        assert_eq!(clear_after(css), Clear::None, "{css}");
    }
    // A rule with a pseudo-element does not affect the element, and does not
    // keep the other selectors of its list from matching.
    let style = computed(
        "<div class=row id=x></div>",
        ".row:after, #x { width: 5px } .row:after { width: 9px }",
        "x",
    );
    assert_eq!(style.width, Size::Px(5.0));
}

/// Describe the layers of an element with `css` as `url x y size repeat`.
fn layers(css: &str) -> Vec<String> {
    let distance = |value: &MarginValue| match value {
        MarginValue::Px(value) => format!("{value}px"),
        MarginValue::Percent(value) => format!("{value}%"),
        other => format!("{other:?}"),
    };
    let side = |value: &Size| match value {
        Size::Auto => "auto".to_owned(),
        Size::Px(value) => format!("{value}px"),
        Size::Percent(value) => format!("{value}%"),
        Size::Calc(_) => "calc".to_owned(),
        Size::Content(size) => format!("{size:?}"),
    };
    let style = computed("<div id=a></div>", &format!("#a {{ {css} }}"), "a");
    let describe = |layer: aegis_style::ImageLayer<'_>| {
        let [x, y] = layer.position.map(|position| {
            let end = if position.from_end { "-" } else { "" };
            format!("{end}{}", distance(&position.offset))
        });
        let size = match layer.size {
            ImageSize::Explicit(width, height) => format!("{}/{}", side(width), side(height)),
            other => format!("{other:?}"),
        };
        let repeat = layer.repeat.map(|repeat| match repeat {
            ImageRepeat::Repeat => 'r',
            ImageRepeat::NoRepeat => 'n',
            ImageRepeat::Round => 'o',
            ImageRepeat::Space => 's',
        });
        let url = layer
            .image
            .map_or("-", |image| image.url().map_or("gradient", |it| &*it.url));
        format!("{url} {x} {y} {size} {}{}", repeat[0], repeat[1])
    };
    style.background.iter().map(describe).collect()
}

#[test]
fn background_images_are_parsed_in_layers() {
    let first = |css: &str| layers(css).swap_remove(0);
    assert_eq!(layers(""), ["- 0% 0% auto/auto rr"]);
    assert_eq!(
        first("background-image: url( a.png )"),
        "a.png 0% 0% auto/auto rr"
    );
    assert_eq!(
        layers("background: url('a.png')no-repeat center/2em, #fff url(b.svg) right 5px top"),
        ["a.png 50% 50% 32px/auto nn", "b.svg -5px 0% auto/auto rr"]
    );
    // Shorter lists start over.
    assert_eq!(
        layers(
            "background-image: url(a), none, url(c); background-repeat: repeat-x, space round;
             background-size: cover; background-position: 1px 10%, bottom"
        ),
        [
            "a 1px 10% Cover rn",
            "- 50% 100% Cover so",
            "c 1px 10% Cover rn"
        ]
    );
    for (value, expected) in [
        ("left", "0% 50%"),
        ("top", "50% 0%"),
        ("top right", "100% 0%"),
        ("center 3px", "50% 3px"),
        ("bottom 10% right 3px", "-3px -10%"),
        ("center bottom 4px", "50% -4px"),
        // Invalid values have no effect.
        ("top top", "0% 0%"),
        ("3px left", "0% 0%"),
        ("left 3px right 3px", "0% 0%"),
        ("1px 2px 3px", "0% 0%"),
    ] {
        let layer = first(&format!("background-position: {value}"));
        assert_eq!(layer, format!("- {expected} auto/auto rr"), "{value}");
    }
}

#[test]
fn background_shorthand_resets_and_rejects_unknown_parts() {
    let html = "<div id=a></div>";
    let style = computed(
        html,
        "#a { background: url(a) red content-box; background: border-box padding-box blue; }",
        "a",
    );
    assert_eq!(style.background_color, Color::rgb(0, 0, 255));
    assert!(!style.background.has_images());
    assert_eq!(style.background.color_clip(), BoxArea::Padding);
    let layer = style.background.iter().next().expect("layer");
    assert_eq!(
        (layer.origin, layer.clip),
        (BoxArea::Border, BoxArea::Padding)
    );

    for invalid in [
        "red, url(a)",
        "red blue",
        "url(a) url(b)",
        "url(a),",
        "cover",
        "center / ",
        "center / -1px",
        "nonsense",
    ] {
        let css = format!("#a {{ background: green; background: {invalid} }}");
        let style = computed(html, &css, "a");
        assert_eq!(style.background_color, Color::rgb(0, 128, 0), "{invalid}");
        assert!(!style.background.has_images(), "{invalid}");
    }

    // Without support for an image, an earlier one or the color remains.
    let images = layers("background: url(a); background: -webkit-gradient(linear, 0 0, 0 100%)");
    assert_eq!(images, ["a 0% 0% auto/auto rr"]);
    let images = layers("background: url(a); background: linear-gradient(red, blue)");
    assert_eq!(images, ["gradient 0% 0% auto/auto rr"]);
    let images = layers("background: linear-gradient(red, blue), url(a)");
    assert_eq!(images.len(), 2);
    let css = "#a { background: linear-gradient(to top, #000, #fff) red }";
    assert_eq!(
        computed(html, css, "a").background_color,
        Color::rgb(255, 0, 0)
    );
}

#[test]
fn image_addresses_refer_to_their_stylesheet() {
    let document = parse("<body background=' page.png ' id=body><div id=a></div>");
    let mut engine = StyleEngine::new();
    engine.add_author_css("#a { background: url(a.png) }");
    engine.add_author_css_from(
        "#a { --icon: url(b.png); mask-image: var(--icon) }",
        "https://example.com/css/site.css",
    );
    let style = computed_for_with_engine(&engine, &document, "a");
    let background = style
        .background
        .iter()
        .next()
        .and_then(|it| it.image?.url());
    let background = background.expect("background");
    assert_eq!(
        (&*background.url, background.base.as_deref()),
        ("a.png", None)
    );
    let mask = style.mask.iter().next().and_then(|it| it.image?.url());
    let mask = mask.expect("mask");
    assert_eq!(&*mask.url, "b.png");
    assert_eq!(
        mask.base.as_deref(),
        Some("https://example.com/css/site.css")
    );

    let body = computed_for_with_engine(&engine, &document, "body");
    let image = body.background.iter().next().and_then(|it| it.image?.url());
    assert_eq!(&*image.expect("image").url, "page.png");
}

#[test]
fn masks_accept_the_webkit_prefix() {
    let mask = |css: &str| {
        let style = computed("<div id=a></div>", &format!("#a {{ {css} }}"), "a");
        style.mask
    };
    let prefixed = mask("-webkit-mask: url(a) no-repeat center/contain");
    assert_eq!(prefixed, mask("mask: center/contain url(a) no-repeat"));
    let longhands = "-webkit-mask-image: url(a); -webkit-mask-size: contain;
        -webkit-mask-repeat: no-repeat; -webkit-mask-position: center";
    assert_eq!(prefixed, mask(longhands));
    // A part of a mask would hide too much.
    assert!(!mask("mask: url(a), image-set(url(b) 1x)").has_images());
    assert!(mask("mask: url(a), linear-gradient(#000, #0000)").has_images());
    assert!(!mask("mask-image: url(#shape)").has_images());
}

#[test]
fn stacking_and_visibility_are_parsed() {
    let html = "<div id=a><p id=b></p></div>";
    let style = computed(html, "#a { z-index: -3; visibility: hidden }", "a");
    assert_eq!((style.z_index, style.visible), (Some(-3), false));
    let child = computed(html, "#a { z-index: -3; visibility: hidden }", "b");
    assert_eq!((child.z_index, child.visible), (None, false));
    let css = "#a { z-index: 2; z-index: 1.5; visibility: collapse } #b { visibility: visible }";
    assert_eq!(computed(html, css, "a").z_index, Some(2));
    assert!(computed(html, css, "b").visible);
    assert_eq!(
        computed(html, "#a { z-index: 2; z-index: auto }", "a").z_index,
        None
    );
}

#[test]
fn transforms_keep_only_movements() {
    use MarginValue::{Percent, Px};
    let transform = |css: &str| {
        let css = format!("#a {{ {css} }}");
        computed("<div id=a></div>", &css, "a").transform
    };
    assert_eq!(transform(""), None);
    assert_eq!(transform("transform: none"), None);
    for (value, expected) in [
        ("translate(1px)", vec![[Px(1.0), Px(0.0)]]),
        ("translate(-50%, 1em)", vec![[Percent(-50.0), Px(16.0)]]),
        (
            "translateX(1px) translateY(2%)",
            vec![[Px(1.0), Px(0.0)], [Px(0.0), Percent(2.0)]],
        ),
        ("translate3d(1px, 2px, 3px)", vec![[Px(1.0), Px(2.0)]]),
        ("matrix(1, 0, 0, 1, 5, 6)", vec![[Px(5.0), Px(6.0)]]),
        (
            "translate(1px) rotate(45deg) translate(9px)",
            vec![[Px(1.0), Px(0.0)]],
        ),
        ("scale(2)", vec![]),
    ] {
        assert_eq!(
            transform(&format!("transform: {value}")),
            Some(expected),
            "{value}"
        );
    }
    for invalid in [
        "translate()",
        "translate(1px 2px)",
        "translate(1)",
        "move(1px)",
        "1px",
    ] {
        assert_eq!(
            transform(&format!("transform: {invalid}")),
            None,
            "{invalid}"
        );
    }
    let calc = transform("--w: 10px; transform: translateX(calc(0px - var(--w) - 5px))");
    assert_eq!(calc, Some(vec![[Px(-15.0), Px(0.0)]]));
    let style = computed("<div id=a></div>", "#a { translate: 10px 20% }", "a");
    assert_eq!(style.translate, Some(vec![[Px(10.0), Percent(20.0)]]));
}

#[test]
fn elements_can_let_the_pointer_through() {
    let html = "<div id=a><p id=b></p></div>";
    let css = "#a { pointer-events: none }";
    assert!(!computed(html, css, "a").catches_pointer);
    assert!(!computed(html, css, "b").catches_pointer);
    let css = "#a { pointer-events: none } #b { pointer-events: auto }";
    assert!(computed(html, css, "b").catches_pointer);
}

#[test]
fn overflow_in_one_direction_affects_the_other() {
    use aegis_style::Overflow::{Auto, Clip, Hidden, Visible};
    let overflow = |css: &str| {
        let style = computed("<body><div id=a></div>", &format!("#a {{ {css} }}"), "a");
        (style.overflow_x, style.overflow_y)
    };
    assert_eq!(overflow("overflow-x: hidden"), (Hidden, Auto));
    assert_eq!(overflow("overflow-y: auto"), (Auto, Auto));
    assert_eq!(overflow("overflow-x: clip"), (Clip, Visible));
}

#[test]
fn overflow_of_the_page_belongs_to_the_viewport() {
    use aegis_style::Overflow::{Hidden, Visible};
    let document =
        parse_document("<html id=root><body id=body><div id=a></div></body></html>").unwrap();
    let overflow = |css: &str| {
        let mut engine = StyleEngine::new();
        engine.add_author_css(css);
        let styles = engine.compute_styles(&document).unwrap();
        ["root", "body", "a"].map(|id| {
            let node = document.get_element_by_id(id).unwrap();
            styles.get(node).unwrap().overflow_y
        })
    };
    let css = "body, div { overflow: hidden }";
    assert_eq!(overflow(css), [Visible, Visible, Hidden]);
    let css = "html, body { overflow: hidden }";
    assert_eq!(overflow(css), [Visible, Visible, Visible]);
}

#[test]
fn shapes_and_fitting_of_images_are_parsed() {
    let html = "<div id=a>";
    let value = |css: &str, property: &str| {
        let style = computed(html, &format!("#a {{ {css} }}"), "a");
        style.css_value(property, None).expect("value")
    };
    for (specified, expected) in [
        ("16/9", "16 / 9"),
        ("1.5", "1.5 / 1"),
        ("auto", "auto"),
        ("auto 4 / 3", "auto 4 / 3"),
        ("4 / 3 auto", "auto 4 / 3"),
        // Invalid values change nothing.
        ("-1 / 2", "auto"),
        ("1 / 2 / 3", "auto"),
        ("4px / 3", "auto"),
        ("auto auto", "auto"),
        ("1 /", "auto"),
    ] {
        let css = format!("aspect-ratio: {specified}");
        assert_eq!(value(&css, "aspect-ratio"), expected, "{specified}");
    }
    let ratio = |css: &str| {
        computed(html, &format!("#a {{ {css} }}"), "a")
            .aspect_ratio
            .value()
    };
    assert_eq!(ratio("aspect-ratio: 3 / 2"), Some(1.5));
    assert_eq!(ratio("aspect-ratio: 3 / 0"), None);
    assert_eq!(ratio("aspect-ratio: 0 / 3"), None);

    assert_eq!(value("", "object-fit"), "fill");
    assert_eq!(value("object-fit: Scale-Down", "object-fit"), "scale-down");
    assert_eq!(value("object-fit: big", "object-fit"), "fill");
    assert_eq!(value("", "object-position"), "50% 50%");
    let position = |css: &str| value(&format!("object-position: {css}"), "object-position");
    assert_eq!(position("top"), "50% 0%");
    assert_eq!(position("right 10px bottom 20%"), "calc(100% - 10px) 80%");
    assert_eq!(position("1em 2px"), "16px 2px");
}

#[test]
fn inset_sets_all_offsets() {
    let style = computed("<p id=a>", "#a { inset: 1px auto -3px; top: 5% }", "a");
    assert_eq!(style.top, MarginValue::Percent(5.0));
    assert_eq!(style.right, MarginValue::Auto);
    assert_eq!(style.bottom, MarginValue::Px(-3.0));
    assert_eq!(style.left, MarginValue::Auto);
}

#[test]
fn scope_is_the_root_element_in_stylesheets() {
    let html = "<html id=root><body><p id=a>";
    let css = ":scope { opacity: 0.5 } :scope > body > p { opacity: 0.25 }";
    assert_eq!(computed(html, css, "root").opacity, 0.5);
    assert_eq!(computed(html, css, "a").opacity, 0.25);
}

#[test]
fn gradients_are_parsed_and_serialized() {
    let image = |value: &str| {
        let css = format!("#a {{ color: #010203; font-size: 10px; background-image: {value} }}");
        let style = computed("<div id=a></div>", &css, "a");
        style.css_value("background-image", None).expect("value")
    };
    let (red, blue) = ("rgb(255, 0, 0)", "rgb(0, 0, 255)");
    for (value, expected) in [
        (
            "linear-gradient(red, blue)",
            format!("linear-gradient({red}, {blue})"),
        ),
        (
            "linear-gradient(to right in oklab, red, blue 2em)",
            format!("linear-gradient(to right, {red}, {blue} 20px)"),
        ),
        (
            "linear-gradient( to top left , red 10% 20% , 30% , currentcolor)",
            format!("linear-gradient(to top left, {red} 10%, {red} 20%, 30%, rgb(1, 2, 3))"),
        ),
        (
            "linear-gradient(.125turn,rgba(255,0,0,.5)0%,blue)",
            format!("linear-gradient(45deg, rgba(255, 0, 0, 0.5) 0%, {blue})"),
        ),
        // Old names start at the side that they mention.
        (
            "-webkit-linear-gradient(left, red, blue)",
            format!("linear-gradient(to right, {red}, {blue})"),
        ),
        (
            "-webkit-linear-gradient(45deg, red, blue)",
            format!("linear-gradient(45deg, {red}, {blue})"),
        ),
        (
            "repeating-radial-gradient(circle at left, red, blue 5px)",
            format!("repeating-radial-gradient(circle at 0% 50%, {red}, {blue} 5px)"),
        ),
        (
            "radial-gradient(closest-side, red, blue)",
            format!("radial-gradient(closest-side, {red}, {blue})"),
        ),
        (
            "radial-gradient(3px 50% at 1px 2px, red, blue)",
            format!("radial-gradient(3px 50% at 1px 2px, {red}, {blue})"),
        ),
        (
            "conic-gradient(from 90deg, red 0 180deg, blue 0)",
            format!("conic-gradient(from 90deg, {red} 0%, {red} 50%, {blue} 0%)"),
        ),
        ("linear-gradient(red)", "none".to_owned()),
        ("linear-gradient(to, red, blue)", "none".to_owned()),
        (
            "linear-gradient(to left right, red, blue)",
            "none".to_owned(),
        ),
        ("linear-gradient(45, red, blue)", "none".to_owned()),
        ("linear-gradient(10%, red, blue)", "none".to_owned()),
        ("linear-gradient(red, 10%, 20%, blue)", "none".to_owned()),
        ("linear-gradient(red, blue 1px 2px 3px)", "none".to_owned()),
        (
            "radial-gradient(circle 1px 2px, red, blue)",
            "none".to_owned(),
        ),
        ("radial-gradient(circle 10%, red, blue)", "none".to_owned()),
        ("radial-gradient(-1px, red, blue)", "none".to_owned()),
        ("conic-gradient(red 1px, blue)", "none".to_owned()),
        ("-moz-linear-gradient(red, blue)", "none".to_owned()),
    ] {
        assert_eq!(image(value), expected, "{value}");
    }
}

#[test]
fn corners_and_shadows_are_parsed_and_serialized() {
    let value = |css: &str, property: &str| {
        let css = format!("#a {{ color: #010203; font-size: 10px; {css} }}");
        let style = computed("<div id=a></div>", &css, "a");
        style.css_value(property, None).expect("value")
    };
    for (css, expected) in [
        ("", "0px"),
        ("border-radius: 4px", "4px"),
        ("border-radius: 1em 50%", "10px 50%"),
        ("border-radius: 1px 2px 3px 4px", "1px 2px 3px 4px"),
        ("border-radius: 1px 2px/3px", "1px 2px / 3px"),
        ("-webkit-border-radius: 2px", "2px"),
        (
            "border-radius: 1px; border-top-left-radius: 5px 6px",
            "5px 1px 1px / 6px 1px 1px",
        ),
        (
            "border-radius: 1px; border-end-end-radius: 5px",
            "1px 1px 5px",
        ),
        (
            "direction: rtl; border-start-start-radius: 5px",
            "0px 5px 0px 0px",
        ),
        ("border-radius: 1px; border-radius: -1px", "1px"),
        (
            "border-radius: 1px; border-radius: 1px 2px 3px 4px 5px",
            "1px",
        ),
        ("border-radius: 1px; border-radius: 1px /", "1px"),
    ] {
        assert_eq!(value(css, "border-radius"), expected, "{css}");
    }
    let corner = "border-radius: 1px / 2px";
    assert_eq!(value(corner, "border-bottom-left-radius"), "1px 2px");

    for (css, expected) in [
        ("", "none"),
        ("box-shadow: 1px 2px", "rgb(1, 2, 3) 1px 2px 0px 0px"),
        (
            "box-shadow: 0 1px 1em -2px rgba(0,0,0,.2), inset red 0 0 3px",
            "rgba(0, 0, 0, 0.2) 0px 1px 10px -2px, rgb(255, 0, 0) 0px 0px 3px 0px inset",
        ),
        (
            "-webkit-box-shadow: 1px 1px red",
            "rgb(255, 0, 0) 1px 1px 0px 0px",
        ),
        ("box-shadow: 1px 1px; box-shadow: none", "none"),
        ("box-shadow: 1px", "none"),
        ("box-shadow: 1px 1px -1px", "none"),
        ("box-shadow: 1px red 1px", "none"),
        ("box-shadow: 1px 1px red blue", "none"),
        ("box-shadow: 10% 1px", "none"),
        ("box-shadow: 1px 1px,", "none"),
    ] {
        assert_eq!(value(css, "box-shadow"), expected, "{css}");
    }
}

#[test]
fn generated_boxes_get_their_own_styles() {
    let document = parse("<div id=a data-x='Q'>text</div><span id=b></span>");
    let mut engine = StyleEngine::new();
    engine.add_author_css(
        "#a { color: rgb(1, 2, 3); font-size: 10px; content: 'own' } \
         #a::before { content: '[' attr(data-x) \"-\" attr(missing, 'none') ']'; \
         color: rgb(9, 8, 7) } \
         #a::after { content: open-quote 'x' close-quote } \
         #b::before { content: none } \
         #b::after { display: block }",
    );
    let styles = engine.compute_styles(&document).expect("styles");

    let a = by_id(&document, "a");
    let before = styles
        .pseudo_style(a, PseudoKind::Before)
        .expect("before box");
    assert_eq!(
        before.css_value("content", None).expect("content"),
        "\"[\" attr(data-x) \"-\" attr(missing, \"none\") \"]\""
    );
    assert_eq!(
        before.css_value("color", None).expect("color"),
        "rgb(9, 8, 7)"
    );
    // Inherited from the element it belongs to.
    assert_eq!(
        before.css_value("font-size", None).expect("font-size"),
        "10px"
    );
    let after = styles
        .pseudo_style(a, PseudoKind::After)
        .expect("after box");
    assert_eq!(
        after.css_value("content", None).expect("content"),
        "open-quote \"x\" close-quote"
    );

    // The element reports its own `content` but gains no box from it.
    let own = styles.get(a).expect("element style");
    assert_eq!(own.css_value("content", None).expect("content"), "\"own\"");

    // `content: none` and a missing `content` generate no box.
    let b = by_id(&document, "b");
    assert!(styles.pseudo_style(b, PseudoKind::Before).is_none());
    assert!(styles.pseudo_style(b, PseudoKind::After).is_none());
    assert_eq!(own.css_value("display", None).expect("display"), "block");
}
