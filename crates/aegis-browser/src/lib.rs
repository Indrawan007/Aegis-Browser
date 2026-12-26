#![forbid(unsafe_code)]
//! Browser-side coordinator glue (M5 integration foundation).
//!
//! This crate wires the privacy policy decision point (`aegis-privacy`),
//! persistent storage (`aegis-storage`), and policy-enforcing network client
//! (`aegis-network`). It is intentionally small: it demonstrates the browser
//! ownership boundary (policy + cookies/storage) without moving DB access into
//! the network crate.

mod cors;

use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use aegis_core::{
    CredentialMode, Origin, PolicyDecision, RequestContext, RequestId, RequestMethod, ResourceType,
    Site, UnixMillis, Url,
};
use aegis_network::{
    CookieRequestMode, CookieStore, NetworkClient, NetworkError, NetworkRequest, NetworkResponse,
    RequestInterceptor,
};
use aegis_privacy::{PrivacyConfig, PrivacyEngine};
use aegis_storage::{CookieRequestContext, StorageError, StorageService};
use thiserror::Error;

const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Error)]
pub enum BrowserError {
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error("the settings of the site could not be read: {0}")]
    Settings(#[from] StorageError),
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
    #[error("blocked by the rules for other origins: {0}")]
    Cors(&'static str),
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
        mode: CookieRequestMode,
        now: UnixMillis,
    ) -> Option<String> {
        // Storage also finds out from the partition whether another site is involved.
        let context = CookieRequestContext {
            is_top_level_navigation: mode.is_top_level_navigation,
            is_safe_method: mode.is_safe_method,
            is_from_other_site: mode.is_from_other_site,
        };
        let storage = self.storage.lock().ok()?;
        storage
            .cookie_header_for_url(partition, url, mode.include_http_only, now, context)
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
    /// Client for top-level navigations and pages that are already local:
    /// private addresses allowed, as configured by the caller.
    network: NetworkClient,
    /// Client for page-initiated requests from non-local origins: private
    /// addresses are blocked at resolve time, so a public page cannot
    /// reach loopback or LAN services (Private Network Access).
    page_network: NetworkClient,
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
    /// Whether the trusted UI itself started this navigation (a typed or
    /// bookmarked address). Navigations a page leads to — links, script,
    /// forms — are not user-initiated in this sense, however they were
    /// triggered inside the page: the browser cannot tell a click from a
    /// script, so it does not trust the distinction. Trusted navigations
    /// may reach private addresses; page-initiated ones may not, unless
    /// the initiating origin is already local.
    pub is_user_initiated: bool,
    pub is_top_level_navigation: bool,
    /// Whether the request went through another site, or a navigation started there.
    pub is_from_other_site: bool,
    /// The most that may be attached. The policy can still attach less.
    pub credentials: CredentialMode,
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
            is_from_other_site: false,
            credentials: CredentialMode::Include,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Open an address that a page with the origin `source` leads to.
    ///
    /// The page is the initiator: this is not a navigation the trusted UI
    /// asked for, so private-network policy treats it like other
    /// page-initiated requests unless `source` is already local.
    #[must_use]
    pub fn document_from(top_level_site: Site, url: Url, source: &Origin) -> Self {
        Self {
            initiator: source.clone(),
            is_user_initiated: false,
            is_from_other_site: Site::from_url(&url) != Site::from_origin(source),
            ..Self::document_get(top_level_site, url)
        }
    }

    /// Send a form of a page with the origin `source`, and open the answer.
    #[must_use]
    pub fn document_post(
        top_level_site: Site,
        url: Url,
        source: &Origin,
        content_type: &str,
        body: Vec<u8>,
    ) -> Self {
        Self {
            method: RequestMethod::Post,
            headers: vec![
                ("origin".into(), source.ascii_serialization()),
                ("content-type".into(), content_type.into()),
            ],
            body,
            ..Self::document_from(top_level_site, url, source)
        }
    }
}

impl BrowserNetwork {
    pub fn new(
        privacy_config: PrivacyConfig,
        network_config: aegis_network::NetworkConfig,
        storage: Arc<Mutex<StorageService>>,
    ) -> Result<Self, NetworkError> {
        Self::new_inner(privacy_config, network_config, storage, None)
    }

    /// Like [`Self::new`], with a host hook that sees every request before
    /// transmission (see `aegis_network::RequestInterceptor`).
    ///
    /// Hidden from the stable surface: a host hook can replace network
    /// answers, so this is a test/embedder facility, not part of the
    /// browser's contract. It is deliberately not feature-gated —
    /// `scripts/check_deps.py` forbids a crate depending on itself, which
    /// is the usual way to switch such a feature on for integration tests.
    #[doc(hidden)]
    pub fn new_with_interceptor(
        privacy_config: PrivacyConfig,
        network_config: aegis_network::NetworkConfig,
        storage: Arc<Mutex<StorageService>>,
        interceptor: Option<Arc<dyn RequestInterceptor>>,
    ) -> Result<Self, NetworkError> {
        Self::new_inner(privacy_config, network_config, storage, interceptor)
    }

    fn new_inner(
        privacy_config: PrivacyConfig,
        network_config: aegis_network::NetworkConfig,
        storage: Arc<Mutex<StorageService>>,
        interceptor: Option<Arc<dyn RequestInterceptor>>,
    ) -> Result<Self, NetworkError> {
        // keep config as-is; caller controls trust/limits
        network_config.validate()?;
        let store = Arc::new(StorageCookieStore::new(storage.clone()));
        // Page-initiated traffic from non-local origins must never reach
        // private addresses, whatever the navigation client allows.
        let mut page_config = network_config.clone();
        page_config.allow_private_network = false;
        let page_network =
            NetworkClient::with_hooks(page_config, interceptor.clone(), Some(store.clone()))?;
        let network = NetworkClient::with_hooks(network_config, interceptor, Some(store))?;
        Ok(Self {
            privacy: PrivacyEngine::new(privacy_config),
            network,
            page_network,
            storage,
            next_request_id: AtomicU64::new(1),
        })
    }

    #[must_use]
    pub fn privacy(&self) -> &PrivacyEngine {
        &self.privacy
    }

    /// Forget cached responses for one site, in both clients. Deleting a
    /// site's stored data must also forget what the cache still remembers
    /// of it, or personalized responses outlive the deletion in memory.
    /// Responses in flight for the site at this moment are not stored
    /// when they land (see `aegis_network::NetworkClient::clear_cache_site`).
    pub fn clear_cache_site(&self, site: &Site) {
        self.network.clear_cache_site(site);
        self.page_network.clear_cache_site(site);
    }

    /// Forget every cached response, in both clients.
    pub fn clear_cache(&self) {
        self.network.clear_cache();
        self.page_network.clear_cache();
    }

    /// Send a request and follow its redirects.
    pub async fn fetch(
        &self,
        mut request: BrowserRequest,
    ) -> Result<NetworkResponse, BrowserError> {
        // Private-network trust is decided once, from the request as it
        // starts. Redirects rewrite `request.initiator` to model the new
        // first party, and that must not launder a page-initiated
        // navigation into a trusted one at the next hop: a public server
        // redirecting to a loopback address keeps the strict client.
        let allow_private_network = client_may_use_private_network(&request);
        let mut redirects = 0usize;
        loop {
            let response = self.send(&request, allow_private_network).await?;
            let Some(redirect) = response.redirect.clone() else {
                return Ok(response);
            };
            if redirect.https_downgrade {
                return Err(BrowserError::HttpsDowngrade(redirect.location.to_string()));
            }
            if redirects >= MAX_REDIRECTS {
                return Err(BrowserError::TooManyRedirects);
            }
            // Only follow safe/automatic redirects for GET/HEAD, and for forms. For
            // others, return redirect response.
            let is_form =
                request.is_top_level_navigation && matches!(request.method, RequestMethod::Post);
            if is_form && !matches!(response.status, 307 | 308) {
                request.method = RequestMethod::Get;
                request.body.clear();
                request.headers.retain(|(name, _)| {
                    !name.eq_ignore_ascii_case("origin")
                        && !name.eq_ignore_ascii_case("content-type")
                });
            } else if !is_form
                && !matches!(request.method, RequestMethod::Get | RequestMethod::Head)
            {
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
                // The next server cannot know who really sent the form.
                for (name, value) in &mut request.headers {
                    if name.eq_ignore_ascii_case("origin") {
                        *value = "null".into();
                    }
                }
            }
            request.is_from_other_site |=
                Site::from_url(&redirect.location) != Site::from_url(&request.url);
            // For top-level navigation, update top-level site/origin to the redirected destination.
            if request.is_top_level_navigation {
                if let Some(site) = Site::from_url(&redirect.location) {
                    request.top_level_site = site;
                }
                request.initiator = Origin::from_url(&redirect.location);
            }
            request.url = redirect.location;
            // Preserve method/body for 301/302/307/308 in our simple model only for GET/HEAD.
            // (Network layer doesn't auto-follow; we do controlled follow-up.)
        }
    }

    /// Ask the policy about one request and send it. Does not follow redirects.
    async fn send(
        &self,
        request: &BrowserRequest,
        allow_private_network: bool,
    ) -> Result<NetworkResponse, BrowserError> {
        let now = UnixMillis::now();
        let request_id = RequestId::new(self.next_request_id.fetch_add(1, Ordering::Relaxed));
        let target_site = Site::from_url(&request.url);
        let target_origin = Origin::from_url(&request.url);

        // Top-level navigations are modeled as first-party requests to the
        // destination site so cookie/credential policy applies to that site.
        let (top_level_site, initiator, is_third_party) = if request.is_top_level_navigation {
            let top = target_site.unwrap_or_else(|| request.top_level_site.clone());
            (top, target_origin.clone(), false)
        } else {
            let is_third_party = target_site.is_some_and(|site| site != request.top_level_site);
            (
                request.top_level_site.clone(),
                request.initiator.clone(),
                is_third_party,
            )
        };

        // Without them, the request could do what the user does not want.
        let settings = self
            .storage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .site_settings(&top_level_site)?;
        let context = RequestContext {
            request_id,
            top_level_site,
            initiator,
            target: request.url.clone(),
            resource_type: request.resource_type,
            is_third_party,
            method: request.method.clone(),
            is_user_initiated: request.is_user_initiated,
            settings,
        };
        let mut authorization = match self.privacy.evaluate(&context, now) {
            PolicyDecision::Allow(authorization) => authorization,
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
        // The request can ask for fewer credentials than the policy allows,
        // never for more.
        let is_without_credentials = match request.credentials {
            CredentialMode::Omit => true,
            CredentialMode::SameOrigin => target_origin != context.initiator,
            CredentialMode::Include => false,
        };
        if is_without_credentials {
            authorization.credentials = CredentialMode::Omit;
        }
        // Private Network Access: the caller decided whether this request
        // may reach private addresses, from the original request (see
        // `fetch` and `fetch_for_script`). It is not recomputed here from
        // fields that redirect handling rewrites, such as the initiator.
        let client = if allow_private_network {
            &self.network
        } else {
            &self.page_network
        };
        let response = client
            .execute(NetworkRequest {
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
                    is_from_other_site: request.is_from_other_site,
                    include_http_only: true,
                },
            })
            .await?;
        Ok(response)
    }
}

fn is_credential_header(name: &str) -> bool {
    ["authorization", "cookie", "proxy-authorization"]
        .iter()
        .any(|credential| name.eq_ignore_ascii_case(credential))
}

/// Whether a request may use the client that allows private addresses:
/// navigations the trusted UI started itself, and requests from origins
/// that are already local. This is the one formula both entry points
/// (`fetch` for navigations and `fetch_for_script` for script requests)
/// use, decided from the original request before any redirect is followed.
fn client_may_use_private_network(request: &BrowserRequest) -> bool {
    (request.is_top_level_navigation && request.is_user_initiated)
        || initiator_is_local(&request.initiator)
}

/// Whether the origin that starts a request is already on the local network:
/// `localhost` (and subdomains), `.local` names, or a non-global IP literal.
///
/// Opaque origins are never local: a sandboxed page gets the strict client.
fn initiator_is_local(origin: &Origin) -> bool {
    if origin.is_opaque() {
        return false;
    }
    let Ok(url) = Url::parse(&origin.ascii_serialization()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    host.parse::<IpAddr>()
        .is_ok_and(aegis_network::is_non_global_address)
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

    #[test]
    fn local_initiators_are_recognized() {
        for (input, expected) in [
            ("http://localhost:3000", true),
            ("http://app.localhost:8080", true),
            ("http://127.0.0.1:3000", true),
            ("http://[::1]:3000", true),
            ("http://192.168.1.10", true),
            ("http://printer.local", true),
            ("https://example.com", false),
            ("https://93.184.216.34", false),
            ("null", false),
        ] {
            let origin = Origin::parse(input).unwrap();
            assert_eq!(initiator_is_local(&origin), expected, "{input}");
        }
    }
}
