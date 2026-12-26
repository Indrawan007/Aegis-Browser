//! Filter lists: the network-rule subset of EasyList/uBlock syntax.
//!
//! A list is text lines. `||ads.example.com^` blocks that host and its
//! subdomains; `||example.com/banner` blocks a path prefix;
//! `@@||ads.example.com^` is an exception; `$` options restrict a rule
//! (`$third-party`, `$~third-party`, `$domain=news.site`, `$script`,
//! `$important`). Patterns with wildcards in the middle and cosmetic
//! rules (`##`, `#@#`) or scriptlets are counted and skipped: they are
//! not applied. Nothing is fetched or updated from the network; the
//! embedder supplies the text.

use aegis_core::{ResourceType, Site};
use url::Url;

use crate::trackers::normalize_domain;

/// What parsing a filter list found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FilterStats {
    /// Blocking network rules kept.
    pub rules: usize,
    /// Exception rules (`@@`) kept.
    pub exceptions: usize,
    /// Cosmetic rules and scriptlets: seen, not applied.
    pub cosmetic: usize,
    /// Rules skipped for unsupported pattern syntax.
    pub unsupported: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Block,
    Exception,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    third_party: Option<bool>,
    types: Vec<ResourceType>,
    negated_types: Vec<ResourceType>,
    domains: Vec<String>,
    negated_domains: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    kind: Kind,
    important: bool,
    /// Normalized host, or empty to match any host.
    host: String,
    /// Path prefix, when the rule only covers part of a host.
    path: Option<String>,
    options: Options,
}

/// Network rules from a filter list, checked before tracker blocking.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterList {
    rules: Vec<Rule>,
}

impl FilterList {
    /// Parse filter list text. The returned stats say what was kept,
    /// what was cosmetic-only, and what used unsupported syntax.
    #[must_use]
    pub fn parse(text: &str) -> (Self, FilterStats) {
        let mut list = Self::default();
        let mut stats = FilterStats::default();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty()
                || line.starts_with('!')
                || line.starts_with('[')
                || line.starts_with('#')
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
                    list.rules.push(rule);
                }
                Err(()) => stats.unsupported += 1,
            }
        }
        (list, stats)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether any rule blocks this request. Important block rules beat
    /// exceptions; other exceptions beat plain block rules.
    #[must_use]
    pub fn matches(
        &self,
        url: &Url,
        is_third_party: bool,
        top_level_site: &Site,
        resource_type: ResourceType,
    ) -> bool {
        let blocked = |rule: &Rule| {
            rule.kind == Kind::Block
                && rule_applies(rule, url, is_third_party, top_level_site, resource_type)
        };
        if self
            .rules
            .iter()
            .any(|rule| rule.important && blocked(rule))
        {
            return true;
        }
        let excepted = self.rules.iter().any(|rule| {
            rule.kind == Kind::Exception
                && rule_applies(rule, url, is_third_party, top_level_site, resource_type)
        });
        !excepted && self.rules.iter().any(blocked)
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
        None => (body, ParsedOptions::default()),
    };
    let (host, path) = parse_pattern(pattern)?;
    Ok(Rule {
        kind,
        important: options.important,
        host,
        path,
        options: options.rest,
    })
}

#[derive(Default)]
struct ParsedOptions {
    important: bool,
    rest: Options,
}

fn parse_options(text: &str) -> Result<ParsedOptions, ()> {
    let mut parsed = ParsedOptions {
        important: false,
        rest: Options::default(),
    };
    for option in text.split(',') {
        let option = option.trim();
        let (negated, name) = match option.strip_prefix('~') {
            Some(name) => (true, name),
            None => (false, option),
        };
        match name {
            "third-party" => parsed.rest.third_party = Some(!negated),
            "important" => parsed.important = !negated,
            _ if name.starts_with("domain=") => {
                if negated {
                    return Err(());
                }
                for domain in name["domain=".len()..].split('|') {
                    let domain = domain.trim();
                    match domain.strip_prefix('~') {
                        Some(domain) => parsed.rest.negated_domains.push(normalize_domain(domain)),
                        None => parsed.rest.domains.push(normalize_domain(domain)),
                    }
                }
            }
            _ if name.starts_with("scriptlet") => return Err(()),
            _ => {
                if let Some(resource_type) = resource_type_of(name) {
                    if negated {
                        parsed.rest.negated_types.push(resource_type);
                    } else {
                        parsed.rest.types.push(resource_type);
                    }
                }
                // Unknown options are ignored: the rule still counts.
            }
        }
    }
    Ok(parsed)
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

/// The host and optional path prefix a pattern covers. An empty host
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
    let host = host.strip_suffix('^').unwrap_or(host);
    let host = normalize_domain(host);
    if !host.is_empty() && !is_host_chars(&host) {
        return Err(());
    }
    let path = path.and_then(|path| {
        let path = path.strip_suffix('^').unwrap_or(&path).to_owned();
        // `/*` (or a lone `*`) covers the whole host.
        (path != "/*" && path != "*").then_some(path)
    });
    if path.as_deref().is_some_and(|path| path.contains('*')) {
        return Err(());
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
    top_level_site: &Site,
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
    let top_level_host = top_level_site.host();
    if !options.domains.is_empty()
        && !options
            .domains
            .iter()
            .any(|domain| host_or_subdomain(top_level_host, domain))
    {
        return false;
    }
    if options
        .negated_domains
        .iter()
        .any(|domain| host_or_subdomain(top_level_host, domain))
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if !rule.host.is_empty() && !host_or_subdomain(&normalize_domain(host), &rule.host) {
        return false;
    }
    match &rule.path {
        Some(path) => url.path().starts_with(path.as_str()),
        None => true,
    }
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

    fn site(text: &str) -> Site {
        Site::from_url(&url(text)).expect("site")
    }

    fn check(list: &FilterList, cases: &[(&str, bool, ResourceType)]) {
        let top = site("https://news.example/");
        for (target, expected, resource_type) in cases {
            let target_url = url(target);
            let third_party = Site::from_url(&target_url) != Some(top.clone());
            assert_eq!(
                list.matches(&target_url, third_party, &top, *resource_type),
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
||own.example.com^$~third-party
||scoped.example.net^$domain=news.example
||typed.example.net^$script
||nottype.example.net^$~image
",
        );
        let top = site("https://news.example/");
        let third = |target: &str, resource_type| {
            let target_url = url(target);
            list.matches(&target_url, true, &top, resource_type)
        };
        let first = |target: &str, resource_type| {
            let target_url = url(target);
            list.matches(&target_url, false, &top, resource_type)
        };
        assert!(first("https://tracker.example.net/a", ResourceType::Fetch));
        assert!(third("https://ads.example.net/a", ResourceType::Fetch));
        assert!(!first("https://ads.example.net/a", ResourceType::Fetch));
        assert!(!third("https://own.example.com/a", ResourceType::Fetch));
        assert!(third("https://scoped.example.net/a", ResourceType::Fetch));
        assert!(third("https://typed.example.net/a", ResourceType::Script));
        assert!(!third("https://typed.example.net/a", ResourceType::Image));
        assert!(third("https://nottype.example.net/a", ResourceType::Fetch));
        assert!(!third("https://nottype.example.net/a", ResourceType::Image));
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
        let top = site("https://news.example/");
        assert!(list.matches(
            &url("https://ok.example.com/x"),
            true,
            &top,
            ResourceType::Fetch
        ));
        assert!(!list.matches(
            &url("https://anything.example/banner1.gif"),
            true,
            &top,
            ResourceType::Image
        ));
    }

    #[test]
    fn domain_option_requires_the_top_level_site() {
        let (list, _) =
            FilterList::parse("||ads.example.net^$domain=news.example|~sport.example\n");
        let target = url("https://ads.example.net/a.js");
        assert!(list.matches(
            &target,
            true,
            &site("https://news.example/"),
            ResourceType::Script
        ));
        assert!(list.matches(
            &target,
            true,
            &site("https://www.news.example/"),
            ResourceType::Script
        ));
        assert!(!list.matches(
            &target,
            true,
            &site("https://sport.example/"),
            ResourceType::Script
        ));
        assert!(!list.matches(
            &target,
            true,
            &site("https://other.example/"),
            ResourceType::Script
        ));
    }
}
