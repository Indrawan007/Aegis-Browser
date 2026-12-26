use std::convert::Infallible;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use aegis_core::{
    CachePartitionKey, CredentialMode, HeaderPolicy, Origin, ReferrerPolicy, RequestAuthorization,
    RequestId, Site, StoragePartitionKey, UnixMillis, Url,
};
use aegis_network::{
    CookieRequestMode, CookieStore, DohConfig, HttpVersion, InterceptAction, InterceptResponse,
    InterceptedRequest, NetworkClient, NetworkConfig, NetworkError, NetworkRequest,
    RequestInterceptor, TlsTrust,
};
use bytes::Bytes;
use flate2::Compression;
use flate2::read::GzEncoder;
use http_body_util::Full;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

const CERT_DER: &[u8] = include_bytes!("fixtures/cert.der");
const KEY_DER: &[u8] = include_bytes!("fixtures/key.der");
const CA_DER: &[u8] = include_bytes!("fixtures/ca.der");

fn site(url: &str) -> Site {
    Site::parse(url).expect("site")
}

fn origin(url: &str) -> Origin {
    Origin::parse(url).expect("origin")
}

fn auth_for(
    request_id: u64,
    top_level: &str,
    initiator: &str,
    referrer: ReferrerPolicy,
    credentials: CredentialMode,
) -> RequestAuthorization {
    let top = site(top_level);
    let init = origin(initiator);
    RequestAuthorization {
        request_id: RequestId::new(request_id),
        partition: StoragePartitionKey::new(top.clone(), init.clone()),
        header_policy: HeaderPolicy {
            referrer,
            credentials,
            remove_headers: Vec::new(),
        },
        credentials,
        cache_key: CachePartitionKey::new(top, init),
        expires_at: UnixMillis::now().saturating_add_secs(60),
    }
}

fn auth_expired(request_id: u64) -> RequestAuthorization {
    let top = site("https://example.test");
    let init = origin("https://example.test");
    RequestAuthorization {
        request_id: RequestId::new(request_id),
        partition: StoragePartitionKey::new(top.clone(), init.clone()),
        header_policy: HeaderPolicy::default(),
        credentials: CredentialMode::SameOrigin,
        cache_key: CachePartitionKey::new(top, init),
        expires_at: UnixMillis(1),
    }
}

fn tls_server_config(alpn_h2: bool) -> Arc<rustls::ServerConfig> {
    let certs = vec![
        CertificateDer::from(CERT_DER.to_vec()),
        CertificateDer::from(CA_DER.to_vec()),
    ];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY_DER.to_vec()));
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("protocols")
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("cert");
    config.alpn_protocols = if alpn_h2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    Arc::new(config)
}

async fn spawn_https_server<F, Fut>(alpn_h2: bool, handler: F) -> (SocketAddr, oneshot::Sender<()>)
where
    F: Fn(Request<hyper::body::Incoming>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response<Full<Bytes>>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let acceptor = tokio_rustls::TlsAcceptor::from(tls_server_config(alpn_h2));
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break; };
                    let acceptor = acceptor.clone();
                    let handler = handler.clone();
                    tokio::spawn(async move {
                        let Ok(stream) = acceptor.accept(stream).await else { return; };
                        let alpn = stream.get_ref().1.alpn_protocol().map(|p| p.to_vec());
                        let io = TokioIo::new(stream);
                        let service = service_fn(move |req| {
                            let handler = handler.clone();
                            async move { Ok::<_, Infallible>(handler(req).await) }
                        });
                        if alpn.as_deref() == Some(b"h2") {
                            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(io, service)
                                .await;
                        } else {
                            let _ = hyper::server::conn::http1::Builder::new()
                                .serve_connection(io, service)
                                .await;
                        }
                    });
                }
            }
        }
    });
    (addr, shutdown_tx)
}

async fn spawn_http_server<F, Fut>(handler: F) -> (SocketAddr, oneshot::Sender<()>)
where
    F: Fn(Request<hyper::body::Incoming>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response<Full<Bytes>>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break; };
                    let handler = handler.clone();
                    tokio::spawn(async move {
                        let io = TokioIo::new(stream);
                        let service = service_fn(move |req| {
                            let handler = handler.clone();
                            async move { Ok::<_, Infallible>(handler(req).await) }
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(io, service)
                            .await;
                    });
                }
            }
        }
    });
    (addr, shutdown_tx)
}

fn client_with_custom_root() -> NetworkClient {
    NetworkClient::new(NetworkConfig {
        tls_trust: TlsTrust::Custom(vec![CA_DER.to_vec()]),
        connect_timeout: Duration::from_secs(2),
        response_timeout: Duration::from_secs(5),
        body_timeout: Duration::from_secs(5),
        max_body_bytes: 1024 * 1024,
        max_response_headers: 64,
        max_cache_entries: 32,
        max_cache_entry_bytes: 64 * 1024,
        cache_enabled: true,
        user_agent: Some("Aegis-Test/1.0".into()),
        doh: None,
        allow_private_network: true,
    })
    .expect("client")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn https_get_works_with_custom_root_and_http2() {
    let (addr, shutdown) = spawn_https_server(true, |_req| async move {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/plain")
            .body(Full::new(Bytes::from_static(b"hello secure")))
            .unwrap()
    })
    .await;
    let client = client_with_custom_root();
    let url = Url::parse(&format!("https://localhost:{}/hello", addr.port())).expect("url");
    let response = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                1,
                "https://example.test",
                "https://example.test",
                ReferrerPolicy::StrictOriginWhenCrossOrigin,
                CredentialMode::SameOrigin,
            ),
        ))
        .await
        .expect("response");
    assert_eq!(response.status, 200);
    assert_eq!(response.body_text(), "hello secure");
    assert_eq!(response.http_version, HttpVersion::Http2);
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_or_mismatched_authorization_is_rejected() {
    let (addr, shutdown) =
        spawn_http_server(
            |_req| async move { Response::new(Full::new(Bytes::from_static(b"ok"))) },
        )
        .await;
    let client = NetworkClient::new(NetworkConfig {
        tls_trust: TlsTrust::Bundled,
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");
    let url = Url::parse(&format!("http://127.0.0.1:{}/", addr.port())).expect("url");

    let err = client
        .execute(NetworkRequest::get(url.clone(), auth_expired(1)))
        .await
        .expect_err("expired should fail");
    assert!(matches!(err, NetworkError::AuthorizationExpired));

    // request id mismatch is not possible to express at type level except by
    // giving a wrong authorization object; validate that bad scheme is rejected.
    let mut bad = NetworkRequest::get(
        url,
        auth_for(
            2,
            "http://example.test",
            "http://example.test",
            ReferrerPolicy::NoReferrer,
            CredentialMode::Omit,
        ),
    );
    bad.url = Url::parse("ftp://example.test/file").expect("url");
    let err = client.execute(bad).await.expect_err("scheme");
    assert!(matches!(err, NetworkError::UnsupportedScheme(_)));
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn header_policy_strips_credentials_and_referrer() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let seen_clone = seen.clone();
    let (addr, shutdown) = spawn_https_server(false, move |req| {
        let seen_clone = seen_clone.clone();
        async move {
            let mut rows = Vec::new();
            for (name, value) in req.headers() {
                rows.push((
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or_default().to_owned(),
                ));
            }
            *seen_clone.lock().unwrap() = rows;
            Response::new(Full::new(Bytes::from_static(b"ok")))
        }
    })
    .await;
    let client = client_with_custom_root();
    let url = Url::parse(&format!("https://localhost:{}/page", addr.port())).expect("url");
    let mut req = NetworkRequest::get(
        url,
        auth_for(
            3,
            "https://other.test",
            "https://other.test",
            ReferrerPolicy::StrictOriginWhenCrossOrigin,
            CredentialMode::SameOrigin,
        ),
    );
    req.headers = vec![
        ("Cookie".into(), "secret=1".into()),
        ("Authorization".into(), "Bearer token".into()),
        (
            "Referer".into(),
            "https://other.test/private/path?q=1".into(),
        ),
        ("X-Test".into(), "1".into()),
    ];
    let response = client.execute(req).await.expect("response");
    assert_eq!(response.status, 200);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.iter().all(|(name, _)| name != "cookie"));
    assert!(seen.iter().all(|(name, _)| name != "authorization"));
    let referer = seen
        .iter()
        .find(|(name, _)| name == "referer")
        .map(|(_, v)| v.clone());
    // url::Origin::ascii_serialization() returns scheme://host[:port] without a trailing slash.
    assert_eq!(referer.as_deref(), Some("https://other.test"));
    assert!(
        seen.iter()
            .any(|(name, value)| name == "x-test" && value == "1")
    );
    let user_agent = seen
        .iter()
        .find(|(name, _)| name == "user-agent")
        .map(|(_, v)| v.clone());
    assert_eq!(user_agent.as_deref(), Some("Aegis-Test/1.0"));
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_origin_credentials_and_referrer_are_preserved_when_allowed() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let seen_clone = seen.clone();
    let (addr, shutdown) = spawn_https_server(false, move |req| {
        let seen_clone = seen_clone.clone();
        async move {
            let mut rows = Vec::new();
            for (name, value) in req.headers() {
                rows.push((
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or_default().to_owned(),
                ));
            }
            *seen_clone.lock().unwrap() = rows;
            Response::new(Full::new(Bytes::from_static(b"ok")))
        }
    })
    .await;
    let client = client_with_custom_root();
    let origin_url = format!("https://localhost:{}", addr.port());
    let url = Url::parse(&format!("{origin_url}/page")).expect("url");
    let mut req = NetworkRequest::get(
        url.clone(),
        auth_for(
            4,
            &origin_url,
            &origin_url,
            ReferrerPolicy::SameOrigin,
            CredentialMode::SameOrigin,
        ),
    );
    req.headers = vec![
        ("Cookie".into(), "secret=1".into()),
        ("Authorization".into(), "Bearer token".into()),
        ("Referer".into(), format!("{origin_url}/from")),
    ];
    client.execute(req).await.expect("response");
    let seen = seen.lock().unwrap().clone();
    assert!(seen.iter().any(|(name, _)| name == "cookie"));
    assert!(seen.iter().any(|(name, _)| name == "authorization"));
    assert!(
        seen.iter()
            .any(|(name, value)| name == "referer" && value == &format!("{origin_url}/from"))
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn body_size_limit_is_enforced() {
    let (addr, shutdown) =
        spawn_http_server(
            |_req| async move { Response::new(Full::new(Bytes::from(vec![b'a'; 2048]))) },
        )
        .await;
    let client = NetworkClient::new(NetworkConfig {
        max_body_bytes: 128,
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");
    let url = Url::parse(&format!("http://127.0.0.1:{}/", addr.port())).expect("url");
    let err = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                5,
                "http://example.test",
                "http://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect_err("too large");
    assert!(matches!(err, NetworkError::BodyTooLarge { max: 128 }));
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirects_are_not_followed_and_https_downgrade_is_flagged() {
    let (addr, shutdown) = spawn_https_server(false, |_req| async move {
        Response::builder()
            .status(StatusCode::MOVED_PERMANENTLY)
            .header("location", "http://example.test/insecure")
            .body(Full::new(Bytes::new()))
            .unwrap()
    })
    .await;
    let client = client_with_custom_root();
    let url = Url::parse(&format!("https://localhost:{}/start", addr.port())).expect("url");
    let response = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                6,
                "https://example.test",
                "https://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect("response");
    assert_eq!(response.status, 301);
    let redirect = response.redirect.expect("redirect");
    assert!(redirect.https_downgrade);
    assert_eq!(redirect.location.as_str(), "http://example.test/insecure");
    let _ = shutdown.send(());
}

#[derive(Clone)]
struct CountingInterceptor {
    count: Arc<std::sync::atomic::AtomicUsize>,
}

impl RequestInterceptor for CountingInterceptor {
    fn intercept(&self, request: &mut InterceptedRequest) -> InterceptAction {
        self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        request.headers.push(("x-intercepted".into(), "1".into()));
        InterceptAction::Continue
    }
}

#[derive(Clone)]
struct BlockingInterceptor;
impl RequestInterceptor for BlockingInterceptor {
    fn intercept(&self, _request: &mut InterceptedRequest) -> InterceptAction {
        InterceptAction::Block("blocked by policy".into())
    }
}

#[derive(Clone)]
struct LocalResponseInterceptor;
impl RequestInterceptor for LocalResponseInterceptor {
    fn intercept(&self, _request: &mut InterceptedRequest) -> InterceptAction {
        InterceptAction::Respond(InterceptResponse {
            status: 200,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: b"local".to_vec(),
        })
    }
}

#[derive(Default)]
struct TestCookieStore {
    cookie: std::sync::Mutex<Option<String>>,
    stored: std::sync::Mutex<Vec<String>>,
}

impl CookieStore for TestCookieStore {
    fn cookie_header(
        &self,
        _partition: &aegis_core::StoragePartitionKey,
        _url: &Url,
        _mode: CookieRequestMode,
        _now: UnixMillis,
    ) -> Option<String> {
        self.cookie.lock().unwrap().clone()
    }

    fn store_response_cookies(
        &self,
        _partition: &aegis_core::StoragePartitionKey,
        _url: &Url,
        set_cookie_headers: &[String],
        _now: UnixMillis,
    ) {
        self.stored
            .lock()
            .unwrap()
            .extend(set_cookie_headers.iter().cloned());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cookie_store_is_used_for_attach_and_set_cookie_capture() {
    let seen_cookie = Arc::new(std::sync::Mutex::new(None::<String>));
    let seen_cookie_clone = seen_cookie.clone();
    let (addr, shutdown) = spawn_https_server(false, move |req| {
        let seen_cookie_clone = seen_cookie_clone.clone();
        async move {
            *seen_cookie_clone.lock().unwrap() = req
                .headers()
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let mut response = Response::new(Full::new(Bytes::from_static(b"ok")));
            response.headers_mut().insert(
                "set-cookie",
                "sid=abc; Path=/; Secure; HttpOnly".parse().unwrap(),
            );
            response
        }
    })
    .await;
    let store = Arc::new(TestCookieStore::default());
    *store.cookie.lock().unwrap() = Some("sid=old".to_owned());
    let client = NetworkClient::with_hooks(
        NetworkConfig {
            tls_trust: TlsTrust::Custom(vec![CA_DER.to_vec()]),
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        None,
        Some(store.clone()),
    )
    .expect("client");
    let url = Url::parse(&format!("https://localhost:{}/", addr.port())).expect("url");
    let response = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                99,
                "https://localhost",
                "https://localhost",
                ReferrerPolicy::NoReferrer,
                CredentialMode::SameOrigin,
            ),
        ))
        .await
        .expect("response");
    assert_eq!(response.status, 200);
    assert_eq!(seen_cookie.lock().unwrap().as_deref(), Some("sid=old"));
    assert_eq!(
        store.stored.lock().unwrap().as_slice(),
        ["sid=abc; Path=/; Secure; HttpOnly"]
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interceptor_can_block_modify_and_respond_locally() {
    let seen = Arc::new(std::sync::Mutex::new(None::<String>));
    let seen_clone = seen.clone();
    let (addr, shutdown) = spawn_http_server(move |req| {
        let seen_clone = seen_clone.clone();
        async move {
            let value = req
                .headers()
                .get("x-intercepted")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            *seen_clone.lock().unwrap() = value;
            Response::new(Full::new(Bytes::from_static(b"network")))
        }
    })
    .await;
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let client = NetworkClient::with_interceptor(
        NetworkConfig {
            user_agent: None,
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        Some(Arc::new(CountingInterceptor {
            count: count.clone(),
        })),
    )
    .expect("client");
    let url = Url::parse(&format!("http://127.0.0.1:{}/", addr.port())).expect("url");
    let response = client
        .execute(NetworkRequest::get(
            url.clone(),
            auth_for(
                7,
                "http://example.test",
                "http://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect("response");
    assert_eq!(response.body_text(), "network");
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(seen.lock().unwrap().as_deref(), Some("1"));

    let blocking = NetworkClient::with_interceptor(
        NetworkConfig::default(),
        Some(Arc::new(BlockingInterceptor)),
    )
    .expect("client");
    let err = blocking
        .execute(NetworkRequest::get(
            url.clone(),
            auth_for(
                8,
                "http://example.test",
                "http://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect_err("blocked");
    assert!(matches!(err, NetworkError::Intercepted(_)));

    let local = NetworkClient::with_interceptor(
        NetworkConfig::default(),
        Some(Arc::new(LocalResponseInterceptor)),
    )
    .expect("client");
    let response = local
        .execute(NetworkRequest::get(
            url,
            auth_for(
                9,
                "http://example.test",
                "http://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect("local");
    assert!(response.intercepted);
    assert_eq!(response.body_text(), "local");
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cache_is_partitioned_and_respects_vary() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let (addr, shutdown) = spawn_http_server(move |req| {
        let hits_clone = hits_clone.clone();
        async move {
            hits_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let lang = req
                .headers()
                .get("accept-language")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("none");
            Response::builder()
                .status(StatusCode::OK)
                .header("cache-control", "max-age=60")
                .header("vary", "accept-language")
                .body(Full::new(Bytes::from(format!("body:{lang}"))))
                .unwrap()
        }
    })
    .await;
    let client = NetworkClient::new(NetworkConfig {
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");
    let url = Url::parse(&format!("http://127.0.0.1:{}/resource", addr.port())).expect("url");

    let mut req_a_en = NetworkRequest::get(
        url.clone(),
        auth_for(
            10,
            "https://a.test",
            "https://a.test",
            ReferrerPolicy::NoReferrer,
            CredentialMode::Omit,
        ),
    );
    req_a_en
        .headers
        .push(("accept-language".into(), "en".into()));
    let mut req_a_fr = req_a_en.clone();
    req_a_fr.headers = vec![("accept-language".into(), "fr".into())];
    let mut req_b_en = NetworkRequest::get(
        url.clone(),
        auth_for(
            11,
            "https://b.test",
            "https://b.test",
            ReferrerPolicy::NoReferrer,
            CredentialMode::Omit,
        ),
    );
    req_b_en
        .headers
        .push(("accept-language".into(), "en".into()));

    let r1 = client.execute(req_a_en.clone()).await.expect("r1");
    let r2 = client.execute(req_a_en.clone()).await.expect("r2");
    let r3 = client.execute(req_a_fr).await.expect("r3");
    let r4 = client.execute(req_b_en).await.expect("r4");
    assert!(!r1.from_cache);
    assert!(r2.from_cache);
    assert!(!r3.from_cache, "different vary value must miss cache");
    assert!(!r4.from_cache, "different partition must miss cache");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 3);
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compressed_bodies_are_decoded_within_the_limit() {
    let gzip = |data: &[u8]| {
        let mut output = Vec::new();
        GzEncoder::new(data, Compression::default())
            .read_to_end(&mut output)
            .expect("gzip");
        output
    };
    let bomb = gzip(&[0; 1_000_000]);
    let (addr, shutdown) = spawn_http_server(move |req| {
        let asked = req.headers()["accept-encoding"].to_str().unwrap();
        let response = Response::builder().header("content-encoding", "gzip");
        let (response, body) = match req.uri().path() {
            "/bomb" => (response, bomb.clone()),
            "/redirect" => (
                response.status(StatusCode::FOUND).header("location", "/"),
                b"not gzip".to_vec(),
            ),
            _ => (
                response
                    .header("cache-control", "max-age=60")
                    .header("vary", "accept-encoding"),
                gzip(asked.as_bytes()),
            ),
        };
        let response = response.body(Full::new(Bytes::from(body))).unwrap();
        async move { response }
    })
    .await;
    let client = NetworkClient::new(NetworkConfig {
        max_body_bytes: 2000,
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");
    let request = |path: &str, headers: &[(&str, &str)]| {
        let url = Url::parse(&format!("http://127.0.0.1:{}{path}", addr.port())).expect("url");
        let mut request = NetworkRequest::get(
            url,
            auth_for(
                12,
                "http://example.test",
                "http://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        );
        for (name, value) in headers {
            request
                .headers
                .push(((*name).to_owned(), (*value).to_owned()));
        }
        client.execute(request)
    };

    // Callers cannot ask for what the client is unable to decode.
    let response = request("/", &[("Accept-Encoding", "br")]).await.unwrap();
    assert_eq!(response.body_text(), "gzip, deflate");
    assert_eq!(response.header("content-encoding"), Some("gzip"));
    let cached = request("/", &[]).await.unwrap();
    assert!(cached.from_cache);
    assert_eq!(cached.body_text(), "gzip, deflate");
    // This request must not get the cached answer.
    let part = request("/", &[("Range", "bytes=0-9")]).await.unwrap();
    assert_eq!(part.body_text(), "identity");

    let error = request("/bomb", &[]).await.unwrap_err();
    assert_eq!(error, NetworkError::BodyTooLarge { max: 2000 });
    let redirect = request("/redirect", &[]).await.unwrap();
    assert!(redirect.redirect.is_some());
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tls_validation_fails_without_trusted_root() {
    let (addr, shutdown) = spawn_https_server(false, |_req| async move {
        Response::new(Full::new(Bytes::from_static(b"secret")))
    })
    .await;
    let client = NetworkClient::new(NetworkConfig {
        tls_trust: TlsTrust::Bundled,
        connect_timeout: Duration::from_secs(2),
        response_timeout: Duration::from_secs(2),
        body_timeout: Duration::from_secs(2),
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");
    let url = Url::parse(&format!("https://localhost:{}/", addr.port())).expect("url");
    let err = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                12,
                "https://example.test",
                "https://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect_err("must fail tls");
    assert!(err.is_tls_error(), "expected tls error, got {err:?}");
    let _ = shutdown.send(());
}

fn make_doh_response(query: &[u8], a: std::net::Ipv4Addr) -> Vec<u8> {
    // echo id and question, return one A answer
    let id = [query[0], query[1]];
    let mut out = Vec::new();
    out.extend_from_slice(&id);
    out.extend_from_slice(&[0x81, 0x80]); // standard response, no error
    out.extend_from_slice(&[0x00, 0x01]); // qdcount
    out.extend_from_slice(&[0x00, 0x01]); // ancount
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    // copy question
    let mut pos = 12usize;
    while pos < query.len() && query[pos] != 0 {
        let len = query[pos] as usize;
        out.push(query[pos]);
        pos += 1;
        out.extend_from_slice(&query[pos..pos + len]);
        pos += len;
    }
    out.push(0);
    pos += 1;
    // qtype/qclass
    out.extend_from_slice(&query[pos..pos + 4]);
    // answer: pointer to name
    out.extend_from_slice(&[0xC0, 0x0C]);
    out.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]); // A, IN
    out.extend_from_slice(&[0x00, 0x00, 0x00, 30]); // ttl
    out.extend_from_slice(&[0x00, 0x04]);
    out.extend_from_slice(&a.octets());
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dns_over_https_resolves_target_host() {
    // Target server the client will actually fetch.
    let (target_addr, target_shutdown) = spawn_http_server(|_req| async move {
        Response::new(Full::new(Bytes::from_static(b"from doh")))
    })
    .await;

    // DoH server returns 127.0.0.1 for any A query.
    let (doh_addr, doh_shutdown) = spawn_https_server(true, move |req| async move {
        let body = http_body_util::BodyExt::collect(req.into_body())
            .await
            .unwrap()
            .to_bytes();
        let response = make_doh_response(&body, std::net::Ipv4Addr::new(127, 0, 0, 1));
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/dns-message")
            .body(Full::new(Bytes::from(response)))
            .unwrap()
    })
    .await;

    let doh_url = Url::parse(&format!(
        "https://doh.example:{}/dns-query",
        doh_addr.port()
    ))
    .expect("url");
    let mut doh = DohConfig::new(doh_url).expect("doh");
    doh.bootstrap_addrs = vec![SocketAddr::from(([127, 0, 0, 1], doh_addr.port()))];
    let client = NetworkClient::new(NetworkConfig {
        tls_trust: TlsTrust::Custom(vec![CA_DER.to_vec()]),
        doh: Some(doh),
        user_agent: None,
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");

    // Name is not in /etc/hosts; resolution must come from DoH.
    let url = Url::parse(&format!("http://myhost.test:{}/", target_addr.port())).expect("url");
    let response = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                13,
                "http://example.test",
                "http://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect("response");
    assert_eq!(response.body_text(), "from doh");
    let _ = doh_shutdown.send(());
    let _ = target_shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_targets_are_blocked_when_private_network_is_not_allowed() {
    let (addr, shutdown) =
        spawn_http_server(
            |_req| async move { Response::new(Full::new(Bytes::from_static(b"ok"))) },
        )
        .await;
    let client = NetworkClient::new(NetworkConfig {
        allow_private_network: false,
        ..NetworkConfig::default()
    })
    .expect("client");
    let url = Url::parse(&format!("http://127.0.0.1:{}/", addr.port())).expect("url");
    let error = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                14,
                "https://example.test",
                "https://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect_err("loopback target must be blocked");
    assert!(
        matches!(error, NetworkError::Connect(_) | NetworkError::Dns(_)),
        "{error:?}"
    );
    assert!(error.to_string().contains("private"), "{error}");

    // The same target works when private addresses are allowed.
    let client = NetworkClient::new(NetworkConfig {
        allow_private_network: true,
        ..NetworkConfig::default()
    })
    .expect("client");
    let url = Url::parse(&format!("http://127.0.0.1:{}/", addr.port())).expect("url");
    let response = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                15,
                "https://example.test",
                "https://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect("response");
    assert_eq!(response.status, 200);
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostnames_resolving_to_private_are_blocked_when_not_allowed() {
    let (addr, shutdown) =
        spawn_http_server(
            |_req| async move { Response::new(Full::new(Bytes::from_static(b"ok"))) },
        )
        .await;
    let client = NetworkClient::new(NetworkConfig {
        allow_private_network: false,
        ..NetworkConfig::default()
    })
    .expect("client");
    // A name, not an IP literal: the connector goes through the resolver,
    // and only the filtered result may be connected to.
    let url = Url::parse(&format!("http://localhost:{}/", addr.port())).expect("url");
    let error = client
        .execute(NetworkRequest::get(
            url,
            auth_for(
                16,
                "https://example.test",
                "https://example.test",
                ReferrerPolicy::NoReferrer,
                CredentialMode::Omit,
            ),
        ))
        .await
        .expect_err("hostname resolving to loopback must be blocked");
    assert!(
        matches!(error, NetworkError::Connect(_) | NetworkError::Dns(_)),
        "{error:?}"
    );
    assert!(error.to_string().contains("private"), "{error}");
    let _ = shutdown.send(());
}
