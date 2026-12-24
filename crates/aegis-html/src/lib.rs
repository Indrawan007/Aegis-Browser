#![forbid(unsafe_code)]
//! Incremental HTML tokenizer and tree builder for Aegis.
//!
//! The M1 parser implements a practical subset of the WHATWG HTML parsing
//! model: an incremental tokenizer with character references, comments,
//! doctypes, and rawtext/RCDATA elements, plus a tree builder with insertion
//! modes for implicit `html`/`head`/`body`, optional end tags, and tables.
//! Malformed input is recovered and never causes a panic.
//!
//! See `docs/html-support.md` for the exact supported subset and known
//! deviations. Resource limits ([`ParserLimits`]) bound node count and nesting
//! depth; exceeding a limit returns [`HtmlError`].
//!
//! ```
//! use aegis_html::{parse_document, HtmlError};
//!
//! let document = parse_document("<!doctype html><title>Hi</title><p>Hello")
//!     .expect("document parses");
//! assert!(document.check_invariants().is_ok());
//! ```

mod entities;
mod error;
mod limits;
mod tokenizer;
mod tree_builder;

pub use error::HtmlError;
pub use limits::ParserLimits;
pub use tokenizer::{Token, TokenAttribute, Tokenizer};
use tree_builder::TreeBuilder;

use aegis_dom::Document;

/// Incremental HTML parser producing an [`aegis_dom::Document`].
///
/// Input may be fed in arbitrary chunks with [`HtmlParser::feed`] or
/// [`HtmlParser::feed_bytes`]; the document is updated after each chunk. Call
/// [`HtmlParser::finish`] once at end of input to flush incomplete tokens and
/// create the implied `html`/`head`/`body` skeleton.
pub struct HtmlParser {
    tokenizer: Tokenizer,
    builder: TreeBuilder,
    utf8_carry: Vec<u8>,
    finished: bool,
}

impl Default for HtmlParser {
    fn default() -> Self {
        Self::new()
    }
}

impl HtmlParser {
    /// Create a parser with default [`ParserLimits`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(ParserLimits::default())
    }

    /// Create a parser with custom resource limits.
    #[must_use]
    pub fn with_limits(limits: ParserLimits) -> Self {
        Self::with_builder(TreeBuilder::new(limits, false))
    }

    fn with_builder(builder: TreeBuilder) -> Self {
        Self {
            tokenizer: Tokenizer::new(),
            builder,
            utf8_carry: Vec::new(),
            finished: false,
        }
    }

    /// Feed a UTF-8 string chunk. Chunks may split tokens, character
    /// references, and line endings arbitrarily.
    pub fn feed(&mut self, chunk: &str) -> Result<(), HtmlError> {
        if self.finished {
            return Err(HtmlError::AlreadyFinished);
        }
        self.tokenizer.feed_str(chunk);
        self.drain_tokens()
    }

    /// Feed a byte chunk. Bytes are decoded incrementally as UTF-8; invalid
    /// sequences become U+FFFD and incomplete sequences are carried over to
    /// the next chunk or flushed by [`HtmlParser::finish`].
    pub fn feed_bytes(&mut self, chunk: &[u8]) -> Result<(), HtmlError> {
        if self.finished {
            return Err(HtmlError::AlreadyFinished);
        }
        let mut decoded = String::new();
        decode_utf8(&mut self.utf8_carry, chunk, &mut decoded, false);
        if !decoded.is_empty() {
            self.tokenizer.feed_str(&decoded);
        }
        self.drain_tokens()
    }

    /// Finish parsing: flush any carried UTF-8 bytes, emit remaining tokens,
    /// and ensure the document has the implied `html`/`head`/`body` skeleton.
    ///
    /// Calling `finish` again is a no-op.
    pub fn finish(&mut self) -> Result<(), HtmlError> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        let mut decoded = String::new();
        decode_utf8(&mut self.utf8_carry, &[], &mut decoded, true);
        if !decoded.is_empty() {
            self.tokenizer.feed_str(&decoded);
        }
        self.tokenizer.finish();
        self.drain_tokens()?;
        self.builder.finish()
    }

    /// Borrow the document built so far. The document may be incomplete while
    /// parsing is still in progress.
    #[must_use]
    pub fn document(&self) -> &Document {
        self.builder.document()
    }

    /// Consume the parser and return the finished document.
    ///
    /// If [`HtmlParser::finish`] was not called, remaining buffered input is
    /// not processed; call `finish` first for complete results.
    #[must_use]
    pub fn into_document(self) -> Document {
        self.builder.into_document()
    }

    fn drain_tokens(&mut self) -> Result<(), HtmlError> {
        while let Some(token) = self.tokenizer.next_token() {
            self.builder.process_token(&token, &mut self.tokenizer)?;
        }
        Ok(())
    }
}

/// Parse a complete UTF-8 HTML string into a document whose scripts do not run.
pub fn parse_document(input: &str) -> Result<Document, HtmlError> {
    parse(HtmlParser::new(), input)
}

/// Like [`parse_document`], but for a document whose scripts run. `<noscript>`
/// holds only text there, so that nothing in it has an effect.
pub fn parse_document_with_scripts(input: &str) -> Result<Document, HtmlError> {
    let builder = TreeBuilder::new(ParserLimits::default(), true);
    parse(HtmlParser::with_builder(builder), input)
}

fn parse(mut parser: HtmlParser, input: &str) -> Result<Document, HtmlError> {
    parser.feed(input)?;
    parser.finish()?;
    Ok(parser.into_document())
}

/// Parse a complete HTML byte stream into a document. Invalid UTF-8 is
/// replaced with U+FFFD.
pub fn parse_document_bytes(input: &[u8]) -> Result<Document, HtmlError> {
    let mut parser = HtmlParser::new();
    parser.feed_bytes(input)?;
    parser.finish()?;
    Ok(parser.into_document())
}

fn decode_utf8(carry: &mut Vec<u8>, bytes: &[u8], out: &mut String, eof: bool) {
    carry.extend_from_slice(bytes);
    loop {
        if carry.is_empty() {
            break;
        }
        match std::str::from_utf8(carry) {
            Ok(valid) => {
                out.push_str(valid);
                carry.clear();
                break;
            }
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                if valid_up_to > 0 {
                    let prefix =
                        std::str::from_utf8(&carry[..valid_up_to]).expect("validated UTF-8 prefix");
                    out.push_str(prefix);
                    carry.drain(..valid_up_to);
                }
                match error.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        let take = invalid_len.min(carry.len());
                        carry.drain(..take);
                    }
                    None => {
                        if eof {
                            out.push('\u{FFFD}');
                            carry.clear();
                        }
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_decoder_handles_split_and_invalid_sequences() {
        let mut carry = Vec::new();
        let mut out = String::new();
        let emoji = "😀".as_bytes();
        decode_utf8(&mut carry, &emoji[..2], &mut out, false);
        assert!(out.is_empty());
        decode_utf8(&mut carry, &emoji[2..], &mut out, false);
        assert_eq!(out, "😀");

        out.clear();
        decode_utf8(&mut carry, &[b'a', 0xFF, b'b'], &mut out, false);
        assert_eq!(out, "a\u{FFFD}b");

        out.clear();
        decode_utf8(&mut carry, &[0xE2, 0x82], &mut out, false);
        assert!(out.is_empty());
        decode_utf8(&mut carry, &[], &mut out, true);
        assert_eq!(out, "\u{FFFD}");
        assert!(carry.is_empty());
    }
}
