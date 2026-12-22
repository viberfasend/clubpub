//! URL verifier for the federation library: rejects blocked domains before
//! any remote request (exact host or subdomain of a `domain_block` row).
//!
//! The scheme/port/DNS checks of §5.12 (https on port 443 unless `debug`,
//! IP literals and private/loopback/link-local/CGNAT/ULA/multicast/unspecified
//! ranges) are done in two places: the library's
//! `FederationConfig::verify_url_valid` runs before this verifier (it
//! rejects non-`https` schemes and explicit ports unless `debug`, IP-literal
//! hosts have no `Url::domain()` and are rejected, and in non-debug mode it
//! DNS-resolves the host and rejects some private ranges – but it misses
//! CGNAT and ULA), and [`SafeResolver`] pins the addresses the HTTP clients
//! actually connect to: every resolved address for which [`is_forbidden_ip`]
//! is true is dropped, and the lookup fails when none is left. Because
//! reqwest connects only to addresses returned by the resolver, the DNS
//! rebinding gap (check and connect racing) is closed.
//!
//! Spec: §5.12 (SSRF), §5.5.4 step 1 (domain block), §5.11.5

use crate::db::blocks::domain_blocked;
use activitypub_federation::config::UrlVerifier;
use activitypub_federation::error::Error;
use async_trait::async_trait;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use sqlx::SqlitePool;
use std::net::{IpAddr, SocketAddr};
use url::Url;

/// Rejects URLs whose host is on the `domain_block` list (exact host or
/// subdomain) [Conv: Mastodon blocklist]. Applies in debug mode too.
///
/// Spec: §5.12, §5.5.4 step 1, §5.11.5
#[derive(Clone)]
pub struct ClubUrlVerifier {
    db: SqlitePool,
}

impl ClubUrlVerifier {
    /// Creates the verifier.
    ///
    /// Spec: §5.12
    pub fn new(db: SqlitePool) -> Self {
        Self { db }
    }
}

#[async_trait]
impl UrlVerifier for ClubUrlVerifier {
    async fn verify(&self, url: &Url) -> Result<(), Error> {
        if let Some(host) = url.host_str() {
            if domain_blocked(&self.db, host)
                .await
                .map_err(|err| Error::Other(format!("domain blocklist lookup failed: {err}")))?
            {
                return Err(Error::UrlVerificationError("Domain is blocked"));
            }
        }
        Ok(())
    }
}

/// Returns `true` for addresses ClubPub never contacts outside `debug`:
/// private (RFC 1918), loopback, link-local, CGNAT (100.64.0.0/10),
/// multicast, broadcast and unspecified IPv4; loopback, unspecified,
/// multicast, unique-local (fc00::/7) and link-local (fe80::/10) IPv6, and
/// IPv4-mapped IPv6 addresses of forbidden IPv4 ranges.
///
/// Spec: §5.12 SSRF protection
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_forbidden_ip(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

/// DNS resolver that pins connections to checked addresses: every resolved
/// address for which [`is_forbidden_ip`] is true is dropped, and the lookup
/// fails when no address is left. reqwest connects only to the addresses
/// returned here, so the resolved and the connected address cannot diverge
/// (no DNS rebinding). With `debug = true` no address is filtered (tests
/// federate over `http` with `localhost`).
///
/// Used for both HTTP clients: the delivery client
/// ([`crate::delivery::worker::delivery_client`]) and the federation
/// library's client ([`crate::federation::config`]).
///
/// Spec: §5.12 SSRF protection (DNS resolved first, then connecting to the
/// checked address)
#[derive(Debug, Clone, Copy)]
pub struct SafeResolver {
    debug: bool,
}

impl SafeResolver {
    /// Creates the resolver; `debug` disables the address filter.
    ///
    /// Spec: §5.12
    pub fn new(debug: bool) -> Self {
        Self { debug }
    }
}

impl Resolve for SafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let debug = self.debug;
        Box::pin(async move {
            // IP literals skip DNS; the filter below still applies to them.
            let addrs: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
                vec![SocketAddr::new(ip, 0)]
            } else {
                match tokio::net::lookup_host((host.as_str(), 0)).await {
                    Ok(iter) => iter.collect(),
                    Err(err) => {
                        return Err(Box::new(err) as Box<dyn std::error::Error + Send + Sync>)
                    }
                }
            };
            match filter_addrs(addrs, debug) {
                Ok(kept) => Ok(Box::new(kept.into_iter()) as Addrs),
                Err(msg) => Err(msg.into()),
            }
        })
    }
}

/// Drops every forbidden address from `addrs`; fails when none is left.
/// In debug mode all addresses are kept.
///
/// Spec: §5.12 SSRF protection
fn filter_addrs(addrs: Vec<SocketAddr>, debug: bool) -> Result<Vec<SocketAddr>, String> {
    if debug {
        return Ok(addrs);
    }
    let kept: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|addr| !is_forbidden_ip(addr.ip()))
        .collect();
    if kept.is_empty() {
        return Err("all resolved addresses are forbidden (SSRF)".to_owned());
    }
    Ok(kept)
}

/// Checks a delivery target before ClubPub POSTs to it. Inbox URLs come from
/// remote actor documents and may point anywhere, so deliveries need the
/// same protection as fetches: outside `debug` only `https`, no port other
/// than 443, a host name (no IP literal), and every resolved address outside
/// the forbidden ranges of [`is_forbidden_ip`]. The connection itself is
/// pinned by [`SafeResolver`].
///
/// Spec: §5.6 Delivery, §5.12 SSRF protection
pub async fn check_delivery_target(url: &Url, debug: bool) -> Result<(), String> {
    if debug {
        return Ok(());
    }
    if url.scheme() != "https" {
        return Err(format!("scheme {:?} not allowed", url.scheme()));
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err("port other than 443 not allowed".to_owned());
    }
    let Some(domain) = url.domain() else {
        return Err("inbox host must be a domain name, not an IP literal".to_owned());
    };
    let addrs = tokio::net::lookup_host((domain, 443))
        .await
        .map_err(|err| format!("DNS lookup failed: {err}"))?;
    let mut any = false;
    for addr in addrs {
        any = true;
        if is_forbidden_ip(addr.ip()) {
            return Err(format!(
                "{domain} resolves to forbidden address {}",
                addr.ip()
            ));
        }
    }
    if !any {
        return Err(format!("{domain} has no address"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolver_filter_drops_forbidden_addresses() {
        let addr = |ip: &str, port: u16| SocketAddr::new(ip.parse().unwrap(), port);
        // Private, CGNAT, ULA, IPv4-mapped and mixed results: only the
        // public addresses survive; all-private fails.
        let mixed = vec![
            addr("10.0.0.1", 443),
            addr("100.64.0.1", 443),
            addr("93.184.216.34", 443),
            addr("fd12::1", 443),
            addr("::ffff:192.168.0.1", 443),
        ];
        assert_eq!(
            filter_addrs(mixed, false).unwrap(),
            vec![addr("93.184.216.34", 443)]
        );
        for all_private in [
            vec![addr("127.0.0.1", 443)],
            vec![addr("100.100.0.1", 443), addr("::1", 443)],
            vec![addr("fd00::1", 443), addr("fe80::1", 443)],
            vec![addr("::ffff:10.1.2.3", 443)],
        ] {
            assert!(filter_addrs(all_private, false).is_err());
        }
        // Debug keeps everything (tests use 127.0.0.1).
        let local = vec![addr("127.0.0.1", 8080)];
        assert_eq!(filter_addrs(local.clone(), true).unwrap(), local);
    }

    #[tokio::test]
    async fn non_debug_client_refuses_localhost() {
        // `localhost` resolves to loopback, the SafeResolver drops it and the
        // lookup fails – the request never connects.
        let client = reqwest::Client::builder()
            .dns_resolver(std::sync::Arc::new(SafeResolver::new(false)))
            .build()
            .unwrap();
        let err = client
            .get("http://localhost:1/")
            .send()
            .await
            .expect_err("localhost must be refused");
        assert!(
            error_chain_contains(&err, "forbidden"),
            "unexpected error: {err:?}"
        );
        // Debug allows it (the connection itself is refused on port 1, but
        // not by the resolver).
        let client = reqwest::Client::builder()
            .dns_resolver(std::sync::Arc::new(SafeResolver::new(true)))
            .build()
            .unwrap();
        let err = client
            .get("http://localhost:1/")
            .send()
            .await
            .expect_err("port 1 refuses connections");
        assert!(
            !error_chain_contains(&err, "forbidden"),
            "debug must not filter: {err:?}"
        );
    }

    /// Walks a reqwest error's source chain and looks for `needle`.
    fn error_chain_contains(err: &reqwest::Error, needle: &str) -> bool {
        let mut source: Option<&dyn std::error::Error> = Some(err);
        while let Some(err) = source {
            if err.to_string().contains(needle) {
                return true;
            }
            source = err.source();
        }
        false
    }

    #[test]
    fn forbidden_ranges() {
        for ip in [
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "224.0.0.1",
            "255.255.255.255",
            "0.0.0.0",
            "::1",
            "::",
            "ff02::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(
                is_forbidden_ip(ip.parse::<IpAddr>().unwrap()),
                "{ip} must be forbidden"
            );
        }
        for ip in [
            "93.184.216.34",
            "100.128.0.1",
            "2a00:1450:4001::1",
            "::ffff:93.184.216.34",
        ] {
            assert!(
                !is_forbidden_ip(ip.parse::<IpAddr>().unwrap()),
                "{ip} must be allowed"
            );
        }
    }

    #[tokio::test]
    async fn delivery_target_checks() {
        for url in [
            "http://remote.example/inbox",
            "https://remote.example:8443/inbox",
            "https://127.0.0.1/inbox",
            "https://[::1]/inbox",
            "https://localhost/inbox",
        ] {
            let url = Url::parse(url).unwrap();
            assert!(
                check_delivery_target(&url, false).await.is_err(),
                "{url} must be rejected"
            );
        }
        let local = Url::parse("http://127.0.0.1:3000/inbox").unwrap();
        assert!(
            check_delivery_target(&local, true).await.is_ok(),
            "debug allows local http"
        );
    }
}
