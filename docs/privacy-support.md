# Privacy Support (Phase 5 / M5, in progress)

This document records the implemented subset of `aegis-privacy`.

## Scope

`aegis-privacy` is the browser-side Policy Decision Point (PDP). It evaluates a
`RequestContext` and returns a `PolicyDecision` (`Allow` with
`RequestAuthorization`, or `Block` with reason). It performs no network I/O and
owns no storage.

## Implemented

- **FR-PRIVACY-002 tracker domain classification:** `TrackerList` with a bundled
  list of common trackers (`crates/aegis-privacy/src/trackers.txt`), to which users
  can add domains and exceptions. A rule counts for subdomains; the rule of the
  closest domain decides. Some rules only cover a path, such as the pixel of a
  social network, so that its other features work.
- **FR-PRIVACY-001/003 tracker/request blocking:** requests of a page to a tracker
  on another site return `Block(Tracker)` before any DNS query. This includes
  redirects. Visits to the site of a tracker are not blocked.
- **Filter lists (network rules):** `FilterList` parses the network-rule subset
  of EasyList/uBlock syntax (`||host^`, `||host/path`, `@@` exceptions,
  `$third-party`, `$domain=`, `$script`/`$image`/..., `$important`) and returns
  parse stats. A matching rule returns `Block(Filter)` before any DNS query,
  including on the page's own domain (first-party ad servers are what the lists
  are for); a top-level navigation is never filtered. Rules are indexed by
  host, so matching does not scan the whole list per request. A rule whose
  pattern or `$` options the parser does not implement is rejected whole
  (counted as unsupported), never widened into a plain block. Cosmetic rules
  (`##`/`#@#`) and scriptlets are counted and skipped, not applied. Nothing
  downloads or updates a list by itself. A `Session` loads the small bundled
  list by default; embedders supply their own text instead
  (`SessionOptions::filters`, or `PrivacyConfig::with_filter_text`).
- **FR-PRIVACY-006 mixed-content protection (active baseline):** secure
  top-level sites block insecure `http` active resource types (script,
  stylesheet, document/fetch/xhr/other). Passive-image handling can be tightened
  by policy mode later.
- **FR-PRIVACY-005 referrer minimization policy selection:** authorization
  carries configured `ReferrerPolicy` (default
  `strict-origin-when-cross-origin`).
- **FR-PRIVACY-004 third-party cookie restriction (policy signal):** third-party
  requests get `CredentialMode::Omit` and header policy reflects that.
- **Choices for single sites:** a `RequestContext` carries the `SiteSettings` of the
  top-level site. Without tracker blocking (the site panel's "Block trackers and
  ads"), trackers and filter rules do not block, but requests still go without cookies.
  Without cookies, no request of the site sends or stores any. `aegis-browser` reads
  the settings for each request, and fails if it cannot. They never weaken security
  rules such as the one for mixed content. JavaScript is turned off in two places: the
  page process does not run it, and the main process does not load it, whatever the
  page process says.
- **FR-PRIVACY-020..026 permission manager:** decisions are stored per
  (top-level site, origin, permission) with optional expiry; expired decisions
  count as absent and the default is deny. The desktop site panel grants and
  revokes camera, microphone, location, notifications, and clipboard access
  for the page's origin (`Session::grant_permission` / `revoke_permission`).
  Panel grants either keep applying until revoked or expire after 24 hours
  ("Allow for a day"); the API sets any expiry. Grants ride along when a page
  loads and are re-read before every interaction, so revoking takes effect on
  an open page at its next interaction, without a reload. Without a grant a
  page is refused at once, in the way the standards define, and the browser
  window tells the user (`docs/desktop-support.md`). With a grant the page
  learns "unavailable" instead of "denied": there is still no device behind
  these permissions, so `getUserMedia` rejects with `NotFoundError`,
  geolocation answers `POSITION_UNAVAILABLE`, and `Notification.permission`
  reports the stored decision. There is no prompt on first ask.
- **FR-PRIVACY-012 partition boundary in authorization:** allowed requests carry
  `StoragePartitionKey` and `CachePartitionKey`.
- Invalid schemes are blocked (`file:`, etc.).
- **FR-PRIVACY-007 privacy event logging (blocked requests only):**
  `aegis-browser` records each blocked request locally with the block reason and
  the target origin. Userinfo, path, query, and fragment are never stored.
- `aegis-browser` drops caller-supplied `Authorization`, `Cookie`, and
  `Proxy-Authorization` headers when it follows a cross-origin redirect.
- **Request interception in the lifecycle:** an embedder can install a
  `RequestInterceptor` on the session (`Session::new_with_interceptor`); it
  sees every navigation and subresource request after the policy decision and
  may replace the answer. Policy blocking stays first: an interceptor cannot
  resurrect a request the policy blocked.

## Not implemented yet

- Blocklist update/signature flow, and applying cosmetic rules or scriptlets
  from filter lists (they are parsed and counted only). The bundled list is
  small and written by hand. It does not find trackers behind a subdomain of
  the page itself (CNAME cloaking), or scripts of the page that send data to
  its own server.
- Privacy modes (Standard/Strict UI).
- Full mixed-content classification matrix (passive display vs active, upgrades).
- Fingerprinting resistance beyond the current mitigations (FR-PRIVACY-013..019):
  `canvas.getContext()` returns `null`, the `navigator` surface is uniform,
  and time is UTC, with an exposure test in `aegis-webapi`. A formal privacy
  profile (WebGL parameter surface, deeper font/sensor limits) is still open.
- Device backends behind the granted permissions (camera, microphone,
  geolocation, notifications, clipboard), and a prompt when a page first asks.
- Privacy event UI (`about:privacy`).
- Storage encryption at rest (see `docs/storage-support.md`).

## Verification

- `RUSTUP_TOOLCHAIN=stable cargo test -p aegis-privacy`
- `python3 scripts/check_trackers.py` checks the format of the list, and with `--dns`
  whether the domains still exist.
