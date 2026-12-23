# Privacy Support (Phase 5 / M5, in progress)

This document records the implemented subset of `aegis-privacy`.

## Scope

`aegis-privacy` is the browser-side Policy Decision Point (PDP). It evaluates a
`RequestContext` and returns a `PolicyDecision` (`Allow` with
`RequestAuthorization`, or `Block` with reason). It performs no network I/O and
owns no storage.

## Implemented

- **FR-PRIVACY-002 tracker domain classification (minimal):** configurable
  tracker-domain set with exact/suffix host matching.
- **FR-PRIVACY-001/003 tracker/request blocking:** tracker matches return
  `Block(Tracker)`.
- **FR-PRIVACY-006 mixed-content protection (active baseline):** secure
  top-level sites block insecure `http` active resource types (script,
  stylesheet, document/fetch/xhr/other). Passive-image handling can be tightened
  by policy mode later.
- **FR-PRIVACY-005 referrer minimization policy selection:** authorization
  carries configured `ReferrerPolicy` (default
  `strict-origin-when-cross-origin`).
- **FR-PRIVACY-004 third-party cookie restriction (policy signal):** third-party
  requests get `CredentialMode::Omit` and header policy reflects that.
- **FR-PRIVACY-012 partition boundary in authorization:** allowed requests carry
  `StoragePartitionKey` and `CachePartitionKey`.
- Invalid schemes are blocked (`file:`, etc.).
- **FR-PRIVACY-007 privacy event logging (blocked requests only):**
  `aegis-browser` records each blocked request locally with the block reason and
  the target origin. Userinfo, path, query, and fragment are never stored.
- `aegis-browser` drops caller-supplied `Authorization`, `Cookie`, and
  `Proxy-Authorization` headers when it follows a cross-origin redirect.

## Not implemented yet

- Blocklist packaging/update/signature flow.
- User per-site exceptions and privacy modes (Standard/Strict UI).
- Full mixed-content classification matrix (passive display vs active, upgrades).
- Request interception wiring in browser/network process lifecycle.
- Fingerprinting resistance (FR-PRIVACY-013..019).
- Permission prompt workflow (FR-PRIVACY-020..026) beyond storage primitives.
- Privacy event UI (`about:privacy`).

## Verification

- `RUSTUP_TOOLCHAIN=stable cargo test -p aegis-privacy`
