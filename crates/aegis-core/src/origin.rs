use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use url::{Origin as UrlOrigin, Url};

/// A web origin: scheme + host + port.
///
/// Opaque origins (for example `data:` or `file:`) are represented explicitly
/// and are never valid keys for persistent storage.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Origin(Option<UrlOrigin>);

impl Origin {
    /// Derive the origin of a parsed URL.
    #[must_use]
    pub fn from_url(url: &Url) -> Self {
        match url.origin() {
            origin @ UrlOrigin::Tuple(..) => Self(Some(origin)),
            UrlOrigin::Opaque(_) => Self(None),
        }
    }

    /// Parse an origin from its ASCII serialization.
    ///
    /// `"null"` is accepted as an opaque origin. Other opaque origins cannot be
    /// reconstructed from a string and are treated as `null`.
    pub fn parse(input: &str) -> Result<Self, url::ParseError> {
        if input == "null" {
            return Ok(Self(None));
        }
        let url = Url::parse(input)?;
        Ok(Self::from_url(&url))
    }

    #[must_use]
    pub fn is_opaque(&self) -> bool {
        self.0.is_none()
    }

    #[must_use]
    pub fn scheme(&self) -> Option<&str> {
        self.0.as_ref().map(|origin| match origin {
            UrlOrigin::Tuple(scheme, _, _) => scheme.as_str(),
            UrlOrigin::Opaque(_) => "null",
        })
    }

    #[must_use]
    pub fn ascii_serialization(&self) -> String {
        self.0
            .as_ref()
            .map_or_else(|| "null".to_owned(), UrlOrigin::ascii_serialization)
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.ascii_serialization())
    }
}

impl Serialize for Origin {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.ascii_serialization())
    }
}

impl<'de> Deserialize<'de> for Origin {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_and_normalizes_tuple_origin() {
        let url = Url::parse("https://Example.COM:443/path").expect("valid URL");
        let origin = Origin::from_url(&url);

        assert!(!origin.is_opaque());
        assert_eq!(origin.scheme(), Some("https"));
        assert_eq!(origin.ascii_serialization(), "https://example.com");
    }

    #[test]
    fn opaque_origin_roundtrips_as_null() {
        let url = Url::parse("data:text/plain,hello").expect("valid URL");
        let origin = Origin::from_url(&url);

        assert!(origin.is_opaque());
        assert_eq!(origin.ascii_serialization(), "null");
        assert_eq!(Origin::parse("null").expect("valid origin"), origin);
    }
}
