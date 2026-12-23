#![forbid(unsafe_code)]
//! Browser-side coordinator glue (M5 integration foundation).
//!
//! This crate wires the privacy policy decision point (`aegis-privacy`),
//! persistent storage (`aegis-storage`), and policy-enforcing network client
//! (`aegis-network`). It is intentionally small: it demonstrates the browser
//! ownership boundary (policy + cookies/storage) without moving DB access into
//! the network crate.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aegis_core::{
    Origin, PolicyDecision, RequestContext, RequestId, RequestMethod, ResourceType, Site,
    UnixMillis, Url,
};
use aegis_network::{
    CookieRequestMode, CookieStore, NetworkClient, NetworkError, NetworkRequest, NetworkResponse,
};
use aegis_privacy::{PrivacyConfig, PrivacyEngine};
use aegis_storage::{CookieRequestContext, StorageService};
use thiserror::Error;

const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Error)]
pub enum BrowserError {
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error("request blocked by privacy policy: {0:?}")]
    Blocked(aegis_core::BlockReason),
    #[error("invalid request URL: {0}")]
    InvalidUrl(String),
    #[error("too many redirects")]
    TooManyRedirects,
    #[error("redirect missing location")]
    RedirectMissingLocation,
    #[error("https downgrade redirect blocked: {0}")]
    HttpsDowngrade(String),
}

pub struct StorageCookieStore {
    storage: Arc<Mutex<StorageService>>,
}

impl StorageCookieStore {
    #[must_use]
    pub fn new(storage: Arc<Mutex<StorageService>>) -> Self {
        Self { storage }
    }
}

impl CookieStore for StorageCookieStore {
    fn cookie_header(
        &self,
        partition: &aegis_core::StoragePartitionKey,
        url: &Url,
        is_top_level_navigation: bool,
        is_safe_method: bool,
        include_http_only: bool,
        now: UnixMillis,
    ) -> Option<String> {
        // SameSite is evaluated by storage using both partition (cross-site?) and
        // this request context. For first-party requests the result is always allow.
        let context = if is_top_level_navigation {
            CookieRequestContext {
                is_top_level_navigation: true,
                is_safe_method,
            }
        } else {
            CookieRequestContext::cross_site_subresource()
        };
        let storage = self.storage.lock().ok()?;
        storage
            .cookie_header_for_url(partition, url, include_http_only, now, context)
            .ok()
            .flatten()
    }

    fn store_response_cookies(
        &self,
        partition: &aegis_core::StoragePartitionKey,
        url: &Url,
        set_cookie_headers: &[String],
        now: UnixMillis,
    ) {
        if let Ok(storage) = self.storage.lock() {
            let _ = storage.apply_set_cookie_headers(partition, url, set_cookie_headers, now);
        }
    }
}

/// Minimal browser-side network coordinator.
pub struct BrowserNetwork {
    privacy: PrivacyEngine,
    network: NetworkClient,
    storage: Arc<Mutex<StorageService>>,
    next_request_id: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct BrowserRequest {
    pub top_level_site: Site,
    pub initiator: Origin,
    pub url: Url,
    pub method: RequestMethod,
    pub resource_type: ResourceType,
    pub is_user_initiated: bool,
    pub is_top_level_navigation: bool,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl BrowserRequest {
    #[must_use]
    pub fn document_get(top_level_site: Site, url: Url) -> Self {
        let initiator = Origin::parse(&url.origin().ascii_serialization())
            .unwrap_or_else(|_| Origin::parse("null").expect("null origin"));
        Self {
            top_level_site,
            initiator,
            url,
            method: RequestMethod::Get,
            resource_type: ResourceType::Document,
            is_user_initiated: true,
            is_top_level_navigation: true,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

impl BrowserNetwork {
    pub fn new(
        privacy_config: PrivacyConfig,
        network_config: aegis_network::NetworkConfig,
        storage: Arc<Mutex<StorageService>>,
    ) -> Result<Self, NetworkError> {
        // keep config as-is; caller controls trust/limits
        network_config.validate()?;
        let store = Arc::new(StorageCookieStore::new(storage.clone()));
        let network = NetworkClient::with_hooks(network_config, None, Some(store))?;
        Ok(Self {
            privacy: PrivacyEngine::new(privacy_config),
            network,
            storage,
            next_request_id: AtomicU64::new(1),
        })
    }

    #[must_use]
    pub fn privacy(&self) -> &PrivacyEngine {
        &self.privacy
    }

    pub async fn fetch(
        &self,
        mut request: BrowserRequest,
    ) -> Result<NetworkResponse, BrowserError> {
        let mut redirects = 0usize;
        loop {
            let now = UnixMillis::now();
            let request_id = RequestId::new(self.next_request_id.fetch_add(1, Ordering::Relaxed));
            let target_site = Site::from_url(&request.url);

            // Top-level navigations are modeled as first-party requests to the
            // destination site so cookie/credential policy applies to that site.
            let (effective_top_level, effective_initiator, is_third_party) =
                if request.is_top_level_navigation {
                    let top = target_site
                        .clone()
                        .unwrap_or_else(|| request.top_level_site.clone());
                    let origin_str = request.url.origin().ascii_serialization();
                    let initiator =
                        Origin::parse(&origin_str).unwrap_or_else(|_| request.initiator.clone());
                    (top, initiator, false)
                } else {
                    let is_third_party = target_site
                        .as_ref()
                        .is_some_and(|site| site != &request.top_level_site);
                    (
                        request.top_level_site.clone(),
                        request.initiator.clone(),
                        is_third_party,
                    )
                };

            let context = RequestContext {
                request_id,
                top_level_site: effective_top_level.clone(),
                initiator: effective_initiator.clone(),
                target: request.url.clone(),
                resource_type: request.resource_type,
                is_third_party,
                method: request.method.clone(),
                is_user_initiated: request.is_user_initiated,
            };
            let response = match self.privacy.evaluate(&context, now) {
                PolicyDecision::Allow(authorization) => {
                    let network_request = NetworkRequest {
                        url: request.url.clone(),
                        method: request.method.clone(),
                        headers: request.headers.clone(),
                        body: request.body.clone(),
                        authorization,
                        cookie_mode: CookieRequestMode {
                            is_top_level_navigation: request.is_top_level_navigation,
                            is_safe_method: matches!(
                                request.method,
                                RequestMethod::Get | RequestMethod::Head
                            ),
                            include_http_only: true,
                        },
                    };
                    self.network
                        .execute(network_request)
                        .await
                        .map_err(BrowserError::from)?
                }
                PolicyDecision::Block(reason) => {
                    if let Ok(storage) = self.storage.lock() {
                        let _ = storage.record_privacy_event(
                            now,
                            "request_blocked",
                            Some(&context.top_level_site),
                            Some(&context.initiator),
                            &format!("{reason:?} {}", redacted_target(&context.target)),
                        );
                    }
                    return Err(BrowserError::Blocked(reason));
                }
                PolicyDecision::Modify(_) => {
                    return Err(BrowserError::Blocked(aegis_core::BlockReason::Policy));
                }
            };

            let Some(redirect) = response.redirect.clone() else {
                return Ok(response);
            };
            if redirect.https_downgrade {
                return Err(BrowserError::HttpsDowngrade(redirect.location.to_string()));
            }
            if redirects >= MAX_REDIRECTS {
                return Err(BrowserError::TooManyRedirects);
            }
            // Only follow safe/automatic redirects for GET/HEAD. For others, return redirect response.
            if !matches!(request.method, RequestMethod::Get | RequestMethod::Head) {
                return Ok(response);
            }
            redirects += 1;
            // Caller-supplied credentials belong to the origin they were
            // issued for. The per-hop policy cannot catch this for top-level
            // navigations because each hop becomes its own first party.
            if redirect.cross_origin {
                request
                    .headers
                    .retain(|(name, _)| !is_credential_header(name));
            }
            // For top-level navigation, update top-level site/origin to the redirected destination.
            if request.is_top_level_navigation {
                if let Some(site) = Site::from_url(&redirect.location) {
                    request.top_level_site = site;
                }
                let origin_str = redirect.location.origin().ascii_serialization();
                if let Ok(origin) = Origin::parse(&origin_str) {
                    request.initiator = origin;
                }
            } else {
                // Keep effective context aligned for subresource redirects.
                request.top_level_site = effective_top_level;
                request.initiator = effective_initiator;
            }
            request.url = redirect.location;
            // Preserve method/body for 301/302/307/308 in our simple model only for GET/HEAD.
            // (Network layer doesn't auto-follow; we do controlled follow-up.)
            continue;
        }
    }
}

fn is_credential_header(name: &str) -> bool {
    ["authorization", "cookie", "proxy-authorization"]
        .iter()
        .any(|credential| name.eq_ignore_ascii_case(credential))
}

/// Reduce a blocked URL to what may be persisted in the privacy event log.
///
/// Userinfo, path, query, and fragment can all carry identifiers or tokens, so
/// only the origin is kept (or the scheme alone for URLs without a host origin).
fn redacted_target(url: &Url) -> String {
    let origin = url.origin();
    if origin.is_tuple() {
        origin.ascii_serialization()
    } else {
        format!("{}:", url.scheme())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacted_target_keeps_only_origin_or_scheme() {
        for (input, expected) in [
            (
                "https://user:pass@t.example:8443/p?q=1#f",
                "https://t.example:8443",
            ),
            ("http://t.example/p", "http://t.example"),
            ("file:///home/user/private.txt", "file:"),
            ("data:text/plain,private", "data:"),
        ] {
            assert_eq!(redacted_target(&Url::parse(input).unwrap()), expected);
        }
    }
}
