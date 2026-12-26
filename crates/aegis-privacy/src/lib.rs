#![forbid(unsafe_code)]
//! Privacy policy decision point (PDP) for Aegis.
//!
//! This crate evaluates request contexts and returns explicit policy decisions.
//! It does not perform network I/O, does not own storage, and does not depend on
//! DOM/renderer code.

mod filters;
mod trackers;

pub use filters::{FilterList, FilterStats};
pub use trackers::TrackerList;

use aegis_core::{
    BlockReason, CachePartitionKey, CredentialMode, HeaderPolicy, PolicyDecision, ReferrerPolicy,
    RequestAuthorization, RequestContext, ResourceType, Site, StoragePartitionKey, UnixMillis, Url,
};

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
    pub trackers: TrackerList,
    /// Network rules from a filter list (EasyList/uBlock subset). Empty
    /// by default: no list is fetched or bundled.
    pub filters: FilterList,
    pub authorization_ttl_secs: u64,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            third_party_cookies: ThirdPartyCookiePolicy::BlockAll,
            block_trackers: true,
            block_mixed_content: true,
            referrer_policy: ReferrerPolicy::StrictOriginWhenCrossOrigin,
            trackers: TrackerList::bundled(),
            filters: FilterList::default(),
            authorization_ttl_secs: 30,
        }
    }
}

impl PrivacyConfig {
    /// Block more domains with their subdomains.
    #[must_use]
    pub fn with_tracker_domains(
        mut self,
        domains: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        for domain in domains {
            self.trackers.block(domain.as_ref());
        }
        self
    }

    /// Never block these domains with their subdomains as trackers.
    #[must_use]
    pub fn with_allowed_domains(
        mut self,
        domains: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        for domain in domains {
            self.trackers.allow(domain.as_ref());
        }
        self
    }

    /// Block requests that match this filter list. Unlike the tracker
    /// list, filter rules also match first-party requests.
    #[must_use]
    pub fn with_filters(mut self, filters: FilterList) -> Self {
        self.filters = filters;
        self
    }

    /// Parse filter list text (see [`FilterList::parse`]) and apply it.
    /// Callers that need the parse stats should parse first and use
    /// [`Self::with_filters`].
    #[must_use]
    pub fn with_filter_text(mut self, text: &str) -> Self {
        self.filters = FilterList::parse(text).0;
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

        let blocks_trackers = self.config.block_trackers && context.settings.blocks_trackers;
        if blocks_trackers && self.is_filtered(context) {
            return PolicyDecision::Block(BlockReason::Filter);
        }
        if blocks_trackers && self.is_tracker(context) {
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
        if !context.settings.cookies {
            CredentialMode::Omit
        } else if context.is_third_party {
            match self.config.third_party_cookies {
                ThirdPartyCookiePolicy::BlockAll => CredentialMode::Omit,
                ThirdPartyCookiePolicy::Allow => CredentialMode::Include,
            }
        } else {
            CredentialMode::SameOrigin
        }
    }

    /// A filter rule matches. Unlike tracker blocking, filter rules also
    /// apply to first-party requests (ad servers on the page's own domain
    /// are the point of the lists), but a top-level navigation is never
    /// filtered: the user typed that address.
    fn is_filtered(&self, context: &RequestContext) -> bool {
        if self.config.filters.is_empty() {
            return false;
        }
        let is_navigation = context.resource_type == ResourceType::Document
            && Site::from_url(&context.target).is_some_and(|site| site == context.top_level_site);
        if is_navigation {
            return false;
        }
        // `$domain=` is about the page that starts the request: its
        // actual host, from the initiator origin (the top-level site is
        // only its registrable domain).
        let page_host = Url::parse(&context.initiator.ascii_serialization())
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        self.config.filters.matches(
            &context.target,
            context.is_third_party,
            &page_host,
            context.resource_type,
        )
    }

    /// A tracker only follows people on the sites of others. Its own site keeps
    /// working, also when it mixes `http` and `https`.
    fn is_tracker(&self, context: &RequestContext) -> bool {
        let is_own_site = || {
            Site::from_url(&context.target)
                .is_some_and(|site| site.host() == context.top_level_site.host())
        };
        context.is_third_party && self.config.trackers.contains(&context.target) && !is_own_site()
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

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_core::{Origin, RequestId, RequestMethod, SiteSettings, Url};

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
            settings: SiteSettings::default(),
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
    fn filter_rules_also_block_first_party_but_not_navigations() {
        let engine = PrivacyEngine::new(
            PrivacyConfig::default().with_filter_text("||ads.app.example^\n||tracker.example^\n"),
        );
        // First-party ad server on the page's own domain: blocked.
        let decision = engine.evaluate(
            &ctx(
                "https://ads.app.example/banner.js",
                false,
                ResourceType::Script,
            ),
            UnixMillis(0),
        );
        assert!(matches!(
            decision,
            PolicyDecision::Block(BlockReason::Filter)
        ));
        // The tracker rule blocks third-party requests too.
        let decision = engine.evaluate(
            &ctx("https://tracker.example/p.js", true, ResourceType::Script),
            UnixMillis(0),
        );
        assert!(matches!(
            decision,
            PolicyDecision::Block(BlockReason::Filter)
        ));
        // A top-level navigation to the site itself is never filtered.
        let decision = engine.evaluate(
            &ctx("https://app.example/", false, ResourceType::Document),
            UnixMillis(0),
        );
        assert!(matches!(decision, PolicyDecision::Allow(_)));
    }

    #[test]
    fn filter_exceptions_and_site_opt_out() {
        let engine = PrivacyEngine::new(
            PrivacyConfig::default().with_filter_text("||ads.example^\n@@||ads.example/keep.js\n"),
        );
        let decision = engine.evaluate(
            &ctx("https://ads.example/keep.js", true, ResourceType::Script),
            UnixMillis(0),
        );
        assert!(matches!(decision, PolicyDecision::Allow(_)));
        // The site's own switch turns filter blocking off too.
        let mut context = ctx("https://ads.example/ad.js", true, ResourceType::Script);
        context.settings.blocks_trackers = false;
        let decision = engine.evaluate(&context, UnixMillis(0));
        assert!(matches!(decision, PolicyDecision::Allow(_)));
    }

    #[test]
    fn trackers_work_on_their_own_site() {
        let engine = PrivacyEngine::default();
        let mut context = ctx("https://www.hotjar.com/app.js", true, ResourceType::Script);
        let is_blocked = |context: &RequestContext| {
            let decision = engine.evaluate(context, UnixMillis(0));
            matches!(decision, PolicyDecision::Block(BlockReason::Tracker))
        };
        assert!(is_blocked(&context));
        // To the partitions, these are two sites.
        context.top_level_site = Site::parse("http://hotjar.com").unwrap();
        assert!(!is_blocked(&context));
        context.is_third_party = false;
        assert!(!is_blocked(&context));
    }

    #[test]
    fn the_user_decides_for_each_site() {
        let engine = PrivacyEngine::default();
        let mut context = ctx("https://www.hotjar.com/app.js", true, ResourceType::Script);
        context.settings.blocks_trackers = false;
        let PolicyDecision::Allow(allowed) = engine.evaluate(&context, UnixMillis(0)) else {
            panic!("the tracker is blocked");
        };
        // It still gets no cookies.
        assert_eq!(allowed.credentials, CredentialMode::Omit);
        // Security does not depend on the choice.
        context.target = Url::parse("http://www.hotjar.com/app.js").unwrap();
        let decision = engine.evaluate(&context, UnixMillis(0));
        assert_eq!(decision, PolicyDecision::Block(BlockReason::MixedContent));

        let mut context = ctx("https://app.example/api", false, ResourceType::Fetch);
        context.settings.cookies = false;
        let PolicyDecision::Allow(allowed) = engine.evaluate(&context, UnixMillis(0)) else {
            panic!("the request is blocked");
        };
        assert_eq!(allowed.credentials, CredentialMode::Omit);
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
