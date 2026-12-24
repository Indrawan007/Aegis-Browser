//! Addresses that the user types, and those that are shown.

use aegis_core::Url;

/// Understand what the user typed into the address bar.
pub fn parse_address(text: &str) -> Result<Url, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Type an address first".into());
    }
    let has_scheme = text.contains("://");
    let address = if has_scheme {
        text.to_owned()
    } else if text.contains(char::is_whitespace) {
        return Err(format!(
            "`{text}` is not an address, and there is no search yet"
        ));
    } else {
        // Servers on this computer rarely have a certificate.
        let host = text.split(['/', '?', '#']).next().unwrap_or_default();
        let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
        let is_local = matches!(name, "localhost" | "127.0.0.1" | "[::1]");
        let scheme = if is_local { "http" } else { "https" };
        format!("{scheme}://{text}")
    };
    let url =
        Url::parse(&address).map_err(|error| format!("`{text}` is not an address: {error}"))?;
    if is_web(&url) {
        Ok(url)
    } else {
        Err(format!(
            "Addresses with `{}:` do not work here",
            url.scheme()
        ))
    }
}

pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Whether others on the way to the server can read and change the page.
pub fn is_insecure(url: &Url) -> bool {
    url.scheme() != "https" && !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Whether both addresses are places in the same document.
pub fn is_same_document(a: &Url, b: &Url) -> bool {
    let whole = |url: &Url| {
        let mut url = url.clone();
        url.set_fragment(None);
        url
    };
    whole(a) == whole(b)
}

/// Text of a page in one line without control characters, and not too long.
pub fn short_text(text: &str, max_chars: usize) -> String {
    let mut chars = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        // These change the order of the text around them.
        .filter(|ch| !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    let mut short: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses_get_a_scheme() {
        for (text, address) in [
            (" example.com ", "https://example.com/"),
            ("example.com:8443/a?b#c", "https://example.com:8443/a?b#c"),
            ("localhost:8000/x", "http://localhost:8000/x"),
            ("127.0.0.1", "http://127.0.0.1/"),
            ("localhost.example", "https://localhost.example/"),
            ("http://example.com", "http://example.com/"),
            ("bücher.example", "https://xn--bcher-kva.example/"),
        ] {
            assert_eq!(parse_address(text).unwrap().as_str(), address);
        }
        for text in [
            "",
            "two words",
            "file:///etc/passwd",
            "https://",
            "ftp://a.example",
        ] {
            assert!(parse_address(text).is_err(), "{text}");
        }
    }

    #[test]
    fn places_in_one_document_are_recognized() {
        let same = |a, b| is_same_document(&Url::parse(a).unwrap(), &Url::parse(b).unwrap());
        assert!(same("https://a.example/x#1", "https://a.example/x"));
        assert!(!same("https://a.example/x?1", "https://a.example/x"));
    }

    #[test]
    fn insecure_pages_are_recognized() {
        let insecure = |url| is_insecure(&Url::parse(url).unwrap());
        assert!(insecure("http://a.example/"));
        assert!(!insecure("https://a.example/"));
        assert!(!insecure("http://localhost:8000/"));
    }

    #[test]
    fn text_of_pages_is_made_harmless() {
        assert_eq!(short_text("a\nb\u{202e}c", 10), "a bc");
        assert_eq!(short_text("abcdef", 3), "abc…");
    }
}
