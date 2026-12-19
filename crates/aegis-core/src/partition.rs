use serde::{Deserialize, Serialize};

use crate::{Origin, Site};

/// Key used for all persistent per-origin storage.
///
/// A third-party frame is partitioned by the site of the top-level document and
/// the origin of the frame itself. This prevents the same embedded origin from
/// linking activity across different top-level sites.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StoragePartitionKey {
    pub top_level_site: Site,
    pub origin: Origin,
}

impl StoragePartitionKey {
    #[must_use]
    pub fn new(top_level_site: Site, origin: Origin) -> Self {
        Self {
            top_level_site,
            origin,
        }
    }

    #[must_use]
    pub fn is_first_party(&self) -> bool {
        Site::from_origin(&self.origin).as_ref() == Some(&self.top_level_site)
    }
}

/// Cache partitions use the same boundary as storage partitions.
pub type CachePartitionKey = StoragePartitionKey;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Url;

    fn origin(input: &str) -> Origin {
        Origin::from_url(&Url::parse(input).expect("valid URL"))
    }

    #[test]
    fn first_party_when_top_level_site_matches_origin_site() {
        let top_level_site = Site::parse("https://example.com").expect("valid site");
        let key = StoragePartitionKey::new(top_level_site, origin("https://example.com/page"));

        assert!(key.is_first_party());
    }

    #[test]
    fn third_party_when_sites_differ() {
        let top_level_site = Site::parse("https://news.example").expect("valid site");
        let key = StoragePartitionKey::new(top_level_site, origin("https://tracker.example"));

        assert!(!key.is_first_party());
    }
}
