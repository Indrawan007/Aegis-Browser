use std::net::SocketAddr;
use std::time::Duration;

use url::Url;

use crate::NetworkError;

/// Trust anchors used to validate HTTPS server certificates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TlsTrust {
    /// Use the operating system trust store. If the platform store cannot be
    /// read or is empty, fall back to the bundled Mozilla root set so that
    /// certificate validation remains active (never disabled).
    #[default]
    System,
    /// Use only the compiled-in Mozilla root set.
    Bundled,
    /// Use only the provided DER-encoded root certificates. Intended for
    /// enterprise roots and deterministic local tests.
    Custom(Vec<Vec<u8>>),
}

/// Optional DNS-over-HTTPS configuration.
///
/// When configured, all target hostnames are resolved through this endpoint.
/// The endpoint itself must be HTTPS. Its own hostname is resolved using the
/// operating system resolver unless `bootstrap_addrs` is provided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DohConfig {
    /// HTTPS URL of the RFC 8484 DNS-over-HTTPS endpoint.
    pub endpoint: Url,
    /// Per-query timeout.
    pub timeout: Duration,
    /// Optional fixed addresses for the DoH endpoint itself (avoids a system
    /// DNS lookup of the resolver hostname).
    pub bootstrap_addrs: Vec<SocketAddr>,
}

impl DohConfig {
    /// Create a DoH configuration with a 5 second timeout and no bootstrap
    /// override.
    pub fn new(endpoint: Url) -> Result<Self, NetworkError> {
        let config = Self {
            endpoint,
            timeout: Duration::from_secs(5),
            bootstrap_addrs: Vec::new(),
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), NetworkError> {
        if self.endpoint.scheme() != "https" {
            return Err(NetworkError::InvalidConfig(
                "DNS-over-HTTPS endpoint must use https".into(),
            ));
        }
        if self.endpoint.host_str().is_none() {
            return Err(NetworkError::InvalidConfig(
                "DNS-over-HTTPS endpoint requires a host".into(),
            ));
        }
        if self.timeout.is_zero() {
            return Err(NetworkError::InvalidConfig(
                "DNS-over-HTTPS timeout must be greater than zero".into(),
            ));
        }
        Ok(())
    }
}

/// Configuration for [`crate::NetworkClient`].
#[derive(Clone, Debug)]
pub struct NetworkConfig {
    /// Certificate trust anchors.
    pub tls_trust: TlsTrust,
    /// TCP connect timeout.
    pub connect_timeout: Duration,
    /// Timeout waiting for response headers (also bounds connect + TLS).
    pub response_timeout: Duration,
    /// Idle timeout while streaming a response body.
    pub body_timeout: Duration,
    /// Maximum response body size in bytes.
    pub max_body_bytes: usize,
    /// Maximum number of response headers retained.
    pub max_response_headers: usize,
    /// Maximum number of cached responses.
    pub max_cache_entries: usize,
    /// Maximum size of a single cached response body.
    pub max_cache_entry_bytes: usize,
    /// Whether the in-memory partition-isolated GET cache is enabled.
    pub cache_enabled: bool,
    /// Optional User-Agent value. `None` sends no User-Agent header.
    pub user_agent: Option<String>,
    /// Optional DNS-over-HTTPS resolver.
    pub doh: Option<DohConfig>,
    /// Whether connections to non-global ("private") IP addresses are
    /// allowed. When this is false, loopback, RFC 1918, link-local, CGNAT,
    /// documentation, and other special-purpose ranges are filtered out at
    /// resolve time.
    ///
    /// The default is `false`, so a direct library user is fail-closed and
    /// must opt in explicitly (for example to talk to a local development
    /// server). The browser layer (`aegis-browser`) additionally builds a
    /// second client forced to `false` for page-initiated traffic from
    /// non-local origins, so a public web page cannot reach the local
    /// network (Private Network Access) whatever this setting allows.
    pub allow_private_network: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            tls_trust: TlsTrust::System,
            connect_timeout: Duration::from_secs(10),
            response_timeout: Duration::from_secs(30),
            body_timeout: Duration::from_secs(30),
            max_body_bytes: 10 * 1024 * 1024,
            max_response_headers: 512,
            max_cache_entries: 256,
            max_cache_entry_bytes: 2 * 1024 * 1024,
            cache_enabled: true,
            user_agent: Some("Aegis/0.1".into()),
            doh: None,
            allow_private_network: false,
        }
    }
}

impl NetworkConfig {
    /// Validate configuration invariants.
    pub fn validate(&self) -> Result<(), NetworkError> {
        if self.connect_timeout.is_zero()
            || self.response_timeout.is_zero()
            || self.body_timeout.is_zero()
        {
            return Err(NetworkError::InvalidConfig(
                "timeouts must be greater than zero".into(),
            ));
        }
        if self.max_body_bytes == 0 {
            return Err(NetworkError::InvalidConfig(
                "max_body_bytes must be greater than zero".into(),
            ));
        }
        if self.max_response_headers == 0 {
            return Err(NetworkError::InvalidConfig(
                "max_response_headers must be greater than zero".into(),
            ));
        }
        if self.max_cache_entries == 0 {
            return Err(NetworkError::InvalidConfig(
                "max_cache_entries must be greater than zero".into(),
            ));
        }
        if let Some(agent) = &self.user_agent {
            if agent.contains(['\r', '\n']) {
                return Err(NetworkError::InvalidConfig(
                    "user_agent must not contain line breaks".into(),
                ));
            }
        }
        if let Some(doh) = &self.doh {
            doh.validate()?;
        }
        Ok(())
    }
}
