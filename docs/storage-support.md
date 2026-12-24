# Storage Support (Phase 5 / M5, in progress)

This document records the implemented subset of `aegis-storage`.

## Scope

`aegis-storage` is the browser-owned persistent storage service. It stores
partitioned cookies, localStorage, the history, permission decisions, and local
privacy events in a per-profile SQLite database. Renderers/network do not open the
database: pages ask the browser over IPC (`aegis-page/src/site_data.rs`), which
chooses the partition by itself.

## Implemented

- **FR-STORAGE-004 Storage partitioning**: data is keyed by
  `StoragePartitionKey { top_level_site, origin }`. Opaque origins are rejected
  for persistent storage.
- **Profiles**: `StorageService::open_profile` uses a directory that only the user can
  read (0700, files 0600), and locks it against a second browser.
- **FR-STORAGE-002 LocalStorage**: `set/get/remove/keys/clear` per partition, at most
  32 MiB for all origins of a site. A version number tells whether something changed.
- **FR-STORAGE-001 Cookie storage**: partitioned cookie jar with
  `set_cookie`/`cookies_for_url`/`delete_cookie`.
  - The origins of a site share a partition. Cookies without a `Domain` go only to the
    host that set them; a `Domain` can be no wider than the site.
  - Path matching, and expiry after at most 400 days, or 7 days for cookies of scripts.
  - `Secure` cookies are only stored and returned for `https://` and this computer.
  - `__Secure-` and `__Host-` names, at most 4096 bytes for each cookie and 180 cookies
    for each partition. The oldest go first.
  - `HttpOnly` cookies can be excluded from JS-visible reads.
  - `SameSite` attribute stored (`Lax`/`Strict`/`None`); `SameSite=None`
    requires `Secure`.
  - `CookieInput::parse_set_cookie` parses common `Set-Cookie` attributes
    (`Domain`, `Path`, `Secure`, `HttpOnly`, `SameSite`, `Max-Age`, `Expires`).
  - `cookies_for_url_with_context` evaluates SameSite using
    `CookieRequestContext` (cross-site subresource blocked for Lax/Strict; Lax
    allowed for safe top-level cross-site navigation). A form that another site
    sends with POST gets neither.
  - `set_script_cookie` for `document.cookie`: scripts cannot set, change, or read
    `HttpOnly` cookies.
- **History**: each address once with its last visit, at most 90 days and 20,000
  addresses. `record_visit`, `name_visit`, `history` (search), `delete_visit`.
- **Sessions**: `end_session` deletes cookies without an end, privacy events, and
  what is too old. It also runs when a profile is opened.
- **FR-STORAGE-005 Site-specific deletion**: `delete_partition`,
  `delete_site_data` (all partitions/permissions/history/events for a top-level
  site), and `clear_all`. `sites` lists what each site has. SQLite overwrites deleted data
  (`secure_delete`), and the write-ahead log is emptied.
- **FR-STORAGE-006 Profile isolation**: each profile uses its own DB path/config;
  no shared connection/state.
- **Permissions (foundation for FR-PRIVACY-020..026)**: store/read permission
  decisions keyed by `(top_level_site, origin, permission)` with optional expiry.
- **Privacy events (foundation for FR-PRIVACY-007)**: local metadata-only event
  records (`record_privacy_event`, count).
- **Choices for single sites**: `site_settings` and `set_site_settings` keep whether
  a site may use JavaScript and cookies, and whether trackers are blocked. They are
  rows of `permissions` whose origin is the site itself. What is as usual is not
  stored. `site_usage` tells what one site has. `delete_stored_data` only deletes
  what the site stored, `delete_site_data` also the history and the choices.
- **Corruption handling**: schema versioned with `PRAGMA user_version`; corrupt
  / non-database files are quarantined (`*.corrupt-<ts>`) and recreated. `quick_check`
  runs at the start. `clear_all` deletes the quarantined files too.

## Schema

Version 2. Tables: `meta`, `partitions`, `cookies`, `local_storage`, `permissions`,
`history`, `privacy_events`. Foreign keys are enabled; partition rows cascade to cookies
and localStorage.

## Limits / known gaps

- **FR-STORAGE-003 Cache storage foundation**: not implemented yet (network has
  an in-memory cache; persistent cache metadata/storage is pending).
- **FR-STORAGE-007 Persistent storage encryption strategy**: not implemented.
  MVP relies on OS file permissions; schema keeps `key_id` for future per-
  partition DEK/crypto-erasure.
- Network integration is adapter-based (`aegis-network::CookieStore` hook);
  no direct storage DB access from the network crate.
- `aegis-browser` provides an initial `StorageCookieStore` adapter and
  `BrowserNetwork` coordinator (privacy decision -> authorized network request
  -> cookie attach/store, controlled GET/HEAD redirect follow-up with policy
  re-check, HTTPS-downgrade block). After a form was sent with POST, 301, 302, and
  303 lead to a GET, and 307 and 308 send the form again. This is library glue, not a running browser
  process.
- Open tabs are not saved.
- `StorageService` is a synchronous library API without a thread of its own.
- Migrations make no backup yet: version 1 was never written to a disk by a browser.

## Verification

- `RUSTUP_TOOLCHAIN=stable cargo test -p aegis-storage`
- Included in `cargo test --workspace` and `scripts/check_deps.py`.
