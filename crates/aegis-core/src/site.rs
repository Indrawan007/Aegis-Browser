use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use url::{Host, Url};

use crate::{CoreError, Origin};

/// A site is a scheme plus a registrable domain (eTLD+1).
///
/// Site is the unit used for process isolation and storage partitioning. Only
/// `http` and `https` URLs have a site; opaque and non-web schemes return `None`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Site(String);

impl Site {
    /// Derive a site from a URL.
    #[must_use]
    pub fn from_url(url: &Url) -> Option<Self> {
        let scheme = url.scheme();
        if scheme != "http" && scheme != "https" {
            return None;
        }

        let host = canonical_host(url)?;
        let registrable = if is_ip_literal(&host) {
            host
        } else {
            psl::domain_str(&host).unwrap_or(&host).to_owned()
        };

        Some(Self(format!("{scheme}://{registrable}")))
    }

    /// Derive a site from an origin.
    #[must_use]
    pub fn from_origin(origin: &Origin) -> Option<Self> {
        if origin.is_opaque() {
            return None;
        }
        let url = Url::parse(&origin.ascii_serialization()).ok()?;
        Self::from_url(&url)
    }

    /// Parse a site from a URL string.
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        let url = Url::parse(input).map_err(|error| CoreError::InvalidUrl(error.to_string()))?;
        Self::from_url(&url).ok_or_else(|| CoreError::InvalidSite(input.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn scheme(&self) -> &str {
        self.0.split_once("://").map_or("", |(scheme, _)| scheme)
    }

    #[must_use]
    pub fn host(&self) -> &str {
        self.0.split_once("://").map_or("", |(_, host)| host)
    }

    #[must_use]
    pub fn is_secure(&self) -> bool {
        self.scheme() == "https"
    }
}

impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for Site {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Site {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// Whether anybody can get a name below this domain, as with `com` or `co.uk`.
/// Sites below it have nothing to do with each other.
#[must_use]
pub fn is_public_suffix(domain: &str) -> bool {
    psl::domain_str(domain).is_none()
}

fn canonical_host(url: &Url) -> Option<String> {
    match url.host()? {
        Host::Domain(domain) => Some(domain.trim_end_matches('.').to_ascii_lowercase()),
        Host::Ipv4(address) => Some(address.to_string()),
        Host::Ipv6(address) => Some(format!("[{address}]")),
    }
}

fn is_ip_literal(host: &str) -> bool {
    host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(input: &str) -> Site {
        let url = Url::parse(input).expect("valid URL");
        Site::from_url(&url).expect("web URL has a site")
    }

    #[test]
    fn reduces_subdomains_to_registrable_domain() {
        assert_eq!(
            site("https://www.example.co.uk/path").as_str(),
            "https://example.co.uk"
        );
        assert_eq!(
            site("http://a.b.example.com").as_str(),
            "http://example.com"
        );
    }

    #[test]
    fn knows_public_suffixes() {
        for (domain, expected) in [
            ("com", true),
            ("co.uk", true),
            ("github.io", true),
            ("localhost", true),
            ("example.com", false),
            ("www.example.co.uk", false),
        ] {
            assert_eq!(is_public_suffix(domain), expected, "{domain}");
        }
    }

    #[test]
    fn keeps_ip_and_localhost_hosts() {
        assert_eq!(
            site("https://127.0.0.1:8443/").as_str(),
            "https://127.0.0.1"
        );
        assert_eq!(site("http://localhost:3000/").as_str(), "http://localhost");
        assert_eq!(site("https://[::1]:443/").as_str(), "https://[::1]");
    }

    #[test]
    fn rejects_non_web_schemes_and_opaque_origins() {
        let file = Url::parse("file:///tmp/a").expect("valid URL");
        assert_eq!(Site::from_url(&file), None);

        let data = Url::parse("data:text/plain,hello").expect("valid URL");
        let origin = Origin::from_url(&data);
        assert_eq!(Site::from_origin(&origin), None);
    }

    #[test]
    fn site_roundtrips_through_serde() {
        let value = site("https://www.example.com/a");
        let json = serde_json::to_string(&value).expect("serialize");
        let decoded: Site = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, value);
    }
}
