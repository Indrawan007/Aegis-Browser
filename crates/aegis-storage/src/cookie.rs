use aegis_core::UnixMillis;
use url::Url;

use crate::error::StorageError;

/// Context for SameSite cookie decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CookieRequestContext {
    /// True for top-level navigations the user initiated/clicked through.
    pub is_top_level_navigation: bool,
    /// False for a top-level navigation that another site started with a method
    /// such as POST. Lax does not allow these.
    pub is_safe_method: bool,
}

impl CookieRequestContext {
    #[must_use]
    pub const fn same_site() -> Self {
        Self {
            is_top_level_navigation: false,
            is_safe_method: true,
        }
    }

    #[must_use]
    pub const fn cross_site_navigation() -> Self {
        Self {
            is_top_level_navigation: true,
            is_safe_method: true,
        }
    }

    #[must_use]
    pub const fn cross_site_subresource() -> Self {
        Self {
            is_top_level_navigation: false,
            is_safe_method: true,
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
        if name.len() + value.len() + 1 > 4096 {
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
                "path" => {
                    if let Some(v) = attr_value.filter(|v| !v.is_empty()) {
                        path = Some(v.to_owned());
                    }
                }
                "secure" => secure = true,
                "httponly" => http_only = true,
                "samesite" => {
                    let v = attr_value.unwrap_or("Lax");
                    same_site = SameSite::parse(v)?;
                }
                "max-age" => {
                    if let Some(v) = attr_value {
                        if let Ok(seconds) = v.parse::<i64>() {
                            max_age_seen = true;
                            if seconds <= 0 {
                                expires_at = Some(UnixMillis(0));
                            } else {
                                expires_at = Some(now.saturating_add_secs(seconds as u64));
                            }
                        }
                    }
                }
                "expires" if !max_age_seen => {
                    // Minimal support: no RFC-date parser yet.
                    let _ = attr_value;
                }
                _ => {}
            }
        }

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
            if !path.starts_with('/') || path.chars().any(char::is_control) {
                return Err(StorageError::InvalidCookie("invalid path".into()));
            }
        }
        if self.same_site == SameSite::None && !self.secure {
            return Err(StorageError::InvalidCookie(
                "SameSite=None requires Secure".into(),
            ));
        }
        Ok(())
    }
}

/// Returns true when `request_host` matches the cookie domain (exact or suffix).
#[must_use]
pub fn domain_matches(request_host: &str, cookie_domain: &str) -> bool {
    let req = request_host.to_ascii_lowercase();
    let dom = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    if req == dom {
        return true;
    }
    req.ends_with(&format!(".{dom}"))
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

/// Normalize domain for storage: prefer explicit domain when valid for host, else host.
pub fn normalize_domain(url: &Url, requested: Option<&str>) -> Result<String, StorageError> {
    let host = url
        .host_str()
        .ok_or_else(|| StorageError::InvalidCookie("URL has no host".into()))?
        .to_ascii_lowercase();
    let Some(requested) = requested else {
        return Ok(host);
    };
    let requested = requested.trim_start_matches('.').to_ascii_lowercase();
    if requested.is_empty() {
        return Err(StorageError::InvalidCookie("domain cannot be empty".into()));
    }
    if !domain_matches(&host, &requested) {
        return Err(StorageError::InvalidCookie(
            "cookie domain does not match request host".into(),
        ));
    }
    Ok(requested)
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
        assert!(domain_matches("www.example.com", "example.com"));
        assert!(domain_matches("example.com", "example.com"));
        assert!(!domain_matches("badexample.com", "example.com"));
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
