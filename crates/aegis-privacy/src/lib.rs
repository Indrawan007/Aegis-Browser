#![forbid(unsafe_code)]
//! Privacy policy decision point (PDP) for Aegis.
//!
//! This crate evaluates request contexts and returns explicit policy decisions.
//! It does not perform network I/O, does not own storage, and does not depend on
//! DOM/renderer code.

use std::collections::BTreeSet;

use aegis_core::{
    BlockReason, CachePartitionKey, CredentialMode, HeaderPolicy, PolicyDecision, ReferrerPolicy,
    RequestAuthorization, RequestContext, ResourceType, StoragePartitionKey, UnixMillis,
};
use url::Url;

/// Third-party cookie/credential policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThirdPartyCookiePolicy {
    /// Omit credentials/cookies for third-party requests (default, conservative).
    #[default]
    BlockAll,
    /// Allow credentials/cookies for third-party requests (partition still applies).
    Allow,
}

/// Privacy engine configuration.
#[derive(Clone, Debug)]
pub struct PrivacyConfig {
    pub third_party_cookies: ThirdPartyCookiePolicy,
    pub block_trackers: bool,
    pub block_mixed_content: bool,
    pub referrer_policy: ReferrerPolicy,
    pub tracker_domains: BTreeSet<String>,
    pub authorization_ttl_secs: u64,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            third_party_cookies: ThirdPartyCookiePolicy::BlockAll,
            block_trackers: true,
            block_mixed_content: true,
            referrer_policy: ReferrerPolicy::StrictOriginWhenCrossOrigin,
            tracker_domains: BTreeSet::new(),
            authorization_ttl_secs: 30,
        }
    }
}

impl PrivacyConfig {
    #[must_use]
    pub fn with_tracker_domains<I, S>(mut self, domains: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tracker_domains = domains
            .into_iter()
            .map(|d| normalize_domain(&d.into()))
            .filter(|d| !d.is_empty())
            .collect();
        self
    }
}

/// Evaluates privacy/security policy for requests.
#[derive(Clone, Debug, Default)]
pub struct PrivacyEngine {
    config: PrivacyConfig,
}

impl PrivacyEngine {
    #[must_use]
    pub fn new(config: PrivacyConfig) -> Self {
        Self { config }
    }

    #[must_use]
    pub fn config(&self) -> &PrivacyConfig {
        &self.config
    }

    /// Evaluate a network request.
    #[must_use]
    pub fn evaluate(&self, context: &RequestContext, now: UnixMillis) -> PolicyDecision {
        if !matches!(context.target.scheme(), "http" | "https") {
            return PolicyDecision::Block(BlockReason::InvalidScheme);
        }

        if self.config.block_mixed_content && is_mixed_content(context) {
            return PolicyDecision::Block(BlockReason::MixedContent);
        }

        if self.config.block_trackers && self.is_tracker(&context.target) {
            return PolicyDecision::Block(BlockReason::Tracker);
        }

        let credentials = self.credential_mode_for(context);

        let header_policy = HeaderPolicy {
            referrer: self.config.referrer_policy,
            credentials,
            remove_headers: default_removed_headers(),
        };
        let partition =
            StoragePartitionKey::new(context.top_level_site.clone(), context.initiator.clone());
        let cache_key: CachePartitionKey = partition.clone();
        PolicyDecision::Allow(RequestAuthorization {
            request_id: context.request_id,
            partition,
            header_policy,
            credentials,
            cache_key,
            expires_at: now.saturating_add_secs(self.config.authorization_ttl_secs),
        })
    }

    fn credential_mode_for(&self, context: &RequestContext) -> CredentialMode {
        if context.is_third_party {
            match self.config.third_party_cookies {
                ThirdPartyCookiePolicy::BlockAll => CredentialMode::Omit,
                ThirdPartyCookiePolicy::Allow => CredentialMode::Include,
            }
        } else {
            CredentialMode::SameOrigin
        }
    }

    fn is_tracker(&self, target: &Url) -> bool {
        let Some(host) = target.host_str() else {
            return false;
        };
        let host = normalize_domain(host);
        self.config
            .tracker_domains
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
    }
}

fn is_mixed_content(context: &RequestContext) -> bool {
    context.top_level_site.is_secure()
        && context.target.scheme() == "http"
        && is_active_mixed_content(context.resource_type)
}

fn is_active_mixed_content(resource_type: ResourceType) -> bool {
    matches!(
        resource_type,
        ResourceType::Document
            | ResourceType::Script
            | ResourceType::Stylesheet
            | ResourceType::Fetch
            | ResourceType::Xhr
            | ResourceType::Other
    )
}

fn default_removed_headers() -> Vec<String> {
    vec!["x-client-data".to_owned(), "x-device-id".to_owned()]
}

fn normalize_domain(value: &str) -> String {
    value.trim().trim_start_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_core::{Origin, RequestId, RequestMethod, Site};

    fn ctx(target: &str, third_party: bool, resource_type: ResourceType) -> RequestContext {
        RequestContext {
            request_id: RequestId::new(1),
            top_level_site: Site::parse("https://app.example").unwrap(),
            initiator: if third_party {
                Origin::parse("https://tracker.example").unwrap()
            } else {
                Origin::parse("https://app.example").unwrap()
            },
            target: Url::parse(target).unwrap(),
            resource_type,
            is_third_party: third_party,
            method: RequestMethod::Get,
            is_user_initiated: false,
        }
    }

    #[test]
    fn blocks_tracker_domains() {
        let engine =
            PrivacyEngine::new(PrivacyConfig::default().with_tracker_domains(["tracker.example"]));
        let decision = engine.evaluate(
            &ctx(
                "https://sub.tracker.example/p.js",
                true,
                ResourceType::Script,
            ),
            UnixMillis(1_000),
        );
        assert!(matches!(
            decision,
            PolicyDecision::Block(BlockReason::Tracker)
        ));
    }

    #[test]
    fn blocks_active_mixed_content() {
        let engine = PrivacyEngine::default();
        let decision = engine.evaluate(
            &ctx("http://app.example/app.js", false, ResourceType::Script),
            UnixMillis(1_000),
        );
        assert!(matches!(
            decision,
            PolicyDecision::Block(BlockReason::MixedContent)
        ));
    }

    #[test]
    fn third_party_requests_omit_credentials() {
        let engine = PrivacyEngine::default();
        let decision = engine.evaluate(
            &ctx("https://cdn.example/image.png", true, ResourceType::Image),
            UnixMillis(1_000),
        );
        match decision {
            PolicyDecision::Allow(auth) => {
                assert_eq!(auth.credentials, CredentialMode::Omit);
                assert_eq!(
                    auth.header_policy.referrer,
                    ReferrerPolicy::StrictOriginWhenCrossOrigin
                );
                assert!(auth.is_valid_at(UnixMillis(1_001)));
            }
            other => panic!("expected allow, got {other:?}"),
        }
    }

    #[test]
    fn same_site_request_keeps_same_origin_credentials() {
        let engine = PrivacyEngine::default();
        let decision = engine.evaluate(
            &ctx("https://app.example/api", false, ResourceType::Fetch),
            UnixMillis(1_000),
        );
        match decision {
            PolicyDecision::Allow(auth) => assert_eq!(auth.credentials, CredentialMode::SameOrigin),
            other => panic!("expected allow, got {other:?}"),
        }
    }

    #[test]
    fn blocks_invalid_scheme() {
        let engine = PrivacyEngine::default();
        let mut context = ctx("https://app.example/", false, ResourceType::Document);
        context.target = Url::parse("file:///etc/passwd").unwrap();
        let decision = engine.evaluate(&context, UnixMillis(0));
        assert!(matches!(
            decision,
            PolicyDecision::Block(BlockReason::InvalidScheme)
        ));
    }
}
