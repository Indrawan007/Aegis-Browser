use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use aegis_browser::{BrowserError, BrowserNetwork, BrowserRequest};
use aegis_core::{
    CredentialMode, FetchMode, FetchRequest, Origin, RedirectMode, RequestMethod, ResourceType,
    ResponseKind, Site, SiteSettings, UnixMillis,
};
use aegis_network::{NetworkConfig, TlsTrust};
use aegis_privacy::PrivacyConfig;
use aegis_storage::{StorageConfig, StorageService};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper::{Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

const CERT_DER: &[u8] = include_bytes!("../../aegis-network/tests/fixtures/cert.der");
const KEY_DER: &[u8] = include_bytes!("../../aegis-network/tests/fixtures/key.der");
const CA_DER: &[u8] = include_bytes!("../../aegis-network/tests/fixtures/ca.der");

fn tls_server_config() -> Arc<rustls::ServerConfig> {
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
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

async fn spawn_https_server<F, Fut>(handler: F) -> (SocketAddr, oneshot::Sender<()>)
where
    F: Fn(hyper::Request<hyper::body::Incoming>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response<Full<Bytes>>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let acceptor = tokio_rustls::TlsAcceptor::from(tls_server_config());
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
async fn spawn_http_server<F, Fut>(handler: F) -> (SocketAddr, oneshot::Sender<()>)
where
    F: Fn(hyper::Request<hyper::body::Incoming>) -> Fut + Send + Sync + 'static,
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
                        let _ = hyper::server::conn::http1::Builder::new().serve_connection(io, service).await;
                    });
                }
            }
        }
    });
    (addr, shutdown_tx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_network_applies_privacy_and_cookie_store() {
    let seen_cookie = Arc::new(Mutex::new(None::<String>));
    let seen_cookie_clone = seen_cookie.clone();
    let (addr, shutdown) = spawn_http_server(move |req| {
        let seen_cookie_clone = seen_cookie_clone.clone();
        async move {
            *seen_cookie_clone.lock().unwrap() = req
                .headers()
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let mut response = Response::new(Full::new(Bytes::from_static(b"hello")));
            response.headers_mut().insert(
                "set-cookie",
                "sid=abc; Path=/; HttpOnly; SameSite=Lax".parse().unwrap(),
            );
            response
        }
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));

    let origin = Origin::parse(&format!("http://localhost:{}", addr.port())).unwrap();
    let top = Site::parse(&format!("http://localhost:{}", addr.port())).unwrap();
    let url = Url::parse(&format!("http://localhost:{}/page", addr.port())).unwrap();

    // Seed a cookie that should be attached on same-site navigation.
    {
        let store = storage.lock().unwrap();
        let partition = aegis_core::StoragePartitionKey::new(top.clone(), origin.clone());
        store
            .set_cookie(
                &partition,
                &url,
                &aegis_storage::CookieInput::parse_set_cookie(
                    "sid=seed; Path=/; SameSite=Lax",
                    UnixMillis(1_000),
                )
                .unwrap(),
                UnixMillis(1_000),
            )
            .unwrap();
    }

    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage.clone(),
    )
    .expect("browser");

    let req = BrowserRequest {
        top_level_site: top.clone(),
        initiator: origin.clone(),
        url: url.clone(),
        method: RequestMethod::Get,
        resource_type: ResourceType::Document,
        is_user_initiated: true,
        is_top_level_navigation: true,
        is_from_other_site: false,
        credentials: CredentialMode::Include,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let resp = browser.fetch(req).await.expect("fetch");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body_text(), "hello");
    assert_eq!(seen_cookie.lock().unwrap().as_deref(), Some("sid=seed"));

    // Response set-cookie should now be stored.
    let partition = aegis_core::StoragePartitionKey::new(top, origin);
    let header = storage
        .lock()
        .unwrap()
        .cookie_header_for_url(
            &partition,
            &url,
            true,
            UnixMillis::now(),
            aegis_storage::CookieRequestContext::same_site(),
        )
        .unwrap();
    assert!(header.unwrap_or_default().contains("sid=abc"));

    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn filter_rules_block_requests_before_the_network() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counter = Arc::clone(&counter);
        async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Response::builder()
                .status(StatusCode::OK)
                .body(Full::new(Bytes::from_static(b"ad")))
                .unwrap()
        }
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let mut privacy = PrivacyConfig::default().with_filter_text("||127.0.0.1^");
    privacy.block_mixed_content = false; // isolate the filter assertion (the server is http)
    let browser = BrowserNetwork::new(
        privacy,
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .expect("browser");

    let req = BrowserRequest {
        top_level_site: Site::parse("https://app.example").expect("site"),
        initiator: Origin::parse("https://app.example").expect("origin"),
        url: Url::parse(&format!("http://127.0.0.1:{}/ad.js", addr.port())).expect("url"),
        method: RequestMethod::Get,
        resource_type: ResourceType::Script,
        is_user_initiated: false,
        is_top_level_navigation: false,
        is_from_other_site: false,
        credentials: CredentialMode::Omit,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let result = browser.fetch(req).await;
    assert!(
        matches!(
            result,
            Err(BrowserError::Blocked(aegis_core::BlockReason::Filter))
        ),
        "{result:?}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the server was never reached"
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_network_blocks_tracker_domain() {
    let (addr, shutdown) = spawn_http_server(|_req| async move {
        Response::builder()
            .status(StatusCode::OK)
            .body(Full::new(Bytes::from_static(b"ok")))
            .unwrap()
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let mut privacy = PrivacyConfig::default().with_tracker_domains(["localhost"]);
    privacy.block_mixed_content = false; // isolate tracker-block assertion (localhost request is http)
    let browser = BrowserNetwork::new(
        privacy,
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .expect("browser");
    let url = Url::parse(&format!("http://localhost:{}/track.js", addr.port())).unwrap();
    let req = BrowserRequest {
        top_level_site: Site::parse("https://app.example").unwrap(),
        initiator: Origin::parse("https://app.example").unwrap(),
        url,
        method: RequestMethod::Get,
        resource_type: ResourceType::Script,
        is_user_initiated: false,
        is_top_level_navigation: false,
        is_from_other_site: false,
        credentials: CredentialMode::Include,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let err = browser.fetch(req).await.expect_err("blocked");
    assert!(matches!(
        err,
        BrowserError::Blocked(aegis_core::BlockReason::Tracker)
    ));
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sites_get_no_cookies_if_the_user_turned_them_off() {
    let (addr, shutdown) = spawn_http_server(|req| async move {
        let has_cookie = req.headers().contains_key("cookie");
        Response::builder()
            .header("set-cookie", "new=1; Max-Age=600")
            .body(Full::new(Bytes::from(has_cookie.to_string())))
            .unwrap()
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage.clone(),
    )
    .expect("browser");
    let url = Url::parse(&format!("http://localhost:{}/", addr.port())).unwrap();
    let site = Site::from_url(&url).unwrap();
    // The settings are read for each request.
    for (cookies, sent, stored) in [
        (false, "false", 0),
        (true, "false", 1),
        (true, "true", 1),
        (false, "false", 1),
    ] {
        let settings = SiteSettings {
            cookies,
            ..SiteSettings::default()
        };
        let set = storage.lock().unwrap().set_site_settings(&site, settings);
        set.expect("settings");
        let request = BrowserRequest {
            top_level_site: site.clone(),
            initiator: Origin::from_url(&url),
            url: url.clone(),
            method: RequestMethod::Get,
            resource_type: ResourceType::Document,
            is_user_initiated: true,
            is_top_level_navigation: true,
            is_from_other_site: false,
            credentials: CredentialMode::Include,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let response = browser.fetch(request).await.expect("response");
        assert_eq!(response.body, sent.as_bytes());
        let usage = storage.lock().unwrap().site_usage(&site).expect("usage");
        assert_eq!(usage.cookies, stored);
    }
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn third_party_subresource_does_not_send_lax_cookie() {
    let seen_cookie = Arc::new(Mutex::new(None::<String>));
    let seen_cookie_clone = seen_cookie.clone();
    let (addr, shutdown) = spawn_http_server(move |req| {
        let seen_cookie_clone = seen_cookie_clone.clone();
        async move {
            *seen_cookie_clone.lock().unwrap() = req
                .headers()
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            Response::new(Full::new(Bytes::from_static(b"ok")))
        }
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    // Seed third-party Lax cookie in partition (top=app.example, origin=localhost tracker host)
    {
        let store = storage.lock().unwrap();
        let top = Site::parse("https://app.example").unwrap();
        let third_origin = Origin::parse(&format!("http://127.0.0.1:{}", addr.port())).unwrap();
        let partition = aegis_core::StoragePartitionKey::new(top, third_origin);
        let url = Url::parse(&format!("http://localhost:{}/img.png", addr.port())).unwrap();
        store
            .set_cookie(
                &partition,
                &url,
                &aegis_storage::CookieInput::parse_set_cookie(
                    "sid=third; Path=/; SameSite=Lax",
                    UnixMillis(1_000),
                )
                .unwrap(),
                UnixMillis(1_000),
            )
            .unwrap();
    }

    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage.clone(),
    )
    .expect("browser");
    let url = Url::parse(&format!("http://localhost:{}/img.png", addr.port())).unwrap();
    let req = BrowserRequest {
        top_level_site: Site::parse("https://app.example").unwrap(),
        initiator: Origin::parse(&format!("http://127.0.0.1:{}", addr.port())).unwrap(),
        url,
        method: RequestMethod::Get,
        resource_type: ResourceType::Image,
        is_user_initiated: false,
        is_top_level_navigation: false,
        is_from_other_site: false,
        credentials: CredentialMode::Include,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let resp = browser.fetch(req).await.expect("fetch");
    assert_eq!(resp.status, 200);
    // Lax cookie must not be attached to cross-site subresource.
    assert_eq!(seen_cookie.lock().unwrap().as_deref(), None);
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_network_follows_safe_redirect_and_rechecks_policy() {
    let (addr, shutdown) = spawn_http_server(|req| async move {
        match req.uri().path() {
            "/start" => Response::builder()
                .status(StatusCode::FOUND)
                .header("location", "/final")
                .body(Full::new(Bytes::new()))
                .unwrap(),
            "/final" => {
                let mut response = Response::new(Full::new(Bytes::from_static(b"done")));
                response
                    .headers_mut()
                    .insert("set-cookie", "nav=1; Path=/; SameSite=Lax".parse().unwrap());
                response
            }
            _ => Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Full::new(Bytes::new()))
                .unwrap(),
        }
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage.clone(),
    )
    .expect("browser");
    let top = Site::parse(&format!("http://localhost:{}", addr.port())).unwrap();
    let url = Url::parse(&format!("http://localhost:{}/start", addr.port())).unwrap();
    let req = BrowserRequest::document_get(top.clone(), url.clone());
    let resp = browser.fetch(req).await.expect("fetch");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body_text(), "done");

    let partition = aegis_core::StoragePartitionKey::new(
        top,
        Origin::parse(&format!("http://localhost:{}", addr.port())).unwrap(),
    );
    let cookie = storage
        .lock()
        .unwrap()
        .cookie_header_for_url(
            &partition,
            &Url::parse(&format!("http://localhost:{}/final", addr.port())).unwrap(),
            true,
            UnixMillis::now(),
            aegis_storage::CookieRequestContext::same_site(),
        )
        .unwrap();
    assert!(cookie.unwrap_or_default().contains("nav=1"));
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_network_returns_redirect_response_for_post() {
    let (addr, shutdown) = spawn_http_server(|_req| async move {
        Response::builder()
            .status(StatusCode::FOUND)
            .header("location", "/final")
            .body(Full::new(Bytes::new()))
            .unwrap()
    })
    .await;
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .expect("browser");
    let top = Site::parse(&format!("http://localhost:{}", addr.port())).unwrap();
    let url = Url::parse(&format!("http://localhost:{}/start", addr.port())).unwrap();
    let mut req = BrowserRequest::document_get(top, url);
    req.method = RequestMethod::Post;
    req.is_top_level_navigation = false;
    req.resource_type = ResourceType::Fetch;
    let resp = browser.fetch(req).await.expect("response");
    assert_eq!(resp.status, 302);
    assert!(resp.redirect.is_some());
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn third_party_samesite_none_cookie_not_attached_under_default_policy() {
    // Default privacy policy omits credentials for third-party requests, so
    // cookie attachment is also omitted (conservative M5 default).
    let seen_cookie = Arc::new(Mutex::new(None::<String>));
    let seen_cookie_clone = seen_cookie.clone();
    let (addr, shutdown) = spawn_http_server(move |req| {
        let seen_cookie_clone = seen_cookie_clone.clone();
        async move {
            *seen_cookie_clone.lock().unwrap() = req
                .headers()
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            Response::new(Full::new(Bytes::from_static(b"ok")))
        }
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    {
        let store = storage.lock().unwrap();
        let top = Site::parse("https://app.example").unwrap();
        let third_origin = Origin::parse(&format!("http://127.0.0.1:{}", addr.port())).unwrap();
        let partition = aegis_core::StoragePartitionKey::new(top, third_origin);
        let url = Url::parse(&format!("http://localhost:{}/img.png", addr.port())).unwrap();
        store
            .set_cookie(
                &partition,
                &url,
                &aegis_storage::CookieInput::parse_set_cookie(
                    "sid=third; Path=/; Secure; SameSite=None",
                    UnixMillis(1_000),
                )
                .unwrap(),
                UnixMillis(1_000),
            )
            .unwrap();
    }

    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .expect("browser");
    let url = Url::parse(&format!("http://localhost:{}/img.png", addr.port())).unwrap();
    let req = BrowserRequest {
        top_level_site: Site::parse("https://app.example").unwrap(),
        initiator: Origin::parse(&format!("http://127.0.0.1:{}", addr.port())).unwrap(),
        url,
        method: RequestMethod::Get,
        resource_type: ResourceType::Image,
        is_user_initiated: false,
        is_top_level_navigation: false,
        is_from_other_site: false,
        credentials: CredentialMode::Include,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let resp = browser.fetch(req).await.expect("fetch");
    assert_eq!(resp.status, 200);
    assert_eq!(seen_cookie.lock().unwrap().as_deref(), None);
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_network_blocks_https_to_http_downgrade_redirect() {
    let (addr, shutdown) = spawn_https_server(|_req| async move {
        Response::builder()
            .status(StatusCode::FOUND)
            .header("location", "http://example.com/insecure")
            .body(Full::new(Bytes::new()))
            .unwrap()
    })
    .await;
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            tls_trust: TlsTrust::Custom(vec![CA_DER.to_vec()]),
            ..NetworkConfig {
                allow_private_network: true,
                ..NetworkConfig::default()
            }
        },
        storage,
    )
    .expect("browser");

    let top = Site::parse("https://localhost").unwrap();
    let url = Url::parse(&format!("https://localhost:{}/start", addr.port())).unwrap();
    let err = browser
        .fetch(BrowserRequest::document_get(top, url))
        .await
        .expect_err("downgrade blocked");
    assert!(matches!(err, BrowserError::HttpsDowngrade(_)));
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_request_event_does_not_persist_url_secrets() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("profile.db");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(db_path)).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default().with_tracker_domains(["tracker.example"]),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage.clone(),
    )
    .expect("browser");
    let req = BrowserRequest {
        top_level_site: Site::parse("https://app.example").unwrap(),
        initiator: Origin::parse("https://app.example").unwrap(),
        url: Url::parse(
            "https://SECRETUSER:SECRETPASS@tracker.example/SECRETPATH?t=SECRETQUERY#SECRETFRAG",
        )
        .unwrap(),
        method: RequestMethod::Get,
        resource_type: ResourceType::Script,
        is_user_initiated: false,
        is_top_level_navigation: false,
        is_from_other_site: false,
        credentials: CredentialMode::Include,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let err = browser.fetch(req).await.expect_err("blocked");
    assert!(matches!(
        err,
        BrowserError::Blocked(aegis_core::BlockReason::Tracker)
    ));
    assert_eq!(storage.lock().unwrap().privacy_event_count().unwrap(), 1);

    // Inspect the raw profile files (database and WAL), closed so that every
    // platform allows reading them.
    drop(browser);
    drop(storage);
    let mut on_disk = String::new();
    for entry in std::fs::read_dir(dir.path()).expect("profile dir") {
        let bytes = std::fs::read(entry.expect("entry").path()).expect("profile file");
        on_disk.push_str(&String::from_utf8_lossy(&bytes));
    }
    assert!(on_disk.contains("Tracker https://tracker.example"));
    // The URL parser keeps the case of every component except the host.
    assert!(!on_disk.contains("SECRET"));
}

/// Serves `/start` as a redirect to `location` and records the credential
/// headers received on every path.
async fn spawn_credential_recorder(
    location: String,
) -> (
    SocketAddr,
    oneshot::Sender<()>,
    Arc<Mutex<Vec<(String, bool, bool)>>>,
) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    let (addr, shutdown) = spawn_http_server(move |req| {
        let recorder = recorder.clone();
        let location = location.clone();
        async move {
            let path = req.uri().path().to_owned();
            recorder.lock().unwrap().push((
                path.clone(),
                req.headers().contains_key("authorization"),
                req.headers().contains_key("cookie"),
            ));
            if path == "/start" {
                Response::builder()
                    .status(StatusCode::FOUND)
                    .header("location", location)
                    .body(Full::new(Bytes::new()))
                    .unwrap()
            } else {
                Response::new(Full::new(Bytes::from_static(b"done")))
            }
        }
    })
    .await;
    (addr, shutdown, seen)
}

async fn navigate_with_credentials(addr: SocketAddr) {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .expect("browser");
    let url = Url::parse(&format!("http://localhost:{}/start", addr.port())).unwrap();
    let mut req = BrowserRequest::document_get(Site::from_url(&url).unwrap(), url);
    req.headers = vec![
        ("Authorization".to_owned(), "Bearer secret".to_owned()),
        ("Cookie".to_owned(), "manual=secret".to_owned()),
    ];
    let resp = browser.fetch(req).await.expect("fetch");
    assert_eq!(resp.body_text(), "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_origin_redirect_drops_caller_credentials() {
    let (target, target_shutdown, target_seen) = spawn_credential_recorder(String::new()).await;
    let (start, start_shutdown, start_seen) =
        spawn_credential_recorder(format!("http://127.0.0.1:{}/final", target.port())).await;

    navigate_with_credentials(start).await;

    assert_eq!(
        *start_seen.lock().unwrap(),
        [("/start".to_owned(), true, true)]
    );
    assert_eq!(
        *target_seen.lock().unwrap(),
        [("/final".to_owned(), false, false)]
    );
    let _ = start_shutdown.send(());
    let _ = target_shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_origin_redirect_keeps_caller_credentials() {
    let (addr, shutdown, seen) = spawn_credential_recorder("/final".to_owned()).await;

    navigate_with_credentials(addr).await;

    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("/start".to_owned(), true, true),
            ("/final".to_owned(), true, true)
        ]
    );
    let _ = shutdown.send(());
}

/// Requests that a server received: method, path, and the listed headers.
type Seen = Arc<Mutex<Vec<String>>>;

/// A server that agrees to requests as the path says, and notes what it gets.
async fn spawn_cors_server(redirect_to: Option<String>) -> (u16, Seen, oneshot::Sender<()>) {
    let seen = Seen::default();
    let log = Arc::clone(&seen);
    let (addr, shutdown) = spawn_http_server(move |request| {
        let header = |name: &str| {
            let value = request.headers().get(name);
            value
                .map_or("-", |value| value.to_str().unwrap())
                .to_owned()
        };
        let path = request.uri().path().to_owned();
        log.lock().unwrap().push(format!(
            "{} {path} origin={} cookie={} key={} ask={}",
            request.method(),
            header("origin"),
            header("cookie"),
            header("x-key"),
            header("access-control-request-headers"),
        ));
        let mut response = Response::builder().header("x-secret", "1");
        response = match path.as_str() {
            "/any" => response.header("access-control-allow-origin", "*"),
            "/me" => response
                .header("access-control-allow-origin", header("origin"))
                .header("access-control-allow-credentials", "true")
                .header("access-control-allow-headers", "X-Key")
                .header("access-control-allow-methods", "PUT")
                .header("access-control-expose-headers", "X-Secret")
                .header("set-cookie", "third=1"),
            "/go" => response
                .status(302)
                .header("access-control-allow-origin", "*")
                .header("location", redirect_to.clone().unwrap_or_default()),
            _ => response,
        };
        let response = response.body(Full::new(Bytes::from_static(b"data")));
        async move { response.unwrap() }
    })
    .await;
    (addr.port(), seen, shutdown)
}

fn script_request(url: &str) -> FetchRequest {
    FetchRequest {
        url: Url::parse(url).unwrap(),
        method: "GET".into(),
        headers: Vec::new(),
        body: Vec::new(),
        mode: FetchMode::Cors,
        credentials: CredentialMode::SameOrigin,
        redirect: RedirectMode::Follow,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scripts_only_read_other_origins_that_agree() {
    let (third_port, third_seen, _third) = spawn_cors_server(None).await;
    // Another port is another origin on the same site.
    let target = format!("http://127.0.0.1:{third_port}/any");
    let (port, seen, _other) = spawn_cors_server(Some(target)).await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let privacy = PrivacyConfig::default().with_tracker_domains(["tracker.test"]);
    let browser = BrowserNetwork::new(
        privacy,
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let page_url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let page = Origin::from_url(&page_url);
    let site = Site::from_url(&page_url).unwrap();
    let page_origin = page.ascii_serialization();
    let base = format!("http://localhost:{port}");
    let fetch = |request| browser.fetch_for_script(&site, &page, ResourceType::Fetch, request);
    let take = |seen: &Seen| std::mem::take(&mut *seen.lock().unwrap());

    // The server gets the request, but the page gets nothing without agreement.
    let error = fetch(script_request(&format!("{base}/no"))).await;
    assert!(matches!(error, Err(BrowserError::Cors(_))), "{error:?}");
    let plain = "cookie=- key=- ask=-";
    assert_eq!(
        take(&seen),
        [format!("GET /no origin={page_origin} {plain}")]
    );

    let response = fetch(script_request(&format!("{base}/any#part")))
        .await
        .unwrap();
    assert_eq!(response.kind, ResponseKind::Cors);
    assert_eq!(response.body, b"data");
    assert_eq!(response.url.unwrap().as_str(), format!("{base}/any"));
    assert!(response.headers.iter().all(|(name, _)| name != "x-secret"));
    take(&seen);

    // `*` is not enough for a request that may carry credentials.
    let mut request = script_request(&format!("{base}/any"));
    request.credentials = CredentialMode::Include;
    assert!(fetch(request).await.is_err());
    take(&seen);

    let hidden = fetch(FetchRequest {
        mode: FetchMode::NoCors,
        ..script_request(&format!("{base}/no"))
    })
    .await
    .unwrap();
    assert_eq!(hidden.kind, ResponseKind::Opaque);
    assert_eq!((hidden.status, hidden.url), (0, None));
    assert!(hidden.headers.is_empty() && hidden.body.is_empty());
    take(&seen);

    let denied = fetch(FetchRequest {
        mode: FetchMode::SameOrigin,
        ..script_request(&format!("{base}/any"))
    });
    assert!(denied.await.is_err());
    assert!(take(&seen).is_empty());

    // Unusual requests ask first. The page cannot set the browser's headers.
    let unusual = |path: &str| FetchRequest {
        method: "PUT".into(),
        headers: [
            ("X-Key", "1"),
            ("Origin", "http://evil.test"),
            ("Cookie", "a=b"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into(),
        body: b"x".to_vec(),
        credentials: CredentialMode::Include,
        ..script_request(&format!("{base}{path}"))
    };
    let response = fetch(unusual("/me")).await.unwrap();
    assert!(response.headers.iter().any(|(name, _)| name == "x-secret"));
    assert!(
        response
            .headers
            .iter()
            .all(|(name, _)| name != "set-cookie")
    );
    assert_eq!(
        take(&seen),
        [
            format!("OPTIONS /me origin={page_origin} cookie=- key=- ask=x-key"),
            format!("PUT /me origin={page_origin} cookie=- key=1 ask=-"),
        ]
    );
    assert!(fetch(unusual("/any")).await.is_err());
    assert_eq!(take(&seen).len(), 1, "only the question is sent");

    // A server that sends the request on hides where it came from.
    take(&third_seen);
    let response = fetch(script_request(&format!("{base}/go"))).await.unwrap();
    assert!(response.is_redirected);
    assert_eq!(take(&third_seen), [format!("GET /any origin=null {plain}")]);
    let manual = fetch(FetchRequest {
        redirect: RedirectMode::Manual,
        ..script_request(&format!("{base}/go"))
    });
    assert_eq!(manual.await.unwrap().kind, ResponseKind::OpaqueRedirect);

    let blocked = fetch(script_request("http://tracker.test/collect")).await;
    assert!(matches!(
        blocked,
        Err(BrowserError::Blocked(aegis_core::BlockReason::Tracker))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scripts_send_cookies_only_to_the_origin_of_the_page() {
    let (port, seen, _own) = spawn_cors_server(None).await;
    let (other_port, other_seen, _other) = spawn_cors_server(None).await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let own = Url::parse(&format!("http://127.0.0.1:{port}/me")).unwrap();
    let (site, page) = (Site::from_url(&own).unwrap(), Origin::from_url(&own));
    let fetch = |request| browser.fetch_for_script(&site, &page, ResourceType::Fetch, request);

    // The first response sets the cookie. Cookies do not depend on the port.
    for _ in 0..2 {
        let response = fetch(script_request(own.as_str())).await.unwrap();
        assert_eq!(response.kind, ResponseKind::Basic);
        assert!(response.headers.iter().any(|(name, _)| name == "x-secret"));
    }
    fetch(FetchRequest {
        credentials: CredentialMode::Omit,
        ..script_request(own.as_str())
    })
    .await
    .unwrap();
    let cookies = |seen: &Seen| -> Vec<bool> {
        let seen = seen.lock().unwrap();
        seen.iter().map(|line| line.contains("third=1")).collect()
    };
    assert_eq!(cookies(&seen), [false, true, false]);

    let other = format!("http://127.0.0.1:{other_port}/me");
    fetch(script_request(&other)).await.unwrap();
    assert_eq!(cookies(&other_seen), [false]);
}

/// Send a form from the page at `source` to `path`, and return what the server saw.
async fn send_form(path: &'static str, from_other_site: bool) -> Vec<String> {
    let seen = Seen::default();
    let log = Arc::clone(&seen);
    let (addr, shutdown) = spawn_http_server(move |request| {
        let header = |name: &str| {
            let value = request.headers().get(name);
            value
                .map_or("-", |value| value.to_str().unwrap())
                .to_owned()
        };
        let path = request.uri().path().to_owned();
        let line = format!(
            "{} {path} {} {} {}",
            request.method(),
            header("origin").replace(|ch: char| ch.is_ascii_digit(), ""),
            header("content-type"),
            header("cookie"),
        );
        let log = Arc::clone(&log);
        async move {
            let body = request.into_body().collect().await.unwrap().to_bytes();
            let body = String::from_utf8_lossy(&body).into_owned();
            log.lock().unwrap().push(format!("{line} {body}"));
            let response = match path.as_str() {
                "/login" => Response::builder().status(303),
                "/moved" => Response::builder().status(308),
                _ => Response::builder().status(200),
            };
            response
                .header("location", "/home")
                .header("set-cookie", "new=1; SameSite=Lax; Path=/")
                .body(Full::new(Bytes::new()))
                .unwrap()
        }
    })
    .await;
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .expect("browser");
    let page = Url::parse(&format!("http://localhost:{}/form", addr.port())).unwrap();
    let site = Site::from_url(&page).unwrap();
    let source = if from_other_site {
        // Another site on the same local network: cross-origin to the
        // target, but local, so private-network policy lets the form
        // through and only the cookie rules decide.
        Origin::parse(&format!("http://127.0.0.1:{}", addr.port())).unwrap()
    } else {
        Origin::from_url(&page)
    };
    let get = BrowserRequest::document_get(site.clone(), page.clone());
    browser.fetch(get).await.expect("page");
    let url = page.join(path).unwrap();
    let body = b"a=1".to_vec();
    let post = BrowserRequest::document_post(site, url, &source, "text/plain", body);
    assert_eq!(browser.fetch(post).await.expect("answer").status, 200);
    let _ = shutdown.send(());
    let seen = seen.lock().unwrap();
    seen[1..].to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answers_to_forms_can_lead_to_other_pages() {
    assert_eq!(
        send_form("/login", false).await,
        [
            "POST /login http://localhost: text/plain new=1 a=1",
            "GET /home - - new=1 ",
        ]
    );
    assert_eq!(
        send_form("/moved", false).await,
        [
            "POST /moved http://localhost: text/plain new=1 a=1",
            "POST /home http://localhost: text/plain new=1 a=1",
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forms_of_other_sites_do_not_use_the_login() {
    assert_eq!(
        send_form("/login", true).await,
        [
            "POST /login http://...: text/plain - a=1",
            "GET /home - - new=1 ",
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_pages_cannot_reach_local_servers_but_local_pages_can() {
    let (port, seen, shutdown) = spawn_cors_server(None).await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();

    // A public page starting a script fetch to a loopback server is blocked
    // at resolve time. The server must not see a connection at all. (An
    // https page would already be stopped as mixed content; plain http
    // reaches the network layer, where the block must happen.)
    let page = Origin::parse("http://public.example").unwrap();
    let site = Site::parse("http://public.example").unwrap();
    let target = format!("http://127.0.0.1:{port}/any");
    let error = browser
        .fetch_for_script(&site, &page, ResourceType::Fetch, script_request(&target))
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");
    assert!(
        seen.lock().unwrap().is_empty(),
        "the local server was contacted"
    );

    // By hostname as well: the name resolves (through the resolver) to
    // loopback, and the filtered result must be what gets connected to.
    let by_name = browser
        .fetch_for_script(
            &site,
            &page,
            ResourceType::Fetch,
            script_request(&format!("http://localhost:{port}/any")),
        )
        .await;
    assert!(
        matches!(by_name, Err(BrowserError::Network(_))),
        "{by_name:?}"
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "the local server was contacted by name"
    );

    // A page that is already local may fetch the same server.
    let local = Origin::parse("http://localhost:9").unwrap();
    let local_site = Site::parse("http://localhost").unwrap();
    let response = browser
        .fetch_for_script(
            &local_site,
            &local,
            ResourceType::Fetch,
            script_request(&target),
        )
        .await
        .expect("local page may fetch local servers");
    assert_eq!(response.body, b"data");
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_initiated_navigations_cannot_reach_local_servers() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::builder()
                .status(StatusCode::FOUND)
                .header("location", "http://127.0.0.1:1/secret")
                .body(Full::new(Bytes::new()))
                .unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let top = Site::parse("http://public.example").unwrap();
    let source = Origin::parse("http://public.example").unwrap();
    let local =
        |path: &str| Url::parse(&format!("http://127.0.0.1:{}/{path}", addr.port())).unwrap();

    // A public page navigating (link or script) or submitting a form to a
    // local server: top-level does not mean trusted here.
    let error = browser
        .fetch(BrowserRequest::document_from(
            top.clone(),
            local("start"),
            &source,
        ))
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");
    let error = browser
        .fetch(BrowserRequest::document_post(
            top.clone(),
            local("form"),
            &source,
            "text/plain",
            b"a=1".to_vec(),
        ))
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");
    assert_eq!(*hits.lock().unwrap(), 0, "the local server was contacted");

    // The same address typed by the user is trusted: it connects (and its
    // redirect to a dead local port then simply fails to connect).
    let typed = browser
        .fetch(BrowserRequest::document_get(top, local("start")))
        .await;
    assert!(matches!(typed, Err(BrowserError::Network(_))), "{typed:?}");
    assert_eq!(
        *hits.lock().unwrap(),
        1,
        "only the user-typed navigation connected"
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_a_site_forgets_its_cached_responses() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::builder()
                .status(StatusCode::OK)
                .header("cache-control", "max-age=3600")
                .body(Full::new(Bytes::from_static(b"ok")))
                .unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let url = Url::parse(&format!("http://localhost:{}/page", addr.port())).unwrap();
    let site = Site::from_url(&url).unwrap();

    browser
        .fetch(BrowserRequest::document_get(site.clone(), url.clone()))
        .await
        .expect("first fetch");
    let second = browser
        .fetch(BrowserRequest::document_get(site.clone(), url.clone()))
        .await
        .expect("second fetch");
    assert!(second.from_cache, "second fetch should come from the cache");
    assert_eq!(*hits.lock().unwrap(), 1);

    browser.clear_cache_site(&site);
    let third = browser
        .fetch(BrowserRequest::document_get(site, url))
        .await
        .expect("third fetch");
    assert!(!third.from_cache, "cleared site must be fetched again");
    assert_eq!(*hits.lock().unwrap(), 2);
    let _ = shutdown.send(());
}

/// Answers the first request with a redirect and lets the rest through: a
/// public server that sends the browser on to a local address, without any
/// real public server existing in the test.
struct RedirectOnce {
    status: u16,
    location: String,
    fired: std::sync::atomic::AtomicBool,
}

impl aegis_network::RequestInterceptor for RedirectOnce {
    fn intercept(
        &self,
        _request: &mut aegis_network::InterceptedRequest,
    ) -> aegis_network::InterceptAction {
        if self.fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
            aegis_network::InterceptAction::Continue
        } else {
            // The agreement header is for CORS callers, whose redirect
            // responses are checked like any other cross-origin answer.
            aegis_network::InterceptAction::Respond(aegis_network::InterceptResponse {
                status: self.status,
                headers: vec![
                    ("location".into(), self.location.clone()),
                    ("access-control-allow-origin".into(), "*".into()),
                ],
                body: Vec::new(),
            })
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirects_from_public_pages_cannot_reach_local_servers() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::new(Full::new(Bytes::from_static(b"secret")))
        }
    })
    .await;
    let local = format!("http://127.0.0.1:{}/secret", addr.port());
    let top = Site::parse("http://public.example").unwrap();
    let source = Origin::parse("http://public.example").unwrap();
    let browser_with_redirect = |status: u16| {
        let storage = Arc::new(Mutex::new(
            StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
        ));
        BrowserNetwork::new_with_interceptor(
            PrivacyConfig::default(),
            NetworkConfig {
                allow_private_network: true,
                ..NetworkConfig::default()
            },
            storage,
            Some(Arc::new(RedirectOnce {
                status,
                location: local.clone(),
                fired: std::sync::atomic::AtomicBool::new(false),
            })),
        )
        .unwrap()
    };

    // A public page navigates; the public server redirects to loopback.
    // The rewritten initiator of the next hop must not launder trust.
    let browser = browser_with_redirect(302);
    let error = browser
        .fetch(BrowserRequest::document_from(
            top.clone(),
            Url::parse("http://public.example/start").unwrap(),
            &source,
        ))
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");

    // A public page submits a form; the answer redirects (307) to loopback.
    let browser = browser_with_redirect(307);
    let error = browser
        .fetch(BrowserRequest::document_post(
            top,
            Url::parse("http://public.example/form").unwrap(),
            &source,
            "text/plain",
            b"a=1".to_vec(),
        ))
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");
    assert_eq!(*hits.lock().unwrap(), 0, "the local server was contacted");
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_a_site_forgets_its_third_party_cache_entries() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::builder()
                .status(StatusCode::OK)
                .header("cache-control", "max-age=3600")
                .header("access-control-allow-origin", "*")
                .body(Full::new(Bytes::from_static(b"ok")))
                .unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    // The top-level site is A; the page origin is B, served by this server.
    // B's response is cached under A's partition, with B as third party.
    let top = Site::parse("http://a.example").unwrap();
    let page_url = Url::parse(&format!("http://127.0.0.1:{}/page", addr.port())).unwrap();
    let page = Origin::from_url(&page_url);
    let site_b = Site::from_url(&page_url).unwrap();
    let target = format!("http://127.0.0.1:{}/any", addr.port());
    let fetch =
        || browser.fetch_for_script(&top, &page, ResourceType::Fetch, script_request(&target));

    fetch().await.expect("first fetch");
    fetch().await.expect("second fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        1,
        "second fetch should come from the cache"
    );
    browser.clear_cache_site(&site_b);
    fetch().await.expect("third fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        2,
        "third-party entry must be forgotten with the site"
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_a_site_forgets_resources_other_pages_fetched() {
    // The common third-party shape: page A (top-level and initiator) loads
    // a resource from B. The cache entry's partition names A twice; only
    // its URL names B. Deleting B must still forget it.
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::builder()
                .status(StatusCode::OK)
                .header("cache-control", "max-age=3600")
                .header("access-control-allow-origin", "*")
                .body(Full::new(Bytes::from_static(b"ok")))
                .unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let page_url = Url::parse(&format!("http://localhost:{}/page", addr.port())).unwrap();
    let page = Origin::from_url(&page_url);
    let top = Site::from_url(&page_url).unwrap();
    let target_url = Url::parse(&format!("http://127.0.0.1:{}/any", addr.port())).unwrap();
    let site_b = Site::from_url(&target_url).unwrap();
    let target = target_url.as_str().to_owned();
    let fetch =
        || browser.fetch_for_script(&top, &page, ResourceType::Fetch, script_request(&target));

    fetch().await.expect("first fetch");
    fetch().await.expect("second fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        1,
        "second fetch should come from the cache"
    );
    browser.clear_cache_site(&Site::parse("http://unrelated.example").unwrap());
    fetch().await.expect("third fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        1,
        "deleting an unrelated site forgets nothing"
    );
    browser.clear_cache_site(&site_b);
    fetch().await.expect("fourth fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        2,
        "B's entry must be forgotten with B, whoever cached it"
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn script_redirects_from_public_pages_cannot_reach_local_servers() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::new(Full::new(Bytes::from_static(b"secret")))
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new_with_interceptor(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
        Some(Arc::new(RedirectOnce {
            status: 302,
            location: format!("http://127.0.0.1:{}/secret", addr.port()),
            fired: std::sync::atomic::AtomicBool::new(false),
        })),
    )
    .unwrap();
    let page = Origin::parse("http://page.example").unwrap();
    let site = Site::parse("http://page.example").unwrap();
    let error = browser
        .fetch_for_script(
            &site,
            &page,
            ResourceType::Fetch,
            script_request("http://public.example/any"),
        )
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");
    assert_eq!(*hits.lock().unwrap(), 0, "the local server was contacted");
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn script_preflights_from_public_pages_cannot_reach_local_servers() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::new(Full::new(Bytes::from_static(b"ok")))
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let page = Origin::parse("http://public.example").unwrap();
    let site = Site::parse("http://public.example").unwrap();
    // A non-simple header makes this a preflighted request: the OPTIONS
    // question itself must already be blocked.
    let request = FetchRequest {
        headers: vec![("x-key".into(), "1".into())],
        ..script_request(&format!("http://127.0.0.1:{}/any", addr.port()))
    };
    let error = browser
        .fetch_for_script(&site, &page, ResourceType::Fetch, request)
        .await;
    assert!(matches!(error, Err(BrowserError::Network(_))), "{error:?}");
    assert_eq!(
        *hits.lock().unwrap(),
        0,
        "the preflight reached the local server"
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preflights_from_local_pages_can_reach_local_servers() {
    // The other direction of the same contract, stated explicitly: a page
    // that is already on the local network may preflight (and the
    // preflighted request may follow) against a local server.
    let methods = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded = Arc::clone(&methods);
    let (addr, shutdown) = spawn_http_server(move |req| {
        let recorded = Arc::clone(&recorded);
        let method = req.method().to_string();
        recorded.lock().unwrap().push(method.clone());
        async move {
            let mut builder = Response::builder().header("access-control-allow-origin", "*");
            if method == "OPTIONS" {
                builder = builder
                    .header("access-control-allow-headers", "X-Key")
                    .header("access-control-allow-methods", "GET");
            }
            builder.body(Full::new(Bytes::from_static(b"ok"))).unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
    )
    .unwrap();
    let page = Origin::parse("http://localhost").unwrap();
    let site = Site::parse("http://localhost").unwrap();
    let request = FetchRequest {
        headers: vec![("x-key".into(), "1".into())],
        ..script_request(&format!("http://127.0.0.1:{}/any", addr.port()))
    };
    let response = browser
        .fetch_for_script(&site, &page, ResourceType::Fetch, request)
        .await
        .expect("local page may preflight local servers");
    assert_eq!(response.body, b"ok");
    assert_eq!(
        *methods.lock().unwrap(),
        vec!["OPTIONS".to_owned(), "GET".to_owned()]
    );
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn script_redirects_from_local_pages_can_reach_local_servers() {
    let hits = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        async move {
            *counted.lock().unwrap() += 1;
            Response::builder()
                .header("access-control-allow-origin", "*")
                .body(Full::new(Bytes::from_static(b"secret")))
                .unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = BrowserNetwork::new_with_interceptor(
        PrivacyConfig::default(),
        NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        },
        storage,
        Some(Arc::new(RedirectOnce {
            status: 302,
            location: format!("http://127.0.0.1:{}/secret", addr.port()),
            fired: std::sync::atomic::AtomicBool::new(false),
        })),
    )
    .unwrap();
    // The public server's redirect to loopback keeps the trust of the
    // page that started the fetch: a local page may follow it.
    let page = Origin::parse("http://localhost").unwrap();
    let site = Site::parse("http://localhost").unwrap();
    let response = browser
        .fetch_for_script(
            &site,
            &page,
            ResourceType::Fetch,
            script_request("http://public.example/any"),
        )
        .await
        .expect("local page may follow a redirect to a local server");
    assert!(response.is_redirected);
    assert_eq!(response.body, b"secret");
    assert_eq!(*hits.lock().unwrap(), 1);
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn responses_in_flight_when_a_site_is_cleared_are_not_cached() {
    let hits = Arc::new(Mutex::new(0_u32));
    let (arrived_tx, arrived_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<()>();
    let arrived_slot = Arc::new(Mutex::new(Some(arrived_tx)));
    let release_slot = Arc::new(Mutex::new(Some(release_rx)));
    let counted = Arc::clone(&hits);
    let (addr, shutdown) = spawn_http_server(move |_req| {
        let counted = Arc::clone(&counted);
        let arrived_slot = Arc::clone(&arrived_slot);
        let release_slot = Arc::clone(&release_slot);
        async move {
            let is_first = {
                let mut hits = counted.lock().unwrap();
                *hits += 1;
                *hits == 1
            };
            if is_first {
                // Take the receivers in their own scopes so no lock guard
                // is held across the await below.
                let arrived = arrived_slot.lock().unwrap().take();
                if let Some(arrived) = arrived {
                    let _ = arrived.send(());
                }
                let release = release_slot.lock().unwrap().take();
                if let Some(release) = release {
                    let _ = release.await;
                }
            }
            Response::builder()
                .header("cache-control", "max-age=3600")
                .header("access-control-allow-origin", "*")
                .body(Full::new(Bytes::from_static(b"ok")))
                .unwrap()
        }
    })
    .await;
    let storage = Arc::new(Mutex::new(
        StorageService::open(StorageConfig::new(":memory:")).expect("storage"),
    ));
    let browser = Arc::new(
        BrowserNetwork::new(
            PrivacyConfig::default(),
            NetworkConfig {
                allow_private_network: true,
                ..NetworkConfig::default()
            },
            storage,
        )
        .unwrap(),
    );
    let page_url = Url::parse(&format!("http://localhost:{}/page", addr.port())).unwrap();
    let page = Origin::from_url(&page_url);
    let top = Site::from_url(&page_url).unwrap();
    let target_url = Url::parse(&format!("http://127.0.0.1:{}/any", addr.port())).unwrap();
    let site_b = Site::from_url(&target_url).unwrap();
    let target = target_url.as_str().to_owned();

    // Start a fetch whose response is held at the server, clear the
    // target site while it is in flight, then let the response land.
    let in_flight = {
        let browser = Arc::clone(&browser);
        let top = top.clone();
        let page = page.clone();
        let target = target.clone();
        tokio::spawn(async move {
            browser
                .fetch_for_script(&top, &page, ResourceType::Fetch, script_request(&target))
                .await
        })
    };
    arrived_rx.await.expect("the server saw the request");
    browser.clear_cache_site(&site_b);
    release_tx.send(()).expect("release the response");
    let response = in_flight
        .await
        .expect("the request task")
        .expect("the in-flight fetch still completes for its caller");
    assert_eq!(response.body, b"ok");
    assert_eq!(*hits.lock().unwrap(), 1);

    // The landed response must not have been stored: the next fetch goes
    // to the network again, and that (post-clear) one may cache.
    browser
        .fetch_for_script(&top, &page, ResourceType::Fetch, script_request(&target))
        .await
        .expect("second fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        2,
        "the in-flight response was cached despite the clear"
    );
    browser
        .fetch_for_script(&top, &page, ResourceType::Fetch, script_request(&target))
        .await
        .expect("third fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        2,
        "a response to a post-clear request should be cached again"
    );
    let _ = shutdown.send(());
}
