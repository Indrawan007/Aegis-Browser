use aegis_core::{UnixMillis, is_public_suffix};
use url::{Host, Url};

use crate::date::parse_date;
use crate::error::StorageError;

/// Longest time that a cookie lasts, in seconds: 400 days.
const MAX_AGE: u64 = 400 * 24 * 60 * 60;
/// The same for cookies of scripts: 7 days. Many of them belong to trackers that
/// run on the page itself.
pub(crate) const MAX_SCRIPT_AGE: u64 = 7 * 24 * 60 * 60;
/// Longest name and value together, and longest path.
const MAX_COOKIE_BYTES: usize = 4096;
const MAX_PATH_BYTES: usize = 1024;

/// Context for SameSite cookie decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CookieRequestContext {
    pub is_top_level_navigation: bool,
    /// False for methods such as POST, which can change something.
    pub is_safe_method: bool,
    /// Whether another site started the request or passed it on.
    pub is_from_other_site: bool,
}

impl CookieRequestContext {
    #[must_use]
    pub const fn same_site() -> Self {
        Self {
            is_top_level_navigation: false,
            is_safe_method: true,
            is_from_other_site: false,
        }
    }

    #[must_use]
    pub const fn cross_site_navigation() -> Self {
        Self {
            is_top_level_navigation: true,
            is_safe_method: true,
            is_from_other_site: true,
        }
    }

    #[must_use]
    pub const fn cross_site_subresource() -> Self {
        Self {
            is_top_level_navigation: false,
            is_safe_method: true,
            is_from_other_site: true,
        }
    }
}

/// SameSite cookie attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Lax,
    Strict,
    None,
}

impl SameSite {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lax => "Lax",
            Self::Strict => "Strict",
            Self::None => "None",
        }
    }

    pub fn parse(value: &str) -> Result<Self, StorageError> {
        match value.to_ascii_lowercase().as_str() {
            "lax" => Ok(Self::Lax),
            "strict" => Ok(Self::Strict),
            "none" => Ok(Self::None),
            _ => Err(StorageError::InvalidCookie(format!(
                "unknown SameSite value `{value}`"
            ))),
        }
    }
}

/// A cookie stored in a partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    /// The host that gets the cookie. With a dot in front, those below it too.
    pub domain: String,
    pub path: String,
    pub expires_at: Option<UnixMillis>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
}

/// Input for setting a cookie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieInput {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub expires_at: Option<UnixMillis>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
}

impl CookieInput {
    /// Parse a `Set-Cookie` header value.
    ///
    /// This parser is intentionally strict about control characters and caps
    /// stored value size at 4096 bytes for the full name/value pair.
    pub fn parse_set_cookie(header: &str, now: UnixMillis) -> Result<Self, StorageError> {
        let mut parts = header.split(';');
        let name_value = parts
            .next()
            .ok_or_else(|| StorageError::InvalidCookie("empty Set-Cookie".into()))?;
        let (name, value) = name_value
            .split_once('=')
            .ok_or_else(|| StorageError::InvalidCookie("missing cookie name=value".into()))?;
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            return Err(StorageError::InvalidCookie("name cannot be empty".into()));
        }
        if name.len() + value.len() + 1 > MAX_COOKIE_BYTES {
            return Err(StorageError::InvalidCookie("cookie too large".into()));
        }

        let mut domain = None;
        let mut path = None;
        let mut expires_at = None;
        let mut max_age_seen = false;
        let mut secure = false;
        let mut http_only = false;
        let mut same_site = SameSite::Lax; // modern browser default

        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (attr, attr_value) = match part.split_once('=') {
                Some((k, v)) => (k.trim().to_ascii_lowercase(), Some(v.trim())),
                None => (part.to_ascii_lowercase(), None),
            };
            match attr.as_str() {
                "domain" => {
                    let v = attr_value.unwrap_or_default();
                    if !v.is_empty() {
                        domain = Some(v.trim_start_matches('.').to_ascii_lowercase());
                    }
                }
                // Others stand for the path of the request.
                "path" => path = attr_value.filter(|v| v.starts_with('/')).map(str::to_owned),
                "secure" => secure = true,
                "httponly" => http_only = true,
                "samesite" => {
                    let v = attr_value.unwrap_or_default();
                    same_site = SameSite::parse(v).unwrap_or(SameSite::Lax);
                }
                "max-age" => {
                    if let Some(v) = attr_value {
                        if let Ok(seconds) = v.parse::<i64>() {
                            max_age_seen = true;
                            expires_at = Some(match u64::try_from(seconds) {
                                Ok(seconds @ 1..) => now.saturating_add_secs(seconds),
                                _ => UnixMillis(0),
                            });
                        }
                    }
                }
                "expires" if !max_age_seen => {
                    expires_at = attr_value.and_then(parse_date).or(expires_at);
                }
                _ => {}
            }
        }

        let latest = now.saturating_add_secs(MAX_AGE);
        let expires_at = expires_at.map(|time: UnixMillis| time.min(latest));
        let input = Self {
            name: name.to_owned(),
            value: value.to_owned(),
            domain,
            path,
            expires_at,
            secure,
            http_only,
            same_site,
        };
        input.validate()?;
        Ok(input)
    }

    pub fn validate(&self) -> Result<(), StorageError> {
        if self.name.is_empty() {
            return Err(StorageError::InvalidCookie("name cannot be empty".into()));
        }
        if self
            .name
            .chars()
            .any(|c| c == ';' || c == '=' || c.is_control())
        {
            return Err(StorageError::InvalidCookie(
                "name contains invalid characters".into(),
            ));
        }
        if self.value.chars().any(char::is_control) {
            return Err(StorageError::InvalidCookie(
                "value contains control characters".into(),
            ));
        }
        if let Some(path) = &self.path {
            let is_long = path.len() > MAX_PATH_BYTES;
            if is_long || !path.starts_with('/') || path.chars().any(char::is_control) {
                return Err(StorageError::InvalidCookie("invalid path".into()));
            }
        }
        if self.same_site == SameSite::None && !self.secure {
            return Err(StorageError::InvalidCookie(
                "SameSite=None requires Secure".into(),
            ));
        }
        // Servers trust these names.
        let starts_with = |prefix: &str| {
            let start = self.name.get(..prefix.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        };
        let is_for_host = self.domain.is_none() && self.path.as_deref() == Some("/");
        if (starts_with("__Secure-") && !self.secure)
            || (starts_with("__Host-") && !(self.secure && is_for_host))
        {
            return Err(StorageError::InvalidCookie(
                "the name promises more than the attributes".into(),
            ));
        }
        Ok(())
    }
}

/// Whether a host gets cookies of a domain, as [`normalize_domain`] returns it.
#[must_use]
pub fn domain_matches(request_host: &str, cookie_domain: &str) -> bool {
    match cookie_domain.strip_prefix('.') {
        Some(domain) => request_host == domain || request_host.ends_with(cookie_domain),
        None => request_host == cookie_domain,
    }
}

/// Whether nobody on the way to the server can read or change something.
#[must_use]
pub fn is_trustworthy(url: &Url) -> bool {
    url.scheme() == "https"
        || match url.host() {
            Some(Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        }
}

/// Returns true when a request path matches a cookie path per RFC-like prefix rules.
#[must_use]
pub fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    if cookie_path == "/" {
        return true;
    }
    let prefix = if cookie_path.ends_with('/') {
        cookie_path.to_owned()
    } else {
        format!("{cookie_path}/")
    };
    request_path.starts_with(&prefix)
}

/// Canonical default cookie path for a URL.
#[must_use]
pub fn default_path(url: &Url) -> String {
    let path = url.path();
    if path.is_empty() || !path.starts_with('/') {
        return "/".into();
    }
    if path == "/" {
        return "/".into();
    }
    let mut segments: Vec<&str> = path.split('/').collect();
    // remove last segment (file/name)
    if segments.len() > 1 {
        segments.pop();
    }
    let joined = segments.join("/");
    if joined.is_empty() || joined == "/" {
        "/".into()
    } else {
        joined
    }
}

/// The domain of a cookie as it is stored: the host of the URL if only that gets
/// the cookie, and otherwise `requested` with a dot in front.
pub fn normalize_domain(url: &Url, requested: Option<&str>) -> Result<String, StorageError> {
    let host = url
        .host_str()
        .ok_or_else(|| StorageError::InvalidCookie("URL has no host".into()))?
        .to_ascii_lowercase();
    let Some(requested) = requested else {
        return Ok(host);
    };
    let requested = requested.trim_start_matches('.').to_ascii_lowercase();
    let is_name = matches!(url.host(), Some(Host::Domain(_)));
    if requested.is_empty() || (requested == host && (!is_name || is_public_suffix(&host))) {
        return Ok(host);
    }
    let domain = format!(".{requested}");
    // Otherwise a site could set cookies for all others below `com`.
    if !is_name || is_public_suffix(&requested) || !domain_matches(&host, &domain) {
        return Err(StorageError::InvalidCookie(
            "cookie domain does not match request host".into(),
        ));
    }
    Ok(domain)
}

#[must_use]
pub fn same_site_allows(
    cookie: SameSite,
    is_cross_site: bool,
    context: CookieRequestContext,
) -> bool {
    match cookie {
        SameSite::None => true,
        SameSite::Strict => !is_cross_site,
        SameSite::Lax => {
            !is_cross_site || (context.is_top_level_navigation && context.is_safe_method)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_match_rules() {
        assert!(domain_matches("www.example.com", ".example.com"));
        assert!(domain_matches("example.com", ".example.com"));
        assert!(!domain_matches("badexample.com", ".example.com"));
        assert!(domain_matches("example.com", "example.com"));
        assert!(!domain_matches("www.example.com", "example.com"));
    }

    #[test]
    fn domains_reach_no_further_than_the_site() {
        for (url, requested, expected) in [
            ("https://a.example.com/", None, Some("a.example.com")),
            (
                "https://a.example.com/",
                Some("example.com"),
                Some(".example.com"),
            ),
            (
                "https://a.example.com/",
                Some(".A.Example.com"),
                Some(".a.example.com"),
            ),
            ("https://a.example.com/", Some("b.example.com"), None),
            ("https://a.example.com/", Some("com"), None),
            ("https://a.example.co.uk/", Some("co.uk"), None),
            ("https://user.github.io/", Some("github.io"), None),
            ("http://localhost/", Some("localhost"), Some("localhost")),
            ("http://127.0.0.1/", Some("127.0.0.1"), Some("127.0.0.1")),
            ("http://127.0.0.1/", Some("0.0.1"), None),
        ] {
            let url = Url::parse(url).unwrap();
            let domain = normalize_domain(&url, requested).ok();
            assert_eq!(domain.as_deref(), expected, "{url} {requested:?}");
        }
    }

    #[test]
    fn unusual_attributes() {
        let now = UnixMillis(1_000_000_000_000);
        let parse = |header: &str| CookieInput::parse_set_cookie(header, now);
        let end = |header: &str| parse(header).unwrap().expires_at;
        let date = "Expires=Mon, 10 Sep 2001 01:46:40 GMT";
        let next_day = Some(now.saturating_add_secs(86_400));
        assert_eq!(end("a=1"), None);
        assert_eq!(end("a=1; Expires=soon"), None);
        assert_eq!(end(&format!("a=1; {date}")), next_day);
        // `Max-Age` counts, wherever it is.
        let soon = Some(now.saturating_add_secs(60));
        assert_eq!(end(&format!("a=1; {date}; Max-Age=60")), soon);
        assert_eq!(end(&format!("a=1; Max-Age=60; {date}")), soon);
        let latest = Some(now.saturating_add_secs(MAX_AGE));
        assert_eq!(end("a=1; Max-Age=99999999999"), latest);
        assert_eq!(end("a=1; Expires=Fri, 31 Dec 9999 23:59:59 GMT"), latest);

        let cookie = parse("a=1; Path=app; SameSite=Whatever").unwrap();
        assert_eq!((cookie.path, cookie.same_site), (None, SameSite::Lax));
        for header in [
            "__Secure-a=1",
            "__Host-a=1; Secure",
            "__host-a=1; Secure; Path=/; Domain=example.com",
            "a=1; SameSite=None",
        ] {
            assert!(parse(header).is_err(), "{header}");
        }
        assert!(parse("__Secure-a=1; Secure").is_ok());
        assert!(parse("__Host-a=1; Secure; Path=/").is_ok());
    }

    #[test]
    fn path_match_rules() {
        assert!(path_matches("/", "/"));
        assert!(path_matches("/app/index", "/app"));
        assert!(!path_matches("/app2", "/app"));
    }

    #[test]
    fn parse_set_cookie_supports_common_attributes() {
        let now = UnixMillis(1_000);
        let c = CookieInput::parse_set_cookie(
            "sid=abc; Path=/; Domain=.example.com; Secure; HttpOnly; SameSite=None; Max-Age=60",
            now,
        )
        .expect("parse");
        assert_eq!(c.name, "sid");
        assert_eq!(c.value, "abc");
        assert_eq!(c.domain.as_deref(), Some("example.com"));
        assert_eq!(c.path.as_deref(), Some("/"));
        assert!(c.secure);
        assert!(c.http_only);
        assert_eq!(c.same_site, SameSite::None);
        assert_eq!(c.expires_at, Some(UnixMillis(61_000)));
    }

    #[test]
    fn same_site_rules_match_navigation_context() {
        assert!(!same_site_allows(
            SameSite::Strict,
            true,
            CookieRequestContext::cross_site_navigation()
        ));
        assert!(same_site_allows(
            SameSite::Lax,
            true,
            CookieRequestContext::cross_site_navigation()
        ));
        assert!(!same_site_allows(
            SameSite::Lax,
            true,
            CookieRequestContext::cross_site_subresource()
        ));
        assert!(same_site_allows(
            SameSite::None,
            true,
            CookieRequestContext::cross_site_subresource()
        ));
    }
}
