#![no_main]

use aegis_css::{
    SelectorList, Stylesheet, parse_component_values, parse_declarations,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Bound per-input work so the fuzzer can explore many malformed inputs.
    let input = if data.len() > 64 * 1024 {
        &data[..64 * 1024]
    } else {
        data
    };
    let text = String::from_utf8_lossy(input);

    // Parsers are error-recovering: malformed CSS yields a subset AST rather
    // than an error or panic. Parsing must also be deterministic.
    let stylesheet = Stylesheet::parse(&text);
    assert_eq!(stylesheet, Stylesheet::parse(&text));
    let _ = stylesheet.rules.len();

    let declarations = parse_declarations(&text);
    assert_eq!(declarations, parse_declarations(&text));

    let values = parse_component_values(&text);
    assert_eq!(values, parse_component_values(&text));

    let _ = SelectorList::parse_str(&text);
});
