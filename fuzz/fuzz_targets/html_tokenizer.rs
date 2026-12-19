#![no_main]

use aegis_html::Tokenizer;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let input = if data.len() > 64 * 1024 {
        &data[..64 * 1024]
    } else {
        data
    };
    let text = String::from_utf8_lossy(input);

    let mut whole = Tokenizer::new();
    whole.feed_str(&text);
    whole.finish();
    let mut whole_tokens = Vec::new();
    while let Some(token) = whole.next_token() {
        whole_tokens.push(token);
    }

    // Driving the tokenizer one character at a time and flushing between
    // characters exercises chunk-boundary handling.
    let mut chunked = Tokenizer::new();
    let mut chunked_tokens = Vec::new();
    for ch in text.chars() {
        chunked.feed_str(&ch.to_string());
        while let Some(token) = chunked.next_token() {
            chunked_tokens.push(token);
        }
    }
    chunked.finish();
    while let Some(token) = chunked.next_token() {
        chunked_tokens.push(token);
    }

    assert_eq!(merge_text(whole_tokens), merge_text(chunked_tokens));
});

fn merge_text(tokens: Vec<aegis_html::Token>) -> Vec<aegis_html::Token> {
    let mut out: Vec<aegis_html::Token> = Vec::new();
    for token in tokens {
        if let aegis_html::Token::Characters(text) = token {
            if let Some(aegis_html::Token::Characters(previous)) = out.last_mut() {
                previous.push_str(&text);
                continue;
            }
            out.push(aegis_html::Token::Characters(text));
        } else {
            out.push(token);
        }
    }
    out
}
