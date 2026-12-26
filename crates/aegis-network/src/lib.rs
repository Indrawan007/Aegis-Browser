#![forbid(unsafe_code)]
//! HTTP/HTTPS resource loading for the Aegis network process.
//!
//! The client is an enforcement point: every request must carry a
//! [`RequestAuthorization`] issued by the policy layer, and the client applies
//! header/referrer/credential policy before any bytes leave the process. It
//! never follows redirects automatically (especially HTTPS to HTTP downgrades),
//! validates TLS certificates through rustls, bounds response sizes and
//! timeouts, supports an optional RFC 8484 DNS-over-HTTPS resolver, and keeps
//! an in-memory cache isolated by partition and `Vary` headers. When
//! [`NetworkConfig::allow_private_network`] is false, non-global target
//! addresses are filtered out at resolve time (Private Network Access).
//!
//! See `docs/network-support.md` for the supported feature set and explicit
//! limitations.

mod cache;
mod config;
mod doh;
mod encoding;
mod error;
mod resolver;

pub use config::{DohConfig, NetworkConfig, TlsTrust};
pub use error::NetworkError;
pub use resolver::is_non_global_address;

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_core::{CredentialMode, RequestAuthorization, RequestId, RequestMethod, UnixMillis, Url};
use bytes::Bytes;
use http::header::{HeaderName, HeaderValue};
use http::{Method, Request, StatusCode, Uri, Version};
use http_body_util::{BodyExt, Full};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};
use tokio::time::timeout;

use crate::cache::{ResponseCache, header_values, request_bypasses_cache};
use crate::doh::DohResolver;
use crate::encoding::{ACCEPT_ENCODING, decode_body};
use crate::resolver::NetworkResolver;

/// HTTP protocol version used for a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HttpVersion {
    Http10,
    Http11,
    Http2,
    Other,
}

impl HttpVersion {
    fn from_hyper(version: Version) -> Self {
        match version {
            Version::HTTP_10 => Self::Http10,
            Version::HTTP_11 => Self::Http11,
            Version::HTTP_2 => Self::Http2,
            _ => Self::Other,
        }
    }
}

/// Cookie attachment context for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CookieRequestMode {
    pub is_top_level_navigation: bool,
    /// False for methods such as POST, which can change something.
    pub is_safe_method: bool,
    /// Whether another site started the request or passed it on.
    pub is_from_other_site: bool,
    pub include_http_only: bool,
}

impl Default for CookieRequestMode {
    fn default() -> Self {
        Self {
            is_top_level_navigation: false,
            is_safe_method: true,
            is_from_other_site: false,
            include_http_only: true,
        }
    }
}

/// A request handed to [`NetworkClient::execute`].
///
/// The authorization binds the request id, cache partition, and header policy.
/// `headers` should contain the request's semantic headers; the client strips or
/// rewrites them according to policy before sending.
#[derive(Clone, Debug)]
pub struct NetworkRequest {
    pub url: Url,
    pub method: RequestMethod,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub authorization: RequestAuthorization,
    pub cookie_mode: CookieRequestMode,
}

impl NetworkRequest {
    /// Create an empty-body GET request with the given authorization.
    #[must_use]
    pub fn get(url: Url, authorization: RequestAuthorization) -> Self {
        Self {
            url,
            method: RequestMethod::Get,
            headers: Vec::new(),
            body: Vec::new(),
            authorization,
            cookie_mode: CookieRequestMode::default(),
        }
    }
}

/// Redirect metadata for a 3xx response.
///
/// The client never follows redirects on its own. The browser/coordinator must
/// run policy evaluation again for `location` before issuing a new request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedirectInfo {
    pub status: u16,
    pub location: Url,
    /// `true` when the redirect would downgrade HTTPS to plaintext HTTP.
    /// Callers must not follow such a redirect silently.
    pub https_downgrade: bool,
    pub cross_origin: bool,
}

/// Complete response returned by [`NetworkClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkResponse {
    pub status: u16,
    /// As the server sent them, so `Content-Length` and `Content-Encoding`
    /// describe the body before it was decoded.
    pub headers: Vec<(String, String)>,
    /// Decoded, except for a redirect.
    pub body: Vec<u8>,
    pub url: Url,
    pub http_version: HttpVersion,
    pub from_cache: bool,
    pub intercepted: bool,
    pub redirect: Option<RedirectInfo>,
}

impl NetworkResponse {
    /// Decode the response body as UTF-8, replacing invalid sequences.
    #[must_use]
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Case-insensitive first header lookup.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Request passed to a host-side [`RequestInterceptor`].
///
/// Headers have already been sanitized against the authorization's policy.
#[derive(Clone, Debug)]
pub struct InterceptedRequest {
    pub url: Url,
    pub method: RequestMethod,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Response synthesized by an interceptor without touching the network.
#[derive(Clone, Debug)]
pub struct InterceptResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Outcome of request interception.
#[derive(Clone, Debug)]
pub enum InterceptAction {
    /// Continue to the network after applying any mutations to the request.
    Continue,
    /// Block the request with a reason recorded by the browser.
    Block(String),
    /// Return a local response without opening a connection.
    Respond(InterceptResponse),
}

/// Host hook invoked for every authorized request before transmission.
pub trait RequestInterceptor: Send + Sync {
    fn intercept(&self, request: &mut InterceptedRequest) -> InterceptAction;
}

/// Browser-owned cookie store hook.
///
/// The network process must not own persistent cookie storage directly; the
/// browser can provide this adapter backed by `aegis-storage`.
pub trait CookieStore: Send + Sync {
    fn cookie_header(
        &self,
        partition: &aegis_core::StoragePartitionKey,
        url: &Url,
        mode: CookieRequestMode,
        now: UnixMillis,
    ) -> Option<String>;

    fn store_response_cookies(
        &self,
        partition: &aegis_core::StoragePartitionKey,
        url: &Url,
        set_cookie_headers: &[String],
        now: UnixMillis,
    );
}

type NetworkHttpClient = Client<HttpsConnector<HttpConnector<NetworkResolver>>, Full<Bytes>>;

/// Policy-enforcing HTTP/HTTPS client.
pub struct NetworkClient {
    config: NetworkConfig,
    http: NetworkHttpClient,
    cache: Mutex<ResponseCache>,
    interceptor: Option<Arc<dyn RequestInterceptor>>,
    cookie_store: Option<Arc<dyn CookieStore>>,
}

impl NetworkClient {
    /// Build a client from configuration. Performs no network activity.
    pub fn new(config: NetworkConfig) -> Result<Self, NetworkError> {
        Self::with_hooks(config, None, None)
    }

    /// Build a client with an optional request interceptor.
    pub fn with_interceptor(
        config: NetworkConfig,
        interceptor: Option<Arc<dyn RequestInterceptor>>,
    ) -> Result<Self, NetworkError> {
        Self::with_hooks(config, interceptor, None)
    }

    /// Build a client with interceptor and cookie store hooks.
    pub fn with_hooks(
        config: NetworkConfig,
        interceptor: Option<Arc<dyn RequestInterceptor>>,
        cookie_store: Option<Arc<dyn CookieStore>>,
    ) -> Result<Self, NetworkError> {
        config.validate()?;
        let tls = build_tls_config(&config.tls_trust)?;
        let resolver = match &config.doh {
            Some(doh) => NetworkResolver::doh(
                DohResolver::build(doh, tls.clone())?,
                config.allow_private_network,
            ),
            None => NetworkResolver::system(config.allow_private_network),
        };
        let mut http_connector = HttpConnector::new_with_resolver(resolver);
        http_connector.enforce_http(false);
        http_connector.set_connect_timeout(Some(config.connect_timeout));
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .wrap_connector(http_connector);
        let http = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .build(connector);
        let cache = ResponseCache::new(config.max_cache_entries, config.max_cache_entry_bytes);
        Ok(Self {
            config,
            http,
            cache: Mutex::new(cache),
            interceptor,
            cookie_store,
        })
    }

    /// Active configuration.
    #[must_use]
    pub const fn config(&self) -> &NetworkConfig {
        &self.config
    }

    /// Execute one authorized request.
    ///
    /// Redirects are reported in [`NetworkResponse::redirect`] and are never
    /// followed here. Response bodies are capped by
    /// [`NetworkConfig::max_body_bytes`], before and after they are decoded.
    pub async fn execute(&self, request: NetworkRequest) -> Result<NetworkResponse, NetworkError> {
        validate_authorization(&request.authorization, request.url.scheme())?;
        let mut url = request.url.clone();
        url.set_fragment(None);
        if !url.username().is_empty() || url.password().is_some() {
            return Err(NetworkError::InvalidUrl(
                "URLs with embedded credentials are not allowed".into(),
            ));
        }
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(NetworkError::UnsupportedScheme(url.scheme().to_owned()));
        }
        if url.host_str().is_none() {
            return Err(NetworkError::InvalidUrl("URL is missing a host".into()));
        }

        let mut headers = sanitize_headers(
            &request.headers,
            &request.authorization,
            &url,
            self.config.user_agent.as_deref(),
        )?;
        if let Some(cookie_store) = &self.cookie_store {
            let cookie_removed = request
                .authorization
                .header_policy
                .remove_headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case("cookie"));
            let should_attach = !cookie_removed
                && !matches!(request.authorization.credentials, CredentialMode::Omit);
            if should_attach {
                if let Some(cookie) = cookie_store.cookie_header(
                    &request.authorization.partition,
                    &url,
                    request.cookie_mode,
                    UnixMillis::now(),
                ) {
                    if !cookie.is_empty() {
                        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("cookie"));
                        headers.push(("cookie".to_owned(), cookie));
                    }
                }
            }
        }

        if let Some(interceptor) = &self.interceptor {
            let mut intercepted = InterceptedRequest {
                url: url.clone(),
                method: request.method.clone(),
                headers: headers.clone(),
                body: request.body.clone(),
            };
            match interceptor.intercept(&mut intercepted) {
                InterceptAction::Continue => {
                    // Re-run policy enforcement on mutated headers so an
                    // interceptor cannot reintroduce stripped credentials.
                    headers = sanitize_headers(
                        &intercepted.headers,
                        &request.authorization,
                        &intercepted.url,
                        self.config.user_agent.as_deref(),
                    )?;
                    url = intercepted.url;
                    url.set_fragment(None);
                    if url.scheme() != "http" && url.scheme() != "https" {
                        return Err(NetworkError::UnsupportedScheme(url.scheme().to_owned()));
                    }
                    return self
                        .execute_allowed(
                            url,
                            intercepted.method,
                            headers,
                            intercepted.body,
                            &request.authorization,
                        )
                        .await;
                }
                InterceptAction::Block(reason) => return Err(NetworkError::Intercepted(reason)),
                InterceptAction::Respond(response) => {
                    return self.local_response(url, response);
                }
            }
        }

        self.execute_allowed(
            url,
            request.method,
            headers,
            request.body,
            &request.authorization,
        )
        .await
    }

    async fn execute_allowed(
        &self,
        url: Url,
        method: RequestMethod,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        authorization: &RequestAuthorization,
    ) -> Result<NetworkResponse, NetworkError> {
        // IP literals bypass the resolver (the connector connects directly),
        // so enforce the private-network filter for them here as well.
        if !self.config.allow_private_network
            && let Some(ip) = url.host_str().and_then(|host| {
                host.trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<IpAddr>()
                    .ok()
            })
            && is_non_global_address(ip)
        {
            return Err(NetworkError::Connect(
                "private network access blocked: target is a non-public IP address".into(),
            ));
        }
        let method_is_get = method == RequestMethod::Get;
        // Snapshot the cache's clear generations before the request goes
        // out. If the site (or partition, or everything) is cleared while
        // this request is in flight, the response must not be stored when
        // it lands: the clear already meant to forget it.
        let mut generation = None;
        if method_is_get && self.config.cache_enabled && !request_bypasses_cache(&headers) {
            let partition = &authorization.cache_key;
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            generation = Some(cache.generation(partition, url.as_str()));
            if let Some(response) = cache.lookup(partition, url.as_str(), &headers) {
                return Ok(response);
            }
        }

        let method = to_http_method(&method)?;
        let uri = url
            .as_str()
            .parse::<Uri>()
            .map_err(|error| NetworkError::InvalidUrl(format!("invalid request URI: {error}")))?;
        let mut builder = Request::builder().method(method).uri(uri);
        for (name, value) in &headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                NetworkError::InvalidHeader {
                    name: name.clone(),
                    reason: error.to_string(),
                }
            })?;
            let header_value =
                HeaderValue::from_str(value).map_err(|error| NetworkError::InvalidHeader {
                    name: name.clone(),
                    reason: error.to_string(),
                })?;
            builder = builder.header(header_name, header_value);
        }
        let request = builder
            .body(Full::new(Bytes::from(body)))
            .map_err(|error| NetworkError::InvalidHeader {
                name: "<request>".into(),
                reason: error.to_string(),
            })?;

        let response = timeout(self.config.response_timeout, self.http.request(request))
            .await
            .map_err(|_| NetworkError::Timeout { phase: "response" })?
            .map_err(|error| classify_request_error(&error))?;

        let status = response.status();
        let version = HttpVersion::from_hyper(response.version());
        let mut response_headers = Vec::new();
        for (name, value) in response.headers() {
            if response_headers.len() >= self.config.max_response_headers {
                return Err(NetworkError::Response(format!(
                    "response contains more than {} headers",
                    self.config.max_response_headers
                )));
            }
            let value = value.to_str().map_err(|_| {
                NetworkError::Response(format!("response header `{name}` is not valid UTF-8"))
            })?;
            response_headers.push((name.as_str().to_owned(), value.to_owned()));
        }

        let mut body = self.read_body(response.into_body()).await?;
        let redirect = build_redirect_info(url.as_str(), status, &response_headers)?;
        // Nobody reads the body of a redirect, so it cannot make one fail.
        if redirect.is_none() {
            let encodings = header_values(&response_headers, "content-encoding");
            body = decode_body(body, &encodings, self.config.max_body_bytes)?;
        }

        let response = NetworkResponse {
            status: status.as_u16(),
            headers: response_headers,
            body,
            url: url.clone(),
            http_version: version,
            from_cache: false,
            intercepted: false,
            redirect,
        };

        if let Some(cookie_store) = &self.cookie_store {
            let cookie_removed =
                authorization.header_policy.remove_headers.iter().any(|h| {
                    h.eq_ignore_ascii_case("cookie") || h.eq_ignore_ascii_case("set-cookie")
                });
            let should_store =
                !cookie_removed && !matches!(authorization.credentials, CredentialMode::Omit);
            if should_store {
                let set_cookie_headers: Vec<String> = response
                    .headers
                    .iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
                    .map(|(_, value)| value.clone())
                    .collect();
                if !set_cookie_headers.is_empty() {
                    cookie_store.store_response_cookies(
                        &authorization.partition,
                        &response.url,
                        &set_cookie_headers,
                        UnixMillis::now(),
                    );
                }
            }
        }

        if method_is_get
            && self.config.cache_enabled
            && response.redirect.is_none()
            && !request_bypasses_cache(&headers)
        {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            let still_current = generation
                .as_ref()
                .is_some_and(|generation| cache.is_current(generation, &authorization.cache_key));
            if still_current {
                cache.store(
                    &authorization.cache_key,
                    url.as_str(),
                    &headers,
                    response.status,
                    response.http_version,
                    &response.headers,
                    &response.body,
                );
            }
        }
        Ok(response)
    }

    fn local_response(
        &self,
        url: Url,
        response: InterceptResponse,
    ) -> Result<NetworkResponse, NetworkError> {
        if response.body.len() > self.config.max_body_bytes {
            return Err(NetworkError::BodyTooLarge {
                max: self.config.max_body_bytes,
            });
        }
        if response.headers.len() > self.config.max_response_headers {
            return Err(NetworkError::Response(format!(
                "response contains more than {} headers",
                self.config.max_response_headers
            )));
        }
        let status = StatusCode::from_u16(response.status)
            .map_err(|error| NetworkError::Response(format!("invalid status code: {error}")))?;
        let mut headers = Vec::with_capacity(response.headers.len());
        for (name, value) in response.headers {
            let parsed_name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                NetworkError::InvalidHeader {
                    name: name.clone(),
                    reason: error.to_string(),
                }
            })?;
            HeaderValue::from_str(&value).map_err(|error| NetworkError::InvalidHeader {
                name: name.clone(),
                reason: error.to_string(),
            })?;
            headers.push((parsed_name.as_str().to_owned(), value));
        }
        let redirect = build_redirect_info(url.as_str(), status, &headers)?;
        Ok(NetworkResponse {
            status: status.as_u16(),
            headers,
            body: response.body,
            url,
            http_version: HttpVersion::Http11,
            from_cache: false,
            intercepted: true,
            redirect,
        })
    }

    async fn read_body(&self, mut body: hyper::body::Incoming) -> Result<Vec<u8>, NetworkError> {
        let mut output = Vec::new();
        loop {
            let frame = timeout(self.config.body_timeout, body.frame())
                .await
                .map_err(|_| NetworkError::Timeout { phase: "body" })?;
            let Some(frame) = frame else {
                break;
            };
            let frame = frame.map_err(|error| classify_body_error(&error))?;
            if let Ok(data) = frame.into_data() {
                if output.len().saturating_add(data.len()) > self.config.max_body_bytes {
                    return Err(NetworkError::BodyTooLarge {
                        max: self.config.max_body_bytes,
                    });
                }
                output.extend_from_slice(&data);
            }
        }
        Ok(output)
    }

    /// Remove all cached responses (for example on "clear browsing data").
    pub fn clear_cache(&self) {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Remove cached responses for one storage/cache partition.
    pub fn clear_cache_partition(&self, partition: &aegis_core::CachePartitionKey) {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_partition(partition);
    }

    /// Remove cached responses involving one site in any role: as the
    /// top-level site of a partition, as the initiating origin of
    /// third-party responses cached under another site's partition, or
    /// as the site of the cached response's target URL.
    ///
    /// A response that is still in flight for the site when this runs is
    /// not stored when it arrives, so it cannot resurrect the entry the
    /// clear just removed. Requests that start afterwards may cache
    /// again, as with any later visit to the site.
    pub fn clear_cache_site(&self, site: &aegis_core::Site) {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_site(site);
    }
}

fn build_tls_config(trust: &TlsTrust) -> Result<ClientConfig, NetworkError> {
    let mut roots = RootCertStore::empty();
    match trust {
        TlsTrust::System => {
            let loaded = rustls_native_certs::load_native_certs();
            for cert in loaded.certs {
                let _ = roots.add(cert);
            }
            if roots.is_empty() {
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            }
        }
        TlsTrust::Bundled => {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        TlsTrust::Custom(certificates) => {
            for der in certificates {
                roots
                    .add(CertificateDer::from(der.clone()))
                    .map_err(|error| {
                        NetworkError::InvalidConfig(format!("invalid custom trust anchor: {error}"))
                    })?;
            }
        }
    }
    if roots.is_empty() {
        return Err(NetworkError::InvalidConfig(
            "no TLS trust anchors configured".into(),
        ));
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| NetworkError::InvalidConfig(error.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth()
        .pipe(Ok)
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn validate_authorization(
    authorization: &RequestAuthorization,
    scheme: &str,
) -> Result<(), NetworkError> {
    if !authorization.is_valid_at(UnixMillis::now()) {
        return Err(NetworkError::AuthorizationExpired);
    }
    if scheme != "http" && scheme != "https" {
        return Err(NetworkError::UnsupportedScheme(scheme.to_owned()));
    }
    let _ = authorization.request_id;
    let _ = RequestId::new(0);
    Ok(())
}

/// Validate authorization/request identity and apply header policy.
fn sanitize_headers(
    headers: &[(String, String)],
    authorization: &RequestAuthorization,
    target: &Url,
    user_agent: Option<&str>,
) -> Result<Vec<(String, String)>, NetworkError> {
    // Validate names and values first. Reject line breaks explicitly so
    // malformed input cannot smuggle header boundaries.
    for (name, value) in headers {
        if name.is_empty() || name.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(NetworkError::InvalidHeader {
                name: name.clone(),
                reason: "invalid header name".into(),
            });
        }
        if value.bytes().any(|byte| byte == b'\r' || byte == b'\n') {
            return Err(NetworkError::InvalidHeader {
                name: name.clone(),
                reason: "header value contains a line break".into(),
            });
        }
        HeaderName::from_bytes(name.as_bytes()).map_err(|error| NetworkError::InvalidHeader {
            name: name.clone(),
            reason: error.to_string(),
        })?;
        HeaderValue::from_str(value).map_err(|error| NetworkError::InvalidHeader {
            name: name.clone(),
            reason: error.to_string(),
        })?;
    }

    let credentials = stricter_credentials(
        authorization.credentials,
        authorization.header_policy.credentials,
    );
    let remove_headers = &authorization.header_policy.remove_headers;
    let same_origin = target_origin(target)
        .zip(url_origin_from_partition_origin(
            &authorization.partition.origin,
        ))
        .is_some_and(|(target, origin)| target == origin);
    let referrer_policy = authorization.header_policy.referrer;

    let mut output = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "connection"
                | "proxy-connection"
                | "keep-alive"
                | "transfer-encoding"
                | "upgrade"
                | "te"
                | "trailer"
                | "content-length"
                | "host"
        ) {
            continue;
        }
        if lower == "user-agent" && user_agent.is_some() {
            continue;
        }
        // Decided below.
        if lower == "accept-encoding" {
            continue;
        }
        if remove_headers
            .iter()
            .any(|removed| removed.eq_ignore_ascii_case(&lower))
        {
            continue;
        }
        let credential_header = matches!(
            lower.as_str(),
            "cookie" | "authorization" | "proxy-authorization"
        );
        if credential_header {
            let allowed = match credentials {
                CredentialMode::Omit => false,
                CredentialMode::SameOrigin => same_origin,
                CredentialMode::Include => true,
            };
            if !allowed || lower == "proxy-authorization" {
                continue;
            }
        }
        if lower == "referer" {
            match transform_referrer(value, referrer_policy, target) {
                Some(rewritten) => {
                    if rewritten != *value {
                        output.push((name.clone(), rewritten));
                    } else {
                        output.push((name.clone(), value.clone()));
                    }
                }
                None => continue,
            }
        } else {
            output.push((name.clone(), value.clone()));
        }
    }

    if let Some(agent) = user_agent {
        if !output
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
        {
            output.push(("user-agent".into(), agent.to_owned()));
        }
    }
    // If user_agent is None, ensure no existing User-Agent survives.
    if user_agent.is_none() {
        output.retain(|(name, _)| !name.eq_ignore_ascii_case("user-agent"));
    }
    // A part of a compressed body cannot be decoded.
    let is_partial = output
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("range"));
    let encodings = if is_partial {
        "identity"
    } else {
        ACCEPT_ENCODING
    };
    output.push(("accept-encoding".into(), encodings.into()));
    Ok(output)
}

fn stricter_credentials(a: CredentialMode, b: CredentialMode) -> CredentialMode {
    fn rank(mode: CredentialMode) -> u8 {
        match mode {
            CredentialMode::Omit => 0,
            CredentialMode::SameOrigin => 1,
            CredentialMode::Include => 2,
        }
    }
    if rank(a) <= rank(b) { a } else { b }
}

fn transform_referrer(
    value: &str,
    policy: aegis_core::ReferrerPolicy,
    target: &Url,
) -> Option<String> {
    match policy {
        aegis_core::ReferrerPolicy::NoReferrer => None,
        aegis_core::ReferrerPolicy::Origin => Url::parse(value)
            .ok()
            .map(|url| url.origin().ascii_serialization()),
        aegis_core::ReferrerPolicy::SameOrigin => {
            let referrer = Url::parse(value).ok()?;
            if referrer.origin() == target.origin() {
                Some(value.to_owned())
            } else {
                None
            }
        }
        aegis_core::ReferrerPolicy::StrictOriginWhenCrossOrigin => {
            let referrer = Url::parse(value).ok()?;
            if referrer.origin() == target.origin() {
                Some(value.to_owned())
            } else {
                Some(referrer.origin().ascii_serialization())
            }
        }
    }
}

fn target_origin(target: &Url) -> Option<String> {
    if !matches!(target.scheme(), "http" | "https") {
        return None;
    }
    Some(format!("{}://{}", target.scheme(), target.host_str()?))
}

fn url_origin_from_partition_origin(origin: &aegis_core::Origin) -> Option<String> {
    // `Origin` does not expose its URL directly; compare via its Display form.
    let text = origin.to_string();
    if text == "null" {
        return None;
    }
    let url = Url::parse(&text).ok()?;
    target_origin(&url)
}

fn to_http_method(method: &RequestMethod) -> Result<Method, NetworkError> {
    match method {
        RequestMethod::Get => Ok(Method::GET),
        RequestMethod::Head => Ok(Method::HEAD),
        RequestMethod::Post => Ok(Method::POST),
        RequestMethod::Put => Ok(Method::PUT),
        RequestMethod::Delete => Ok(Method::DELETE),
        RequestMethod::Options => Ok(Method::OPTIONS),
        RequestMethod::Patch => Ok(Method::PATCH),
        RequestMethod::Other(raw) => {
            let method = Method::from_bytes(raw.as_bytes())
                .map_err(|_| NetworkError::InvalidMethod(raw.clone()))?;
            if matches!(method, Method::CONNECT | Method::TRACE) {
                return Err(NetworkError::InvalidMethod(raw.clone()));
            }
            Ok(method)
        }
    }
}

fn build_redirect_info(
    request_url: &str,
    status: StatusCode,
    headers: &[(String, String)],
) -> Result<Option<RedirectInfo>, NetworkError> {
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Ok(None);
    }
    let Some(location) = header_values(headers, "location")
        .split(',')
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let base = Url::parse(request_url)
        .map_err(|error| NetworkError::InvalidRedirect(format!("invalid base URL: {error}")))?;
    let location = base
        .join(&location)
        .map_err(|error| NetworkError::InvalidRedirect(format!("invalid Location URL: {error}")))?;
    if location.scheme() != "http" && location.scheme() != "https" {
        return Err(NetworkError::InvalidRedirect(format!(
            "redirect to unsupported scheme `{}`",
            location.scheme()
        )));
    }
    let https_downgrade = base.scheme() == "https" && location.scheme() == "http";
    let cross_origin = base.origin() != location.origin();
    Ok(Some(RedirectInfo {
        status: status.as_u16(),
        location,
        https_downgrade,
        cross_origin,
    }))
}

fn classify_request_error(error: &hyper_util::client::legacy::Error) -> NetworkError {
    let mut messages = vec![error.to_string()];
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    while let Some(current) = source {
        messages.push(current.to_string());
        source = current.source();
    }
    let combined = messages.join(": ").to_ascii_lowercase();
    if combined.contains("certificate")
        || combined.contains("unknownissuer")
        || combined.contains("invalid peer")
        || combined.contains("handshake")
        || combined.contains("tls")
    {
        NetworkError::TlsValidation(messages.join(": "))
    } else if combined.contains("dns")
        || combined.contains("lookup")
        || combined.contains("resolve")
        || combined.contains("name or service")
    {
        NetworkError::Dns(messages.join(": "))
    } else {
        NetworkError::Connect(messages.join(": "))
    }
}

fn classify_body_error(error: &hyper::Error) -> NetworkError {
    let text = error.to_string();
    let combined = text.to_ascii_lowercase();
    if combined.contains("timed out") || combined.contains("timeout") {
        NetworkError::Timeout { phase: "body" }
    } else {
        NetworkError::Response(format!("failed to read response body: {text}"))
    }
}
