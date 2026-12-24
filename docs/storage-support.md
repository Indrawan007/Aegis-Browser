# Storage Support (Phase 5 / M5, in progress)

This document records the implemented subset of `aegis-storage`.

## Scope

`aegis-storage` is the browser-owned persistent storage service. It stores
partitioned cookies, localStorage, permission decisions, and local privacy
events in a per-profile SQLite database. Renderers/network must not open the
database directly; access is intended to go through browser-mediated IPC.

## Implemented

- **FR-STORAGE-004 Storage partitioning**: data is keyed by
  `StoragePartitionKey { top_level_site, origin }`. Opaque origins are rejected
  for persistent storage.
- **FR-STORAGE-002 LocalStorage**: `set/get/remove/keys/clear` per partition.
- **FR-STORAGE-001 Cookie storage**: partitioned cookie jar with
  `set_cookie`/`cookies_for_url`/`delete_cookie`.
  - Domain matching (exact / dot-domain suffix), path matching, expiry.
  - `Secure` cookies are not returned for `http://` requests.
  - `HttpOnly` cookies can be excluded from JS-visible reads.
  - `SameSite` attribute stored (`Lax`/`Strict`/`None`); `SameSite=None`
    requires `Secure`.
  - `CookieInput::parse_set_cookie` parses common `Set-Cookie` attributes
    (`Domain`, `Path`, `Secure`, `HttpOnly`, `SameSite`, `Max-Age`; `Expires`
    ignored when `Max-Age` is present/no RFC-date parser yet).
  - `cookies_for_url_with_context` evaluates SameSite using
    `CookieRequestContext` (cross-site subresource blocked for Lax/Strict; Lax
    allowed for safe top-level cross-site navigation). A form that another site
    sends with POST gets neither.
- **FR-STORAGE-005 Site-specific deletion**: `delete_partition`,
  `delete_site_data` (all partitions/permissions/events for a top-level site),
  and `clear_all`.
- **FR-STORAGE-006 Profile isolation**: each profile uses its own DB path/config;
  no shared connection/state.
- **Permissions (foundation for FR-PRIVACY-020..026)**: store/read permission
  decisions keyed by `(top_level_site, origin, permission)` with optional expiry.
- **Privacy events (foundation for FR-PRIVACY-007)**: local metadata-only event
  records (`record_privacy_event`, count).
- **Corruption handling**: schema versioned with `PRAGMA user_version`; corrupt
  / non-database files are quarantined (`*.corrupt-<ts>`) and recreated.

## Schema

Tables: `meta`, `partitions`, `cookies`, `local_storage`, `permissions`,
`privacy_events`. Foreign keys are enabled; partition rows cascade to cookies
and localStorage.

## Limits / known gaps

- **FR-STORAGE-003 Cache storage foundation**: not implemented yet (network has
  an in-memory cache; persistent cache metadata/storage is pending).
- **FR-STORAGE-007 Persistent storage encryption strategy**: not implemented.
  MVP relies on OS file permissions; schema keeps `key_id` for future per-
  partition DEK/crypto-erasure.
- `CookieInput::parse_set_cookie` and `apply_response_headers`/`cookie_header_for_url`
  provide basic HTTP header integration points; full RFC6265 date parsing,
  ordering/limits, and browser-level request-context wiring remain pending.
- Network integration is adapter-based (`aegis-network::CookieStore` hook);
  no direct storage DB access from the network crate.
- `aegis-browser` provides an initial `StorageCookieStore` adapter and
  `BrowserNetwork` coordinator (privacy decision -> authorized network request
  -> cookie attach/store, controlled GET/HEAD redirect follow-up with policy
  re-check, HTTPS-downgrade block). After a form was sent with POST, 301, 302, and
  303 lead to a GET, and 307 and 308 send the form again. This is library glue, not a running browser
  process.
- No history/session DB API yet (schema slots planned by architecture).
- No IPC/storage-service thread wrapper yet; `StorageService` is a synchronous
  library API.
- No quota enforcement.

## Verification

- `RUSTUP_TOOLCHAIN=stable cargo test -p aegis-storage`
- Included in `cargo test --workspace` and `scripts/check_deps.py`.
