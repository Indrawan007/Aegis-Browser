# Network Support (Phase 4 / M4)

This document records the implemented subset of `aegis-network`.

## Scope

`aegis-network` is the HTTP/HTTPS resource-loading library used by the network
process role. It uses Hyper + Rustls and enforces browser-issued request
authorization before sending bytes.

## Implemented (FR-NET)

- **FR-NET-001 HTTP/1.1**: enabled through hyper/hyper-util client.
- **FR-NET-002 HTTP/2**: enabled for HTTPS ALPN (`h2`) and HTTP/2-capable
  connections through hyper-rustls/hyper client config.
- **FR-NET-003 HTTPS**: HTTPS requests via hyper-rustls.
- **FR-NET-004 TLS certificate validation**: Rustls validation with selectable
  trust mode (`System`, `Bundled` Mozilla roots, or `Custom` DER roots for
  tests/enterprise policy). Invalid certificates fail with `NetworkError::TlsValidation`.
- **FR-NET-005 DNS resolution**: system resolver via hyper-util `GaiResolver`.
- **FR-NET-006 DNS-over-HTTPS option**: optional RFC 8484 DoH resolver
  (`application/dns-message`, A/AAAA queries) when `NetworkConfig::doh` is set.
  DoH endpoint must be HTTPS; endpoint bootstrap addresses can be supplied to
  avoid resolving the resolver hostname through the same resolver.
- **FR-NET-007 Redirect handling**: redirect responses are detected and
  returned as `RedirectInfo`; the client does **not** follow redirects.
  HTTPS->HTTP downgrades are flagged (`https_downgrade = true`).
- **FR-NET-008 Resource loading**: GET/HEAD/POST/PUT/DELETE/OPTIONS/PATCH and
  other methods (except CONNECT/TRACE) with bounded response body/header sizes.
- **Compressed bodies**: `gzip` and `deflate` responses are decoded, also from
  servers that compress without being asked. Every request sends
  `Accept-Encoding: gzip, deflate`, or `identity` when it asks for a `Range`.
- **FR-NET-009 Request interception**: `RequestInterceptor` can continue
  (after re-sanitizing mutated headers), block, or synthesize a local response.
- **FR-NET-010 Network policy integration**: every request requires
  `RequestAuthorization`; expired authorizations and unsupported schemes are
  rejected. Header policy is applied (referrer policy, credential mode,
  removed headers, sensitive hop-by-hop stripping, controlled User-Agent).

## Cache

- In-memory response cache, enabled by default.
- Partition key is `RequestAuthorization.cache_key` (same storage partition
  boundary as core policy model).
- Cache varies by URL, partition, and selected request header values listed in
  response `Vary`.
- Only explicit `Cache-Control: max-age > 0` responses are cached; `no-store`,
  `no-cache`, `max-age=0`, and `Vary: *` are not cached.
- `clear_cache`, `clear_cache_partition`, and `clear_cache_site` are provided.

## Limits / safety

- Connect/response/body timeouts are configured and enforced.
- Response body and header count are bounded. The body limit counts before and after
  decompression.
- URLs with embedded credentials are rejected.
- `NetworkConfig::allow_private_network` defaults to `false`: a direct
  library user is fail-closed and opts in explicitly (for example for a
  local development server). When it is false, resolve results are
  filtered to globally routable addresses before connecting (loopback,
  RFC 1918, link-local, CGNAT, documentation ranges, etc., including
  IPv4-mapped/NAT64/6to4 spellings). The browser uses such a client for
  page-initiated requests from non-local origins (Private Network Access);
  navigations started by the trusted UI (typed or bookmarked addresses)
  and local pages keep the configured behavior, while navigations and
  forms started by a page are treated like its other requests.
- Request/response header names with control bytes and values with CR/LF
  are rejected.
- Invalid URLs/schemes/redirects return typed errors; no panics on malformed
  input.

## Limitations / TODO

- No cookie jar in `aegis-network`; cookie attachment/storage is browser-owned.
  A `CookieStore` hook exists so a browser adapter (e.g. backed by
  `aegis-storage`) can provide `Cookie` headers and receive `Set-Cookie`
  responses without giving the network crate direct DB/profile access.
- No HTTP/3/QUIC.
- No `br` or `zstd` decompression; such responses give an error.
- No automatic redirect following, no HSTS persistence, no proxy support.
- DoH implementation is intentionally minimal (A/AAAA, no DNSSEC validation,
  no EDNS0 padding/options, no caching beyond HTTP cache layer).
- System trust loading falls back to bundled Mozilla roots when the OS store is
  unavailable/empty; platform-native verification behavior can be expanded.
- Response caching is in-memory only (no disk cache persistence yet).
- No streaming API to consumers yet; bodies are read into a bounded `Vec<u8>`.
