use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::task::{Context, Poll};

use bytes::Bytes;
use http::{Method, Request};
use http_body_util::{BodyExt, Full};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::connect::dns::{GaiResolver, Name};
use hyper_util::rt::TokioExecutor;
use rustls::ClientConfig;
use tokio::time::timeout;
use tower_service::Service;
use url::Url;

use crate::NetworkError;
use crate::config::DohConfig;

/// Resolver for the DoH endpoint itself: fixed bootstrap addresses when
/// configured, otherwise the operating system resolver.
#[derive(Clone)]
struct EndpointResolver {
    bootstrap_addrs: Vec<SocketAddr>,
    gai: GaiResolver,
}

impl EndpointResolver {
    fn new(bootstrap_addrs: Vec<SocketAddr>) -> Self {
        Self {
            bootstrap_addrs,
            gai: GaiResolver::new(),
        }
    }
}

impl Service<Name> for EndpointResolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        if !self.bootstrap_addrs.is_empty() {
            let addrs = self.bootstrap_addrs.clone();
            return Box::pin(async move { Ok(addrs.into_iter()) });
        }
        let mut gai = self.gai.clone();
        Box::pin(async move {
            let addrs = gai.call(name).await?;
            Ok(addrs.collect::<Vec<_>>().into_iter())
        })
    }
}

type DohHttpClient = Client<HttpsConnector<HttpConnector<EndpointResolver>>, Full<Bytes>>;

struct DohInner {
    endpoint: Url,
    timeout: std::time::Duration,
    client: DohHttpClient,
    next_id: AtomicU16,
}

/// DNS-over-HTTPS resolver used internally by `NetworkClient`.
///
/// Queries are RFC 8484 `application/dns-message` POST requests for A and AAAA
/// records. Responses are parsed defensively with bounds checks; a malformed
/// DNS packet becomes an error rather than a panic.
#[derive(Clone)]
pub(crate) struct DohResolver {
    inner: Arc<DohInner>,
}

impl DohResolver {
    pub(crate) fn build(config: &DohConfig, tls: ClientConfig) -> Result<Self, NetworkError> {
        let resolver = EndpointResolver::new(config.bootstrap_addrs.clone());
        let mut http = HttpConnector::new_with_resolver(resolver);
        http.enforce_http(false);
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_only()
            .enable_http1()
            .enable_http2()
            .wrap_connector(http);
        let client = Client::builder(TokioExecutor::new()).build(connector);
        Ok(Self {
            inner: Arc::new(DohInner {
                endpoint: config.endpoint.clone(),
                timeout: config.timeout,
                client,
                next_id: AtomicU16::new(1),
            }),
        })
    }

    pub(crate) async fn lookup(&self, host: &str) -> Result<Vec<SocketAddr>, io::Error> {
        let mut results = Vec::new();
        let mut errors = Vec::new();
        for query_type in [1u16, 28u16] {
            match self.query(host, query_type).await {
                Ok(addresses) => results.extend(addresses),
                Err(error) => errors.push(error),
            }
        }
        results.sort();
        results.dedup();
        if results.is_empty() && !errors.is_empty() {
            return Err(io::Error::other(errors.join("; ")));
        }
        Ok(results
            .into_iter()
            .map(|address| SocketAddr::new(address, 0))
            .collect())
    }

    async fn query(&self, host: &str, query_type: u16) -> Result<Vec<IpAddr>, String> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let query = encode_query(id, host, query_type)?;
        let uri = self
            .inner
            .endpoint
            .as_str()
            .parse::<http::Uri>()
            .map_err(|error| format!("invalid DoH endpoint URI: {error}"))?;
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(http::header::CONTENT_TYPE, "application/dns-message")
            .header(http::header::ACCEPT, "application/dns-message");
        if let Some(host) = self.inner.endpoint.host_str() {
            let authority = match self.inner.endpoint.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
            builder = builder.header(http::header::HOST, authority);
        }
        let request = builder
            .body(Full::new(Bytes::from(query)))
            .map_err(|error| format!("failed to build DoH request: {error}"))?;
        let response = timeout(self.inner.timeout, self.inner.client.request(request))
            .await
            .map_err(|_| "DoH query timed out".to_owned())?
            .map_err(|error| format!("DoH connection failed: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("DoH endpoint returned HTTP {}", response.status()));
        }
        let body = collect_limited(response.into_body(), 65_535).await?;
        parse_response(id, &body)
    }
}

async fn collect_limited(
    mut body: hyper::body::Incoming,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| format!("DoH body error: {error}"))?;
        if let Ok(data) = frame.into_data() {
            if output.len().saturating_add(data.len()) > max_bytes {
                return Err("DoH response exceeds size limit".into());
            }
            output.extend_from_slice(&data);
        }
    }
    Ok(output)
}

pub(crate) fn encode_query(id: u16, host: &str, query_type: u16) -> Result<Vec<u8>, String> {
    let mut query = Vec::with_capacity(64);
    query.extend_from_slice(&id.to_be_bytes());
    query.extend_from_slice(&0x0100u16.to_be_bytes()); // recursion desired
    query.extend_from_slice(&1u16.to_be_bytes()); // one question
    query.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    encode_name(host, &mut query)?;
    query.extend_from_slice(&query_type.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes()); // IN class
    Ok(query)
}

fn encode_name(host: &str, output: &mut Vec<u8>) -> Result<(), String> {
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return Err("empty DNS hostname".into());
    }
    let mut total = 0usize;
    for label in host.split('.') {
        if label.is_empty() {
            return Err("empty DNS label".into());
        }
        let bytes = label.as_bytes();
        if bytes.len() > 63 {
            return Err("DNS label exceeds 63 bytes".into());
        }
        if !bytes.is_ascii() {
            return Err("non-ASCII DNS hostname must be punycoded".into());
        }
        total += bytes.len() + 1;
        if total > 255 {
            return Err("DNS hostname exceeds 255 bytes".into());
        }
        output.push(u8::try_from(bytes.len()).map_err(|_| "DNS label too long".to_owned())?);
        output.extend_from_slice(bytes);
    }
    output.push(0);
    Ok(())
}

pub(crate) fn parse_response(expected_id: u16, bytes: &[u8]) -> Result<Vec<IpAddr>, String> {
    if bytes.len() < 12 {
        return Err("DNS response is truncated".into());
    }
    let id = u16::from_be_bytes([bytes[0], bytes[1]]);
    if id != expected_id {
        return Err("DNS response id mismatch".into());
    }
    let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
    if flags & 0x8000 == 0 {
        return Err("DNS response is not a reply".into());
    }
    let rcode = flags & 0x000f;
    if rcode != 0 {
        return Err(format!("DNS server returned RCODE {rcode}"));
    }
    let questions = u16::from_be_bytes([bytes[4], bytes[5]]);
    let answers = u16::from_be_bytes([bytes[6], bytes[7]]);
    if questions > 16 || answers > 64 {
        return Err("DNS response has unreasonable record counts".into());
    }

    let mut position = 12usize;
    for _ in 0..questions {
        position = skip_name(bytes, position)?;
        ensure(position, 4, bytes.len())?;
        position += 4;
    }

    let mut addresses = Vec::new();
    for _ in 0..answers {
        position = skip_name(bytes, position)?;
        ensure(position, 10, bytes.len())?;
        let record_type = u16::from_be_bytes([bytes[position], bytes[position + 1]]);
        let class = u16::from_be_bytes([bytes[position + 2], bytes[position + 3]]);
        let rdlength = u16::from_be_bytes([bytes[position + 8], bytes[position + 9]]) as usize;
        position += 10; // type(2), class(2), ttl(4), rdlength(2)
        ensure(position, rdlength, bytes.len())?;
        let end = position + rdlength;
        if class == 1 {
            match record_type {
                1 if rdlength == 4 => {
                    let octets: [u8; 4] = [
                        bytes[position],
                        bytes[position + 1],
                        bytes[position + 2],
                        bytes[position + 3],
                    ];
                    addresses.push(IpAddr::V4(Ipv4Addr::from(octets)));
                }
                28 if rdlength == 16 => {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(&bytes[position..end]);
                    addresses.push(IpAddr::V6(Ipv6Addr::from(octets)));
                }
                _ => {}
            }
        }
        position = end;
    }
    Ok(addresses)
}

fn ensure(position: usize, needed: usize, length: usize) -> Result<(), String> {
    let end = position
        .checked_add(needed)
        .ok_or_else(|| "DNS offset overflow".to_owned())?;
    if end > length {
        return Err("DNS response is truncated".into());
    }
    Ok(())
}

fn skip_name(bytes: &[u8], start: usize) -> Result<usize, String> {
    let mut position = start;
    let mut end_after_pointer = None;
    let mut jumps = 0usize;
    loop {
        if position >= bytes.len() {
            return Err("DNS name is truncated".into());
        }
        let length = bytes[position];
        if length == 0 {
            return Ok(end_after_pointer.unwrap_or(position + 1));
        }
        if length & 0xc0 == 0xc0 {
            if position + 1 >= bytes.len() {
                return Err("DNS compression pointer is truncated".into());
            }
            let pointer = (usize::from(length & 0x3f) << 8) | usize::from(bytes[position + 1]);
            if pointer >= bytes.len() || pointer == position {
                return Err("DNS compression pointer is invalid".into());
            }
            if end_after_pointer.is_none() {
                end_after_pointer = Some(position + 2);
            }
            position = pointer;
            jumps += 1;
            if jumps > 32 {
                return Err("DNS compression pointer loop detected".into());
            }
            continue;
        }
        if length & 0xc0 != 0 {
            return Err("DNS name uses unsupported label type".into());
        }
        let label_len = usize::from(length);
        ensure(position + 1, label_len, bytes.len())?;
        position = position + 1 + label_len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_queries_and_parses_compressed_address_answers() {
        let query = encode_query(0x1234, "example.com", 1).expect("query");
        assert_eq!(&query[..4], &[0x12, 0x34, 0x01, 0x00]);
        assert_eq!(&query[12..25], b"\x07example\x03com\x00");
        assert!(encode_query(1, "", 1).is_err());
        assert!(encode_query(1, "a..b", 1).is_err());

        // Header: id, standard reply with 1 question and 2 answers.
        let mut response = vec![
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00,
        ];
        response.extend_from_slice(b"\x07example\x03com\x00");
        response.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]);
        // Pointer to name at offset 12, A, IN, TTL, 4-byte 127.0.0.1
        response.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 60]);
        response.extend_from_slice(&[0x00, 0x04, 127, 0, 0, 1]);
        // AAAA ::1
        response.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x1c, 0x00, 0x01, 0, 0, 0, 60]);
        response.extend_from_slice(&[0x00, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);

        let addresses = parse_response(0x1234, &response).expect("parse");
        assert_eq!(
            addresses,
            vec![
                IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                IpAddr::V6(Ipv6Addr::LOCALHOST)
            ]
        );
    }

    #[test]
    fn rejects_malformed_dns_responses_without_panicking() {
        assert!(parse_response(1, &[]).is_err());
        assert!(parse_response(1, &[0; 12]).is_err());
        let mut wrong_id = vec![0; 12];
        wrong_id[0] = 0;
        wrong_id[1] = 2;
        wrong_id[3] = 0x80;
        assert!(parse_response(1, &wrong_id).is_err());
        for length in 0..64 {
            let bytes = vec![0xff; length];
            assert!(parse_response(1, &bytes).is_err());
        }
        // Compression pointer loop must be rejected.
        let mut looped = vec![0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0];
        looped.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01]);
        assert!(parse_response(1, &looped).is_err());
    }
}
