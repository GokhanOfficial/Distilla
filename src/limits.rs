//! Caps on concurrent work, globally and per client IP.

use axum::http::HeaderMap;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitError {
    Global,
    PerIp,
}

#[derive(Default)]
struct Counts {
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

#[derive(Clone)]
pub struct ActiveLimiter {
    counts: Arc<Mutex<Counts>>,
    max_total: usize,
    max_per_ip: usize,
}

/// Occupies a slot until dropped.
pub struct ActivePermit {
    counts: Arc<Mutex<Counts>>,
    ip: Option<IpAddr>,
}

impl ActiveLimiter {
    /// A limit of 0 means unlimited.
    pub fn new(max_total: usize, max_per_ip: usize) -> Self {
        Self {
            counts: Arc::default(),
            max_total,
            max_per_ip,
        }
    }

    /// `ip` is `None` when the client cannot be told apart; only the global cap applies then.
    pub fn try_acquire(&self, ip: Option<IpAddr>) -> Result<ActivePermit, LimitError> {
        let ip = ip.map(bucket);
        let mut counts = lock(&self.counts);
        if let Some(ip) = ip {
            let active = counts.per_ip.get(&ip).copied().unwrap_or(0);
            if self.max_per_ip != 0 && active >= self.max_per_ip {
                return Err(LimitError::PerIp);
            }
        }
        if self.max_total != 0 && counts.total >= self.max_total {
            return Err(LimitError::Global);
        }
        counts.total += 1;
        if let Some(ip) = ip {
            *counts.per_ip.entry(ip).or_default() += 1;
        }
        Ok(ActivePermit {
            counts: self.counts.clone(),
            ip,
        })
    }
}

impl Drop for ActivePermit {
    fn drop(&mut self) {
        let mut counts = lock(&self.counts);
        counts.total -= 1;
        if let Some(ip) = self.ip {
            if let Some(active) = counts.per_ip.get_mut(&ip) {
                *active -= 1;
                if *active == 0 {
                    counts.per_ip.remove(&ip);
                }
            }
        }
    }
}

fn lock(counts: &Mutex<Counts>) -> MutexGuard<'_, Counts> {
    counts.lock().unwrap_or_else(|e| e.into_inner())
}

/// One IPv6 subscriber controls a whole /64, so it counts as one client.
fn bucket(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => {
            let bits = u128::from(v6) & !u128::from(u64::MAX);
            IpAddr::V6(Ipv6Addr::from(bits))
        }
    }
}

/// Finds the client address. Forwarding headers are client-controlled, so they are only
/// considered when the TCP peer is a private address (a reverse proxy next to us).
/// Without `ip_header`, the right-most public `X-Forwarded-For` entry is used: entries
/// further left can be forged by the client.
///
/// Returns `None` if only private addresses are known: that is a proxy shared by all
/// visitors, and a per-IP cap on it would lock everyone out together.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, ip_header: Option<&str>) -> Option<IpAddr> {
    let peer = peer.to_canonical();
    if !is_private(peer) {
        return Some(peer);
    }
    if let Some(name) = ip_header {
        return headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_ip)
            .filter(|ip| !is_private(*ip));
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(parse_ip)
        .rfind(|ip| !is_private(*ip))
}

fn parse_ip(raw: &str) -> Option<IpAddr> {
    raw.trim()
        .parse::<IpAddr>()
        .ok()
        .map(|ip| ip.to_canonical())
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local() || is_cgnat(v4),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

/// 100.64.0.0/10, also used by Tailscale.
fn is_cgnat(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn xff(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for v in values {
            headers.append("x-forwarded-for", v.parse().unwrap());
        }
        headers
    }

    #[test]
    fn enforces_and_releases_both_limits() {
        let limiter = ActiveLimiter::new(3, 2);
        let a = Some(ip("203.0.113.1"));
        let b = Some(ip("203.0.113.2"));

        let first = limiter.try_acquire(a).ok().unwrap();
        let _second = limiter.try_acquire(a).ok().unwrap();
        assert_eq!(limiter.try_acquire(a).err(), Some(LimitError::PerIp));
        let _third = limiter.try_acquire(b).ok().unwrap();
        assert_eq!(limiter.try_acquire(b).err(), Some(LimitError::Global));
        assert_eq!(limiter.try_acquire(None).err(), Some(LimitError::Global));

        drop(first);
        assert!(limiter.try_acquire(a).is_ok());
    }

    #[test]
    fn zero_disables_and_unknown_clients_skip_the_ip_cap() {
        let unlimited = ActiveLimiter::new(0, 0);
        let one_per_ip = ActiveLimiter::new(0, 1);
        let held: Vec<_> = (0..50)
            .flat_map(|_| {
                [
                    unlimited.try_acquire(Some(ip("203.0.113.1"))),
                    one_per_ip.try_acquire(None),
                ]
            })
            .collect();
        assert!(held.iter().all(|p| p.is_ok()));
    }

    #[test]
    fn groups_ipv6_by_prefix() {
        let limiter = ActiveLimiter::new(0, 1);
        let _held = limiter.try_acquire(Some(ip("2001:db8:1:2::1"))).ok();
        assert!(limiter
            .try_acquire(Some(ip("2001:db8:1:2:ffff::9")))
            .is_err());
        assert!(limiter.try_acquire(Some(ip("2001:db8:1:3::1"))).is_ok());
    }

    #[test]
    fn trusts_forwarding_headers_only_from_private_peers() {
        let headers = xff(&["198.51.100.7"]);
        assert_eq!(
            client_ip(ip("203.0.113.1"), &headers, None),
            Some(ip("203.0.113.1"))
        );
        assert_eq!(
            client_ip(ip("::ffff:172.18.0.2"), &headers, None),
            Some(ip("198.51.100.7"))
        );
    }

    #[test]
    fn picks_the_rightmost_public_forwarded_address() {
        let peer = ip("172.18.0.2");
        // Left entry forged by the client, right one a second private proxy.
        let headers = xff(&["1.1.1.1, 198.51.100.7", "10.0.0.5"]);
        assert_eq!(client_ip(peer, &headers, None), Some(ip("198.51.100.7")));
        assert_eq!(client_ip(peer, &xff(&["10.0.0.5"]), None), None);
        assert_eq!(client_ip(peer, &HeaderMap::new(), None), None);
    }

    #[test]
    fn explicit_header_wins() {
        let mut headers = xff(&["198.51.100.7"]);
        headers.insert("cf-connecting-ip", "203.0.113.9".parse().unwrap());
        assert_eq!(
            client_ip(ip("172.18.0.2"), &headers, Some("CF-Connecting-IP")),
            Some(ip("203.0.113.9"))
        );
    }
}
