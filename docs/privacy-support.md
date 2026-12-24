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
  top-level site. Without tracker blocking, trackers load, but still without cookies.
  Without cookies, no request of the site sends or stores any. `aegis-browser` reads
  the settings for each request, and fails if it cannot. They never weaken security
  rules such as the one for mixed content. JavaScript is turned off in two places: the
  page process does not run it, and the main process does not load it, whatever the
  page process says.
- **FR-PRIVACY-020..024 (refusal):** pages get no camera, microphone, location,
  notifications, or clipboard. They learn it at once, in the way the standards define,
  and the browser window tells the user (`docs/desktop-support.md`).
- **FR-PRIVACY-012 partition boundary in authorization:** allowed requests carry
  `StoragePartitionKey` and `CachePartitionKey`.
- Invalid schemes are blocked (`file:`, etc.).
- **FR-PRIVACY-007 privacy event logging (blocked requests only):**
  `aegis-browser` records each blocked request locally with the block reason and
  the target origin. Userinfo, path, query, and fragment are never stored.
- `aegis-browser` drops caller-supplied `Authorization`, `Cookie`, and
  `Proxy-Authorization` headers when it follows a cross-origin redirect.

## Not implemented yet

- Blocklist update/signature flow. The bundled list is small and written by hand.
  It does not find trackers behind a subdomain of the page itself (CNAME cloaking),
  or scripts of the page that send data to its own server.
- Privacy modes (Standard/Strict UI).
- Full mixed-content classification matrix (passive display vs active, upgrades).
- Request interception wiring in browser/network process lifecycle.
- Fingerprinting resistance (FR-PRIVACY-013..019).
- Asking the user for permissions (FR-PRIVACY-020..026). Everything is refused.
- Privacy event UI (`about:privacy`).

## Verification

- `RUSTUP_TOOLCHAIN=stable cargo test -p aegis-privacy`
- `python3 scripts/check_trackers.py` checks the format of the list, and with `--dns`
  whether the domains still exist.
