//! Filter lists: the network-rule subset of EasyList/uBlock syntax.
//!
//! A list is text lines. `||ads.example.com^` blocks that host and its
//! subdomains; `||example.com/banner` blocks a path prefix; `^` in a path
//! matches a separator character (or the end of the path); matching is on
//! the URL path, without the query;
//! `@@||ads.example.com^` is an exception; `$` options restrict a rule
//! (`$third-party`, `$~third-party`, `$domain=news.site`, `$script`,
//! `$important`). Matching is against the page's actual host for
//! `$domain=`, never against a guessed parent domain.
//!
//! Strictness matters: a rule with an option this parser does not implement
//! is rejected whole (counted as unsupported), never silently widened to a
//! plain block. Cosmetic rules (`##`, `#@#`) and scriptlets are likewise
//! counted and skipped. Nothing is fetched or updated from the network; the
//! embedder supplies the text, or not: [`FilterList::bundled`] is the small
//! list that ships with Aegis.

use std::collections::HashMap;

use aegis_core::ResourceType;
use url::Url;

use crate::trackers::normalize_domain;

/// Rules that come with Aegis. The file describes its format.
const BUNDLED: &str = include_str!("filters.txt");

/// What parsing a filter list found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FilterStats {
    /// Blocking network rules kept.
    pub rules: usize,
    /// Exception rules (`@@`) kept.
    pub exceptions: usize,
    /// Cosmetic rules and scriptlets: seen, not applied.
    pub cosmetic: usize,
    /// Rules skipped: unsupported pattern syntax, or an option this
    /// parser does not implement (the whole rule is dropped, never
    /// reinterpreted as a plain block).
    pub unsupported: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Block,
    Exception,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    important: bool,
    third_party: Option<bool>,
    types: Vec<ResourceType>,
    negated_types: Vec<ResourceType>,
    domains: Vec<String>,
    negated_domains: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    kind: Kind,
    /// Normalized host, or empty to match any host.
    host: String,
    /// Path pattern (with `^` separators), when the rule only covers
    /// part of a host.
    path: Option<String>,
    options: Options,
}

/// Network rules from a filter list, checked before tracker blocking.
///
/// Rules are indexed by host (plus one any-host bucket), so matching a
/// request only visits the rules for its host, its parent domains, and
/// the any-host rules — not the whole list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterList {
    rules: Vec<Rule>,
    by_host: HashMap<String, Vec<usize>>,
    any_host: Vec<usize>,
}

impl FilterList {
    /// The small list that comes with Aegis.
    #[must_use]
    pub fn bundled() -> Self {
        Self::parse(BUNDLED).0
    }

    /// Parse filter list text. The returned stats say what was kept,
    /// what was cosmetic-only, and what was rejected.
    #[must_use]
    pub fn parse(text: &str) -> (Self, FilterStats) {
        let mut list = Self::default();
        let mut stats = FilterStats::default();
        for raw in text.lines() {
            let line = raw.trim();
            // A `#` starts a comment, unless the line is a generic
            // cosmetic rule (`##...`, `#@#...`), which starts with `#` too.
            if line.is_empty()
                || line.starts_with('!')
                || line.starts_with('[')
                || (line.starts_with('#') && !is_cosmetic(line))
            {
                continue;
            }
            if is_cosmetic(line) {
                stats.cosmetic += 1;
                continue;
            }
            match parse_rule(line) {
                Ok(rule) => {
                    if rule.kind == Kind::Exception {
                        stats.exceptions += 1;
                    } else {
                        stats.rules += 1;
                    }
                    list.index(rule);
                }
                Err(()) => stats.unsupported += 1,
            }
        }
        (list, stats)
    }

    fn index(&mut self, rule: Rule) {
        let at = self.rules.len();
        if rule.host.is_empty() {
            self.any_host.push(at);
        } else {
            self.by_host.entry(rule.host.clone()).or_default().push(at);
        }
        self.rules.push(rule);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether any rule blocks this request. Important block rules beat
    /// exceptions; other exceptions beat plain block rules. `page_host`
    /// is the host of the page that starts the request (for `$domain=`).
    #[must_use]
    pub fn matches(
        &self,
        url: &Url,
        is_third_party: bool,
        page_host: &str,
        resource_type: ResourceType,
    ) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let page_host = normalize_domain(page_host);
        let host = url.host_str().map_or_else(String::new, normalize_domain);
        let mut candidates: Vec<&Rule> = Vec::new();
        let mut domain = host.as_str();
        loop {
            if let Some(at) = self.by_host.get(domain) {
                candidates.extend(at.iter().map(|&i| &self.rules[i]));
            }
            match domain.split_once('.') {
                Some((_, parent)) => domain = parent,
                None => break,
            }
        }
        candidates.extend(self.any_host.iter().map(|&i| &self.rules[i]));
        let applies =
            |rule: &Rule| rule_applies(rule, url, is_third_party, &page_host, resource_type);
        if candidates
            .iter()
            .any(|rule| rule.kind == Kind::Block && rule.options.important && applies(rule))
        {
            return true;
        }
        let excepted = candidates
            .iter()
            .any(|rule| rule.kind == Kind::Exception && applies(rule));
        !excepted
            && candidates
                .iter()
                .any(|rule| rule.kind == Kind::Block && applies(rule))
    }
}

/// Cosmetic rules hide page elements instead of blocking requests, and
/// scriptlets inject scripts: both need page-side machinery this list
/// does not have, so they are only counted.
fn is_cosmetic(line: &str) -> bool {
    line.contains("##")
        || line.contains("#@#")
        || line.contains("#$#")
        || line.contains("#@$#")
        || line.contains("#?#")
        || line.contains("#%#")
}

fn parse_rule(line: &str) -> Result<Rule, ()> {
    let (kind, body) = match line.strip_prefix("@@") {
        Some(rest) => (Kind::Exception, rest),
        None => (Kind::Block, line),
    };
    let (pattern, options) = match body.split_once('$') {
        Some((pattern, options)) => (pattern, parse_options(options)?),
        None => (body, Options::default()),
    };
    let (host, path) = parse_pattern(pattern)?;
    Ok(Rule {
        kind,
        host,
        path,
        options,
    })
}

/// Parse `$` options. Anything not implemented here rejects the whole
/// rule: guessing would turn a narrow rule into a broad block.
fn parse_options(text: &str) -> Result<Options, ()> {
    let mut options = Options::default();
    for option in text.split(',') {
        let option = option.trim();
        let (negated, name) = match option.strip_prefix('~') {
            Some(name) => (true, name),
            None => (false, option),
        };
        match name {
            "third-party" => options.third_party = Some(!negated),
            "important" => options.important = !negated,
            _ if name.starts_with("domain=") => {
                if negated {
                    return Err(());
                }
                for domain in name["domain=".len()..].split('|') {
                    let domain = domain.trim();
                    let (target, domain) = match domain.strip_prefix('~') {
                        Some(domain) => (&mut options.negated_domains, domain),
                        None => (&mut options.domains, domain),
                    };
                    if domain.is_empty() {
                        return Err(());
                    }
                    target.push(normalize_domain(domain));
                }
            }
            _ => {
                let Some(resource_type) = resource_type_of(name) else {
                    return Err(());
                };
                if negated {
                    options.negated_types.push(resource_type);
                } else {
                    options.types.push(resource_type);
                }
            }
        }
    }
    Ok(options)
}

fn resource_type_of(name: &str) -> Option<ResourceType> {
    Some(match name {
        "script" => ResourceType::Script,
        "stylesheet" => ResourceType::Stylesheet,
        "image" => ResourceType::Image,
        "media" => ResourceType::Media,
        "font" => ResourceType::Font,
        "xmlhttprequest" => ResourceType::Xhr,
        "fetch" => ResourceType::Fetch,
        "document" | "subdocument" => ResourceType::Document,
        "other" => ResourceType::Other,
        _ => return None,
    })
}

/// The host and optional path pattern a pattern covers. An empty host
/// matches every host.
fn parse_pattern(pattern: &str) -> Result<(String, Option<String>), ()> {
    let pattern = pattern.trim();
    // `||host` anchors at a subdomain boundary; a leading `/` is a
    // path on any host; anything else is read as `host[/path]`.
    let rest = pattern.strip_prefix("||").unwrap_or(pattern);
    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, Some(format!("/{path}"))),
        None => (rest, None),
    };
    // A `^` right after the host is the usual separator spelling.
    let host = host.strip_suffix('^').unwrap_or(host);
    let host = normalize_domain(host);
    if !host.is_empty() && !is_host_chars(&host) {
        return Err(());
    }
    let path = path.and_then(|path| {
        // `/*` (or a lone `*`) covers the whole host.
        (path != "/*" && path != "*").then_some(path)
    });
    // Path syntax this parser does not implement (wildcards anywhere but
    // the `/*` whole-host case above, query markers, regex brackets and
    // groups, a leading `/^` regex anchor) rejects the rule instead of
    // being matched as literal text.
    if let Some(path) = &path {
        let unsupported = path.chars().any(|c| {
            matches!(
                c,
                '*' | '?' | '#' | '|' | '[' | ']' | '\\' | '(' | ')' | '{' | '}'
            )
        }) || (path.starts_with("/^") && path.len() > 2);
        if unsupported {
            return Err(());
        }
    }
    // A bare word with no dot, slash, or `||` anchor is not a host
    // pattern we understand (it would be a substring match).
    if host.is_empty() && !rest.starts_with('/') && path.is_none() {
        return Err(());
    }
    if !rest.starts_with('/') && !pattern.starts_with("||") && !host.contains('.') {
        return Err(());
    }
    Ok((host, path))
}

fn is_host_chars(host: &str) -> bool {
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn rule_applies(
    rule: &Rule,
    url: &Url,
    is_third_party: bool,
    page_host: &str,
    resource_type: ResourceType,
) -> bool {
    let options = &rule.options;
    if options.third_party == Some(true) && !is_third_party {
        return false;
    }
    if options.third_party == Some(false) && is_third_party {
        return false;
    }
    if !options.types.is_empty() && !options.types.contains(&resource_type) {
        return false;
    }
    if options.negated_types.contains(&resource_type) {
        return false;
    }
    if !options.domains.is_empty()
        && !options
            .domains
            .iter()
            .any(|domain| host_or_subdomain(page_host, domain))
    {
        return false;
    }
    if options
        .negated_domains
        .iter()
        .any(|domain| host_or_subdomain(page_host, domain))
    {
        return false;
    }
    match &rule.path {
        Some(pattern) => path_matches(pattern, url.path()),
        None => true,
    }
}

/// Whether `path` starts with `pattern`, where `^` in the pattern
/// matches one separator character or the end of the path. A separator
/// is anything that is not a letter, digit, or one of `_-.%`: so a
/// pattern `/ads^` covers `/ads`, `/ads/x`, and `/ads?v=1`, but not
/// `/adsense`.
fn path_matches(pattern: &str, path: &str) -> bool {
    let mut rest = path;
    let mut tokens = pattern.chars().peekable();
    while let Some(token) = tokens.next() {
        if token == '^' {
            match rest.chars().next() {
                // The end of the path satisfies a trailing separator,
                // but not one with more pattern behind it.
                None => return tokens.peek().is_none(),
                Some(c) if is_separator(c) => rest = &rest[c.len_utf8()..],
                Some(_) => return false,
            }
            continue;
        }
        let Some(stripped) = rest.strip_prefix(token) else {
            return false;
        };
        rest = stripped;
    }
    true
}

fn is_separator(c: char) -> bool {
    !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.' | '%')
}

fn host_or_subdomain(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|head| head.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("url")
    }

    const PAGE: &str = "news.example";

    fn check(list: &FilterList, cases: &[(&str, bool, ResourceType)]) {
        for (target, expected, resource_type) in cases {
            let target_url = url(target);
            let host = target_url.host_str().expect("host");
            let third_party = normalize_domain(host) != PAGE;
            assert_eq!(
                list.matches(&target_url, third_party, PAGE, *resource_type),
                *expected,
                "{target} ({resource_type:?})"
            );
        }
    }

    #[test]
    fn anchored_host_rules_cover_subdomains_only() {
        let (list, stats) = FilterList::parse("||ads.example.com^\n");
        assert_eq!(stats.rules, 1);
        check(
            &list,
            &[
                ("https://ads.example.com/x.js", true, ResourceType::Script),
                (
                    "https://sub.ads.example.com/x.js",
                    true,
                    ResourceType::Script,
                ),
                ("https://example.com/x.js", false, ResourceType::Script),
                (
                    "https://ads.example.com.evil.test/x.js",
                    false,
                    ResourceType::Script,
                ),
                (
                    "https://evilads.example.com/x.js",
                    false,
                    ResourceType::Script,
                ),
            ],
        );
    }

    #[test]
    fn path_rules_and_exceptions() {
        let (list, stats) =
            FilterList::parse("||cdn.example.net/banner\n@@||cdn.example.net/banner/keep.js\n");
        assert_eq!((stats.rules, stats.exceptions), (1, 1));
        check(
            &list,
            &[
                (
                    "https://cdn.example.net/banner/ad.js",
                    true,
                    ResourceType::Script,
                ),
                (
                    "https://cdn.example.net/banner/keep.js",
                    false,
                    ResourceType::Script,
                ),
                (
                    "https://cdn.example.net/other.js",
                    false,
                    ResourceType::Script,
                ),
            ],
        );
    }

    #[test]
    fn separator_in_path_is_a_boundary_not_a_wildcard() {
        let (list, stats) = FilterList::parse("||cdn.example.net/ads^\n||cdn.example.net/b^foo\n");
        assert_eq!(stats.rules, 2);
        check(
            &list,
            &[
                ("https://cdn.example.net/ads", true, ResourceType::Fetch),
                (
                    "https://cdn.example.net/ads/x.js",
                    true,
                    ResourceType::Fetch,
                ),
                ("https://cdn.example.net/ads?v=1", true, ResourceType::Fetch),
                (
                    "https://cdn.example.net/adsense",
                    false,
                    ResourceType::Fetch,
                ),
                ("https://cdn.example.net/ads-2", false, ResourceType::Fetch),
                ("https://cdn.example.net/b/foo", true, ResourceType::Fetch),
                // The query string is not part of the path being matched.
                ("https://cdn.example.net/b?foo", false, ResourceType::Fetch),
                ("https://cdn.example.net/bfoo", false, ResourceType::Fetch),
            ],
        );
    }

    #[test]
    fn important_rules_beat_exceptions() {
        let (list, _) = FilterList::parse("||ads.example.com^$important\n@@||ads.example.com^\n");
        check(
            &list,
            &[("https://ads.example.com/x.js", true, ResourceType::Script)],
        );
    }

    #[test]
    fn options_scope_rules() {
        let (list, _) = FilterList::parse(
            "\
||tracker.example.net^
||ads.example.net^$third-party
||own.example^$~third-party
||scoped.example.net^$domain=news.example
||typed.example.net^$script
||nottype.example.net^$~image
",
        );
        let matches = |target: &str, third_party: bool, resource_type: ResourceType| {
            list.matches(&url(target), third_party, PAGE, resource_type)
        };
        assert!(matches(
            "https://tracker.example.net/a",
            false,
            ResourceType::Fetch
        ));
        assert!(matches(
            "https://ads.example.net/a",
            true,
            ResourceType::Fetch
        ));
        assert!(!matches(
            "https://ads.example.net/a",
            false,
            ResourceType::Fetch
        ));
        assert!(!matches("https://own.example/a", true, ResourceType::Fetch));
        assert!(matches("https://own.example/a", false, ResourceType::Fetch));
        assert!(matches(
            "https://scoped.example.net/a",
            true,
            ResourceType::Fetch
        ));
        assert!(matches(
            "https://typed.example.net/a",
            true,
            ResourceType::Script
        ));
        assert!(!matches(
            "https://typed.example.net/a",
            true,
            ResourceType::Image
        ));
        assert!(matches(
            "https://nottype.example.net/a",
            true,
            ResourceType::Fetch
        ));
        assert!(!matches(
            "https://nottype.example.net/a",
            true,
            ResourceType::Image
        ));
    }

    #[test]
    fn unknown_options_reject_the_whole_rule() {
        let (list, stats) = FilterList::parse(
            "\
||a.example.com^$badfilter
||b.example.com^$redirect=ad.js
||c.example.com^$xhr
||d.example.com^$popup
||e.example.com^$~websocket
||f.example.com^$scriptlet=foo
||g.example.com^$removeparam=/x
||ok.example.com^
",
        );
        assert_eq!(stats.unsupported, 7, "unsupported: {stats:?}");
        assert_eq!(stats.rules, 1);
        assert!(!list.is_empty());
        for host in ["a", "b", "c", "d", "e", "f", "g"] {
            assert!(
                !list.matches(
                    &url(&format!("https://{host}.example.com/x")),
                    true,
                    PAGE,
                    ResourceType::Fetch
                ),
                "{host} must not be blocked by a rejected rule"
            );
        }
        assert!(list.matches(
            &url("https://ok.example.com/x"),
            true,
            PAGE,
            ResourceType::Fetch
        ));
    }

    #[test]
    fn cosmetic_and_wildcard_rules_are_counted_not_applied() {
        let (list, stats) = FilterList::parse(
            "\
example.com##.ad-banner
example.com#@#.good
||a*.example.com^
/banner*.gif
||ok.example.com^
",
        );
        assert_eq!(stats.cosmetic, 2, "cosmetic: {stats:?}");
        assert_eq!(stats.unsupported, 2, "unsupported: {stats:?}");
        assert_eq!(stats.rules, 1);
        assert!(list.matches(
            &url("https://ok.example.com/x"),
            true,
            PAGE,
            ResourceType::Fetch
        ));
        assert!(!list.matches(
            &url("https://anything.example/banner1.gif"),
            true,
            PAGE,
            ResourceType::Image
        ));
    }

    #[test]
    fn generic_cosmetic_rules_are_counted() {
        let (list, stats) = FilterList::parse(
            "\
# a comment
##.ad-banner
#@#.good
! another comment
[Adblock Plus 2.0]
||ok.example.com^
",
        );
        assert_eq!(stats.cosmetic, 2, "cosmetic: {stats:?}");
        assert_eq!(stats.rules, 1);
        assert!(!list.is_empty());
    }

    #[test]
    fn unsupported_path_syntax_rejects_the_rule() {
        let (list, stats) = FilterList::parse(
            "\
||a.example/ads?x=1
||b.example/^banner/
||c.example/ad[b]
||d.example/a\\b
||e.example.net/(ad)
||f.example/x{1,2}
||ok.example^/fine.js
",
        );
        assert_eq!(stats.unsupported, 6, "unsupported: {stats:?}");
        assert_eq!(stats.rules, 1);
        assert!(list.matches(
            &url("https://ok.example/fine.js"),
            true,
            PAGE,
            ResourceType::Script
        ));
        assert!(!list.matches(
            &url("https://a.example/ads"),
            true,
            PAGE,
            ResourceType::Script
        ));
    }

    #[test]
    fn empty_domain_option_rejects_the_rule() {
        let (_, stats) = FilterList::parse(
            "\
||a.example^$domain=
||b.example^$domain=~
||c.example^$domain=ok.example|
||ok.example^$domain=news.example
",
        );
        assert_eq!(stats.unsupported, 3, "unsupported: {stats:?}");
        assert_eq!(stats.rules, 1);
    }

    #[test]
    fn domain_option_uses_the_page_host() {
        let (list, _) =
            FilterList::parse("||ads.example.net^$domain=news.example|~sport.example\n");
        let target = url("https://ads.example.net/a.js");
        assert!(list.matches(&target, true, "news.example", ResourceType::Script));
        assert!(list.matches(&target, true, "www.news.example", ResourceType::Script));
        assert!(!list.matches(&target, true, "sport.example", ResourceType::Script));
        assert!(!list.matches(&target, true, "www.sport.example", ResourceType::Script));
        assert!(!list.matches(&target, true, "other.example", ResourceType::Script));
    }

    #[test]
    fn the_host_index_finds_rules_in_a_large_list() {
        let mut text = String::new();
        for i in 0..20_000 {
            text.push_str(&format!("||ad{i}.example.com^\n"));
        }
        text.push_str("||zzlast.example.com^\n@@||ad7.example.com^\n");
        let (list, stats) = FilterList::parse(&text);
        assert_eq!(stats.rules, 20_001);
        assert_eq!(stats.exceptions, 1);
        assert!(list.matches(
            &url("https://zzlast.example.com/x"),
            true,
            PAGE,
            ResourceType::Fetch
        ));
        assert!(list.matches(
            &url("https://ad12345.example.com/x"),
            true,
            PAGE,
            ResourceType::Fetch
        ));
        // The exception still wins over the plain block for ad7.
        assert!(!list.matches(
            &url("https://ad7.example.com/x"),
            true,
            PAGE,
            ResourceType::Fetch
        ));
        assert!(!list.matches(
            &url("https://miss.example.com/x"),
            true,
            PAGE,
            ResourceType::Fetch
        ));
    }

    #[test]
    fn parsing_garbage_never_panics() {
        // Deterministic pseudo-random lines from the filter alphabet:
        // the parser must reject or accept, never crash.
        let alphabet: &[u8] = b"ab.|^$@/.,#~*%_-=:";
        let mut state: u64 = 0x51ab_2eed_1234;
        let mut text = String::new();
        for _ in 0..2_000 {
            let len = (state >> 17) % 48 + 1;
            let mut line = String::with_capacity(len as usize);
            for _ in 0..len {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                line.push(alphabet[(state >> 33) as usize % alphabet.len()] as char);
            }
            text.push_str(&line);
            text.push('\n');
        }
        let (list, stats) = FilterList::parse(&text);
        let total = stats.rules + stats.exceptions + stats.cosmetic + stats.unsupported;
        assert!(total <= 2_000, "every line counted at most once: {stats:?}");
        // And matching whatever survived must not panic either.
        let _ = list.matches(&url("https://a.b/c"), true, PAGE, ResourceType::Fetch);
        let _ = list.matches(&url("https://x.y/z^w"), false, "", ResourceType::Other);
    }

    #[test]
    fn the_bundled_list_parses_and_blocks_ad_servers() {
        let list = FilterList::bundled();
        assert!(!list.is_empty());
        assert!(list.matches(
            &url("https://www.googlesyndication.com/ads.js"),
            true,
            PAGE,
            ResourceType::Script
        ));
        assert!(list.matches(
            &url("https://tpc.googlesyndication.com/sodar.js"),
            false,
            "doubleclick.net",
            ResourceType::Script
        ));
    }
}
