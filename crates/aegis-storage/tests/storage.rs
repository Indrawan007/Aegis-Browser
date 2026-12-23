use aegis_core::{Origin, Site, StoragePartitionKey, UnixMillis};
use aegis_storage::{
    CookieInput, CookieRequestContext, SameSite, StorageConfig, StorageError, StorageService,
};
use url::Url;

fn partition(top: &str, origin: &str) -> StoragePartitionKey {
    StoragePartitionKey::new(
        Site::parse(top).expect("site"),
        Origin::parse(origin).expect("origin"),
    )
}

#[test]
fn local_storage_is_partitioned_by_top_level_site_and_origin() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");

    let a = partition("https://news.example", "https://tracker.example");
    let b = partition("https://shop.example", "https://tracker.example");
    let c = partition("https://news.example", "https://other.example");

    store.local_storage_set(&a, "k", b"v1").expect("set a");
    store.local_storage_set(&b, "k", b"v2").expect("set b");
    store.local_storage_set(&c, "k", b"v3").expect("set c");

    assert_eq!(
        store.local_storage_get(&a, "k").unwrap(),
        Some(b"v1".into())
    );
    assert_eq!(
        store.local_storage_get(&b, "k").unwrap(),
        Some(b"v2".into())
    );
    assert_eq!(
        store.local_storage_get(&c, "k").unwrap(),
        Some(b"v3".into())
    );

    assert!(store.local_storage_remove(&a, "k").unwrap());
    assert_eq!(store.local_storage_get(&a, "k").unwrap(), None);
    assert_eq!(
        store.local_storage_get(&b, "k").unwrap(),
        Some(b"v2".into())
    );
}

#[test]
fn opaque_origin_is_rejected_for_persistent_storage() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");
    let opaque = partition("https://example.com", "null");
    let err = store.local_storage_set(&opaque, "k", b"v").unwrap_err();
    assert!(matches!(err, StorageError::OpaquePartition));
}

#[test]
fn cookies_respect_domain_path_secure_httponly_and_expiry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");
    let p = partition("https://example.com", "https://example.com");
    let now = UnixMillis(1_000);

    let https = Url::parse("https://www.example.com/app/index.html").unwrap();
    store
        .set_cookie(
            &p,
            &https,
            &CookieInput {
                name: "sid".into(),
                value: "secret".into(),
                domain: Some("example.com".into()),
                path: Some("/app".into()),
                expires_at: Some(UnixMillis(2_000)),
                secure: true,
                http_only: true,
                same_site: SameSite::Lax,
            },
            now,
        )
        .expect("set cookie");

    let http = Url::parse("http://www.example.com/app/index.html").unwrap();
    let js_visible = store.cookies_for_url(&p, &https, false, now).unwrap();
    assert!(
        js_visible.is_empty(),
        "HttpOnly cookie must not be visible to JS"
    );
    let http_visible = store.cookies_for_url(&p, &http, true, now).unwrap();
    assert!(
        http_visible.is_empty(),
        "Secure cookie must not be sent over HTTP"
    );
    let https_visible = store.cookies_for_url(&p, &https, true, now).unwrap();
    assert_eq!(https_visible.len(), 1);
    assert_eq!(https_visible[0].name, "sid");
    assert_eq!(https_visible[0].value, "secret");

    let other_path = Url::parse("https://www.example.com/other").unwrap();
    assert!(
        store
            .cookies_for_url(&p, &other_path, true, now)
            .unwrap()
            .is_empty()
    );

    let expired = store
        .cookies_for_url(&p, &https, true, UnixMillis(3_000))
        .unwrap();
    assert!(expired.is_empty());
}

#[test]
fn delete_site_data_removes_partitions_cookies_localstorage_permissions_and_events() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");
    let site_a = Site::parse("https://a.example").unwrap();
    let site_b = Site::parse("https://b.example").unwrap();
    let p_a = StoragePartitionKey::new(site_a.clone(), Origin::parse("https://a.example").unwrap());
    let p_b = StoragePartitionKey::new(site_b.clone(), Origin::parse("https://b.example").unwrap());

    store.local_storage_set(&p_a, "k", b"1").unwrap();
    store.local_storage_set(&p_b, "k", b"2").unwrap();
    store
        .set_cookie(
            &p_a,
            &Url::parse("https://a.example/").unwrap(),
            &CookieInput {
                name: "a".into(),
                value: "1".into(),
                domain: None,
                path: Some("/".into()),
                expires_at: None,
                secure: false,
                http_only: false,
                same_site: SameSite::Lax,
            },
            UnixMillis(1),
        )
        .unwrap();
    store
        .set_permission(&site_a, &p_a.origin, "notifications", "granted", None)
        .unwrap();
    store
        .record_privacy_event(
            UnixMillis(1),
            "tracker_blocked",
            Some(&site_a),
            Some(&p_a.origin),
            "example",
        )
        .unwrap();
    let perm = store
        .get_permission(&site_a, &p_a.origin, "notifications", UnixMillis(10))
        .unwrap();
    assert_eq!(perm.as_ref().map(|(s, _)| s.as_str()), Some("granted"));

    store.delete_site_data(&site_a).unwrap();

    assert_eq!(store.local_storage_get(&p_a, "k").unwrap(), None);
    assert_eq!(
        store.local_storage_get(&p_b, "k").unwrap(),
        Some(b"2".into())
    );
    assert_eq!(store.partition_count_for_site(&site_a).unwrap(), 0);
    assert_eq!(store.partition_count_for_site(&site_b).unwrap(), 1);
    assert_eq!(store.privacy_event_count().unwrap(), 0);
}

#[test]
fn permission_expiry_and_clear_all_work() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");
    let site = Site::parse("https://example.com").unwrap();
    let origin = Origin::parse("https://example.com").unwrap();
    store
        .set_permission(&site, &origin, "camera", "granted", Some(UnixMillis(100)))
        .unwrap();
    assert!(
        store
            .get_permission(&site, &origin, "camera", UnixMillis(99))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .get_permission(&site, &origin, "camera", UnixMillis(100))
            .unwrap()
            .is_none()
    );

    let p = StoragePartitionKey::new(site.clone(), origin.clone());
    store.local_storage_set(&p, "k", b"v").unwrap();
    store.clear_all().unwrap();
    assert_eq!(store.local_storage_get(&p, "k").unwrap(), None);
    assert_eq!(store.privacy_event_count().unwrap(), 0);
}

#[test]
fn set_cookie_parses_header_and_samesite_blocks_cross_site_subresource() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");
    let now = UnixMillis(10_000);
    let top = Site::parse("https://news.example").unwrap();
    let third = partition("https://news.example", "https://tracker.example");
    let url = Url::parse("https://tracker.example/collect").unwrap();

    let lax = CookieInput::parse_set_cookie("lax=1; Path=/; SameSite=Lax", now).unwrap();
    let strict = CookieInput::parse_set_cookie("strict=1; Path=/; SameSite=Strict", now).unwrap();
    let none = CookieInput::parse_set_cookie("none=1; Path=/; Secure; SameSite=None", now).unwrap();
    store.set_cookie(&third, &url, &lax, now).unwrap();
    store.set_cookie(&third, &url, &strict, now).unwrap();
    store.set_cookie(&third, &url, &none, now).unwrap();

    // Cross-site subresource (third-party partition) should only include SameSite=None.
    let got = store
        .cookies_for_url_with_context(
            &third,
            &url,
            true,
            now,
            CookieRequestContext::cross_site_subresource(),
        )
        .unwrap();
    let names: Vec<_> = got.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["none"]);

    // Cross-site top-level safe navigation allows Lax+None.
    let got_nav = store
        .cookies_for_url_with_context(
            &third,
            &url,
            true,
            now,
            CookieRequestContext::cross_site_navigation(),
        )
        .unwrap();
    let mut names: Vec<_> = got_nav.iter().map(|c| c.name.clone()).collect();
    names.sort();
    assert_eq!(names, vec!["lax".to_string(), "none".to_string()]);

    // First-party context allows all.
    let first = StoragePartitionKey::new(top, Origin::parse("https://news.example").unwrap());
    let first_url = Url::parse("https://news.example/").unwrap();
    store
        .set_cookie(
            &first,
            &first_url,
            &CookieInput::parse_set_cookie("fp=1; Path=/; SameSite=Strict", now).unwrap(),
            now,
        )
        .unwrap();
    let got_first = store
        .cookies_for_url(&first, &first_url, true, now)
        .unwrap();
    assert_eq!(got_first[0].name, "fp");
}

#[test]
fn cookie_header_and_set_cookie_headers_roundtrip() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store =
        StorageService::open(StorageConfig::new(dir.path().join("profile.db"))).expect("open");
    let now = UnixMillis(5_000);
    let p = partition("https://example.com", "https://example.com");
    let url = Url::parse("https://example.com/app/").unwrap();
    let headers = vec![
        "a=1; Path=/; Secure; SameSite=Lax".to_owned(),
        "b=2; Path=/app; HttpOnly; SameSite=Strict".to_owned(),
        "bad".to_owned(),
    ];
    let stored = store
        .apply_set_cookie_headers(&p, &url, &headers, now)
        .unwrap();
    assert_eq!(stored, 2);

    let js = store
        .cookie_header_for_url(&p, &url, false, now, CookieRequestContext::same_site())
        .unwrap()
        .unwrap_or_default();
    assert!(js.contains("a=1"));
    assert!(!js.contains("b=2"));

    let http = store
        .cookie_header_for_url(&p, &url, true, now, CookieRequestContext::same_site())
        .unwrap()
        .unwrap();
    assert!(http.contains("a=1"));
    assert!(http.contains("b=2"));

    // expiry cleanup: Max-Age=0 causes deletion on set.
    let expired_headers = vec!["old=1; Path=/; Max-Age=0".to_owned()];
    store
        .apply_set_cookie_headers(&p, &url, &expired_headers, now)
        .unwrap();
    let header = store
        .cookie_header_for_url(&p, &url, true, now, CookieRequestContext::same_site())
        .unwrap()
        .unwrap_or_default();
    assert!(!header.contains("old=1"));

    // apply_response_headers filters only Set-Cookie
    let response_headers = vec![
        ("content-type".to_owned(), "text/html".to_owned()),
        (
            "set-cookie".to_owned(),
            "c=3; Path=/; SameSite=Lax".to_owned(),
        ),
    ];
    let stored2 = store
        .apply_response_headers(&p, &url, &response_headers, now)
        .unwrap();
    assert_eq!(stored2, 1);
}

#[test]
fn corrupt_database_is_quarantined_and_recreated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("profile.db");
    std::fs::write(&db, b"not a sqlite database").expect("write corrupt");

    let store = StorageService::open(StorageConfig::new(&db)).expect("open should recover");
    let p = partition("https://example.com", "https://example.com");
    store.local_storage_set(&p, "k", b"v").unwrap();
    assert_eq!(store.local_storage_get(&p, "k").unwrap(), Some(b"v".into()));

    let quarantined = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().contains(".corrupt-"));
    assert!(quarantined, "corrupt db should be quarantined");
}
