use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper_util::client::legacy::connect::dns::{GaiResolver, Name};
use tower_service::Service;

use crate::doh::DohResolver;

/// Resolver installed on the HTTP connector: either the operating system
/// resolver or, when explicitly configured, DNS-over-HTTPS.
///
/// When `allow_private_network` is false, results are filtered to globally
/// routable addresses before the connector sees them, so the addresses that
/// were checked are the addresses that get connected to. There is no
/// check-then-resolve-again window for DNS rebinding to slip through.
#[derive(Clone)]
pub(crate) struct NetworkResolver {
    inner: ResolverKind,
    allow_private_network: bool,
}

#[derive(Clone)]
enum ResolverKind {
    System(GaiResolver),
    Doh(DohResolver),
}

impl NetworkResolver {
    pub(crate) fn system(allow_private_network: bool) -> Self {
        Self {
            inner: ResolverKind::System(GaiResolver::new()),
            allow_private_network,
        }
    }

    pub(crate) fn doh(resolver: DohResolver, allow_private_network: bool) -> Self {
        Self {
            inner: ResolverKind::Doh(resolver),
            allow_private_network,
        }
    }
}

impl Service<Name> for NetworkResolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        match &mut self.inner {
            ResolverKind::System(resolver) => resolver.poll_ready(cx),
            ResolverKind::Doh(_) => Poll::Ready(Ok(())),
        }
    }

    fn call(&mut self, name: Name) -> Self::Future {
        let allow_private_network = self.allow_private_network;
        match &mut self.inner {
            ResolverKind::System(resolver) => {
                let mut resolver = resolver.clone();
                Box::pin(async move {
                    let addrs = resolver.call(name).await?;
                    let addrs: Vec<SocketAddr> = addrs.collect();
                    Ok(filter_addresses(addrs, allow_private_network)?.into_iter())
                })
            }
            ResolverKind::Doh(resolver) => {
                let resolver = resolver.clone();
                Box::pin(async move {
                    let addrs = resolver.lookup(name.as_str()).await?;
                    Ok(filter_addresses(addrs, allow_private_network)?.into_iter())
                })
            }
        }
    }
}

fn filter_addresses(
    addresses: Vec<SocketAddr>,
    allow_private_network: bool,
) -> io::Result<Vec<SocketAddr>> {
    if allow_private_network {
        return Ok(addresses);
    }
    let kept: Vec<SocketAddr> = addresses
        .into_iter()
        .filter(|address| !is_non_global_address(address.ip()))
        .collect();
    if kept.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private network access blocked: the target resolves only to \
             non-public addresses",
        ));
    }
    Ok(kept)
}

/// Whether `ip` is not a globally routable unicast address: loopback,
/// private (RFC 1918 / unique-local), link-local, shared/CGNAT,
/// documentation, benchmarking, multicast, and other special-purpose
/// ranges count as non-global (private-network) addresses.
///
/// IPv4-embedding IPv6 addresses (compatible, mapped, NAT64, 6to4) are
/// classified by the IPv4 address they embed, at the position their prefix
/// length dictates, so a tunnel spelling of a private address cannot
/// bypass the filter.
#[must_use]
pub fn is_non_global_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => is_non_global_v4(address),
        IpAddr::V6(address) => is_non_global_v6(address),
    }
}

fn embedded_v4(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::new(
        (high >> 8) as u8,
        (high & 0xff) as u8,
        (low >> 8) as u8,
        (low & 0xff) as u8,
    )
}

fn is_non_global_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback() // 127.0.0.0/8
        || ip.is_private() // 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16
        || ip.is_link_local() // 169.254.0.0/16
        || ip.is_multicast()
        || ip.is_broadcast()
        || a == 0 // 0.0.0.0/8 "this host on this network"
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 shared address space
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF special registry
        || (a == 192 && b == 0 && c == 2) // 192.0.2.0/24 TEST-NET-1
        || (a == 198 && (18..=19).contains(&b)) // 198.18.0.0/15 benchmarking
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 TEST-NET-2
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 TEST-NET-3
        || a >= 240 // 240.0.0.0/4 reserved (incl. broadcast, matched above)
}

fn is_non_global_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    // ::a.b.c.d — IPv4-compatible ::/96, and ::ffff:a.b.c.d — mapped
    // ::ffff:0:0/96: the IPv4 address sits in the last 32 bits either way.
    // Anything else with five leading zero segments is not an embedding
    // this classifier models.
    if seg[..6] == [0, 0, 0, 0, 0, 0] || (seg[..5] == [0, 0, 0, 0, 0] && seg[5] == 0xffff) {
        return is_non_global_v4(embedded_v4(seg[6], seg[7]));
    }
    // NAT64 inside 64:ff9b::/32. The well-known prefix 64:ff9b::/96 embeds
    // the IPv4 address in the last 32 bits; the local-use prefix
    // 64:ff9b:1::/48 embeds it at bits 48..80 (RFC 6052). Any other address
    // in the /32 has an embedding this classifier does not model, so it
    // fails closed instead of guessing a position.
    if seg[0] == 0x0064 && seg[1] == 0xff9b {
        if seg[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
            return is_non_global_v4(embedded_v4(seg[6], seg[7]));
        }
        if seg[..3] == [0x0064, 0xff9b, 0x0001] {
            // RFC 6052 for a /48 prefix: the IPv4 octets sit at bytes 6, 7,
            // 9 and 10 of the address; byte 8 is the `u` octet and must be
            // zero. A non-zero `u` is a malformed embedding: fail closed
            // rather than guess.
            let (first, second, u, third, fourth) = (
                (seg[3] >> 8) as u8,
                (seg[3] & 0xff) as u8,
                (seg[4] >> 8) as u8,
                (seg[4] & 0xff) as u8,
                (seg[5] >> 8) as u8,
            );
            if u != 0 {
                return true;
            }
            return is_non_global_v4(Ipv4Addr::new(first, second, third, fourth));
        }
        return true;
    }
    // 2002::/16 — 6to4, classify by the embedded IPv4 relay address.
    if seg[0] == 0x2002 {
        return is_non_global_v4(embedded_v4(seg[1], seg[2]));
    }
    // The rest of 0000::/8 is reserved space, including embeddings this
    // classifier does not model; fail closed.
    if seg[0] < 0x0100 {
        return true;
    }
    ip.is_unspecified()
        || ip.is_loopback() // ::1 (also matched by ::/96 above)
        || ip.is_multicast() // ff00::/8
        || seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 // 100::/64 discard-only
        || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (seg[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local (deprecated)
        || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique-local
        || (seg[0] == 0x2001 && seg[1] == 0x0db8) // 2001:db8::/32 documentation
        || (seg[0] == 0x2001 && seg[1] == 0x0002) // 2001:2::/48 benchmarking
        || (seg[0] == 0x2001 && (seg[1] & 0xfff0) == 0x0020) // 2001:20::/28 ORCHIDv2
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use super::is_non_global_address;

    fn classify(addresses: &[&str]) -> Vec<bool> {
        addresses
            .iter()
            .map(|text| is_non_global_address(text.parse::<IpAddr>().expect("valid IP")))
            .collect()
    }

    #[test]
    fn global_addresses_are_global() {
        let global = [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.15.0.1",  // just outside 172.16.0.0/12
            "172.32.0.1",  // just outside 172.16.0.0/12
            "100.63.0.1",  // just outside 100.64.0.0/10
            "100.128.0.1", // just outside 100.64.0.0/10
            "198.17.0.1",  // just outside 198.18.0.0/15
            "198.20.0.1",  // just outside 198.18.0.0/15
            "169.253.0.1", // just outside 169.254.0.0/16
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "::ffff:8.8.8.8",
            "::808:808",             // IPv4-compatible spelling of 8.8.8.8
            "64:ff9b::808:808",      // NAT64 /96 spelling of 8.8.8.8
            "64:ff9b:1:808:8:800::", // NAT64 /48 spelling of 8.8.8.8
            "2002:0808:0808::1",     // 6to4 spelling of 8.8.8.8
        ];
        assert_eq!(classify(&global), vec![false; global.len()]);
    }

    #[test]
    fn special_addresses_are_non_global() {
        let special = [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "127.0.0.1",
            "127.5.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.19.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "febf::1",
            "fc00::1",
            "fd12::1",
            "ff02::1",
            "2001:db8::1",
            "2001:2::1",
            "100::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
            "::a9fe:101",              // IPv4-compatible spelling of 169.254.1.1
            "::2:808:808",             // in 0000::/8, not compatible/mapped: fails closed
            "fec0::1",                 // site-local fec0::/10
            "feff::1",                 // site-local fec0::/10, top of the range
            "2001:20::1",              // ORCHIDv2 2001:20::/28
            "64:ff9b::a9fe:101",       // NAT64 /96 spelling of 169.254.1.1
            "64:ff9b:1:a9fe:1:100::",  // NAT64 /48 spelling of 169.254.1.1
            "64:ff9b:1:c633:64:100::", // NAT64 /48 spelling of 198.51.100.1 (TEST-NET-2)
            "64:ff9b:1:a9fe:100::",    // NAT64 /48 with non-zero u octet: fails closed
            "64:ff9b:2::1",            // unsupported NAT64 embedding: fails closed
            "2002:a9fe:0101::1",       // 6to4 spelling of 169.254.1.1
        ];
        assert_eq!(classify(&special), vec![true; special.len()]);
    }
}
