use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    CachePartitionKey, Origin, RequestId, Site, SiteSettings, StoragePartitionKey, UnixMillis,
};

/// The kind of resource being requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResourceType {
    Document,
    Script,
    Stylesheet,
    Image,
    Font,
    Fetch,
    Xhr,
    Media,
    Other,
}

/// HTTP method subset used by the policy layer.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RequestMethod {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Options,
    Patch,
    Other(String),
}

/// Referrer minimization policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReferrerPolicy {
    NoReferrer,
    Origin,
    SameOrigin,
    #[default]
    StrictOriginWhenCrossOrigin,
}

/// Whether credentials may be attached to a request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CredentialMode {
    Omit,
    #[default]
    SameOrigin,
    Include,
}

/// Header transformations chosen by the policy layer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderPolicy {
    pub referrer: ReferrerPolicy,
    pub credentials: CredentialMode,
    pub remove_headers: Vec<String>,
}

/// Context available to the privacy policy engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestContext {
    pub request_id: RequestId,
    pub top_level_site: Site,
    pub initiator: Origin,
    pub target: Url,
    pub resource_type: ResourceType,
    pub is_third_party: bool,
    pub method: RequestMethod,
    pub is_user_initiated: bool,
    /// What the user chose for the top-level site.
    pub settings: SiteSettings,
}

/// Why a request was blocked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockReason {
    Tracker,
    /// A rule from the filter list matched.
    Filter,
    ThirdPartyCookie,
    MixedContent,
    Certificate,
    Permission,
    InvalidScheme,
    Policy,
    Other(String),
}

/// A request mutation chosen by policy, for example stripping a referrer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModifiedRequest {
    pub request_id: RequestId,
    pub headers: Vec<(String, String)>,
}

/// A time-bounded authorization issued by the browser to the network process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestAuthorization {
    pub request_id: RequestId,
    pub partition: StoragePartitionKey,
    pub header_policy: HeaderPolicy,
    pub credentials: CredentialMode,
    pub cache_key: CachePartitionKey,
    pub expires_at: UnixMillis,
}

impl RequestAuthorization {
    #[must_use]
    pub fn is_valid_at(&self, now: UnixMillis) -> bool {
        !self.expires_at.is_expired_at(now)
    }
}

/// Result of evaluating a request against privacy and security policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyDecision {
    Allow(RequestAuthorization),
    Block(BlockReason),
    Modify(ModifiedRequest),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_expires_at_deadline() {
        let site = Site::parse("https://example.com").expect("valid site");
        let origin = Origin::parse("https://example.com").expect("valid origin");
        let authorization = RequestAuthorization {
            request_id: RequestId::new(1),
            partition: StoragePartitionKey::new(site, origin),
            header_policy: HeaderPolicy::default(),
            credentials: CredentialMode::SameOrigin,
            cache_key: StoragePartitionKey::new(
                Site::parse("https://example.com").expect("valid site"),
                Origin::parse("https://example.com").expect("valid origin"),
            ),
            expires_at: UnixMillis(2_000),
        };

        assert!(authorization.is_valid_at(UnixMillis(1_999)));
        assert!(!authorization.is_valid_at(UnixMillis(2_000)));
    }
}
