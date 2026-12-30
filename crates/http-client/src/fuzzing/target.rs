//! The harness of the `hls_target` fuzz target: which addresses a playlist
//! may send a request to (D238). Bytes become an address (in every form that
//! can carry an IPv4 one), a host spelling a URL parser reads, and a policy;
//! the decisions must be consistent, and a loopback spelling must never be
//! classified as public.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use oxrtc_net::{Class, classify, classify_name};
use url::{Host, Url};

use crate::policy::{OwnEndpoints, Policy};

const CLASSES: [Class; 4] = [Class::Public, Class::Private, Class::LinkLocal, Class::Loopback];

/// The IPv6 forms that carry `v4`: mapped, NAT64, 6to4 (the IPv4 address is
/// the one the form routes to) and the deprecated compatible form.
fn carried(v4: Ipv4Addr) -> [Ipv6Addr; 4] {
    let [a, b, c, d] = v4.octets();
    let (hi, lo) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
    [
        v4.to_ipv6_mapped(),
        Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, hi, lo),
        Ipv6Addr::new(0x2002, hi, lo, 0, 0, 0, 0, 1),
        Ipv6Addr::new(0, 0, 0, 0, 0, 0, hi, lo),
    ]
}

fn host_of(text: &str) -> Option<Host<String>> {
    Url::parse(&format!("http://{text}:80/")).ok()?.host().map(|host| host.to_owned())
}

/// Any bytes: 16 for an IPv6 address, 4 for an IPv4 one, one for the policy
/// (bit 0 allows private targets, bit 1 names this server's own port 80 and
/// the address as its own listener), the rest a host spelling.
///
/// Every form of an IPv4 address keeps its class; a host the URL parser reads
/// as an address takes the class of that address, and an address read again
/// from its own text keeps it; `127.x.x.x`, `0.x.x.x`, `::1` and `::` are never
/// public whatever carries them; a more private reference never refuses what
/// a less private one allows; the operator's own URL is never refused; the
/// addresses an admission keeps are each allowed and a refusal says that all
/// were not.
pub fn hls_target_bytes(data: &[u8]) -> Result<(), String> {
    let take = |from: usize, n: usize| data.get(from..from + n).unwrap_or_default();
    let mut v6 = [0u8; 16];
    v6.iter_mut().zip(take(0, 16)).for_each(|(slot, byte)| *slot = *byte);
    let mut v4 = [0u8; 4];
    v4.iter_mut().zip(take(16, 4)).for_each(|(slot, byte)| *slot = *byte);
    let flags = data.get(20).copied().unwrap_or(0);
    let text = String::from_utf8_lossy(data.get(21..).unwrap_or_default()).chars().take(80).collect::<String>();
    let (v6, v4) = (Ipv6Addr::from(v6), Ipv4Addr::from(v4));

    let base = classify(IpAddr::V4(v4));
    for wrapped in carried(v4) {
        let got = classify(IpAddr::V6(wrapped));
        // The compatible form of a few addresses is an address of its own
        // (`::1` is loopback, `::` unspecified): never less private.
        if got != base && !(wrapped.segments().iter().take(6).all(|s| *s == 0) && got >= base) {
            return Err(format!("{v4} is {base:?} and {wrapped} is {got:?}"));
        }
    }
    let loopback_v4 = matches!(v4.octets(), [127 | 0, ..]);
    if loopback_v4 && base != Class::Loopback {
        return Err(format!("{v4} is {base:?}"));
    }
    if (v6.is_loopback()
        || v6.is_unspecified()
        || v6.to_ipv4_mapped().is_some_and(|m| matches!(m.octets(), [127 | 0, ..])))
        && classify(IpAddr::V6(v6)) != Class::Loopback
    {
        return Err(format!("{v6} is {:?}", classify(IpAddr::V6(v6))));
    }

    match host_of(&text) {
        Some(Host::Ipv4(ip)) => {
            let class = classify(IpAddr::V4(ip));
            let again = host_of(&ip.to_string());
            if again != Some(Host::Ipv4(ip)) || (matches!(ip.octets(), [127 | 0, ..]) && class != Class::Loopback) {
                return Err(format!("{text:?} is {ip} ({class:?})"));
            }
        }
        Some(Host::Ipv6(ip)) => {
            let again = host_of(&format!("[{ip}]"));
            if again != Some(Host::Ipv6(ip)) {
                return Err(format!("{text:?} is {ip}, read again as {again:?}"));
            }
        }
        Some(Host::Domain(name)) if classify_name(&name).is_some_and(|class| class != Class::Loopback) => {
            return Err(format!("{name:?} is a name below localhost but not loopback"));
        }
        Some(Host::Domain(_)) | None => {}
    }

    let own_port = 80;
    let policy = Policy {
        allow_private: flags & 1 != 0,
        own: if flags & 2 != 0 {
            OwnEndpoints { ports: vec![own_port], addrs: vec![IpAddr::V4(v4)], wildcard: vec![] }
        } else {
            OwnEndpoints::default()
        },
    };
    let targets = [SocketAddr::new(IpAddr::V4(v4), own_port), SocketAddr::new(IpAddr::V6(v6), 8080)];
    for target in targets {
        let class = classify(target.ip());
        let mut allowed_below = false;
        for reference in CLASSES {
            let gate = policy.gate(reference, false);
            let allowed = policy.permit(&gate, target).is_ok();
            if allowed_below && !allowed {
                return Err(format!("{target} is allowed from a less private playlist and not from {reference:?}"));
            }
            allowed_below |= allowed;
            let own_hit = flags & 2 != 0 && target.port() == own_port && reference != Class::Loopback;
            if !own_hit && allowed != (policy.allow_private || class <= reference) {
                return Err(format!("{target} ({class:?}) from {reference:?}: allowed {allowed}"));
            }
            let exempt = policy.gate(reference, true);
            if policy.permit(&exempt, target).is_err() {
                return Err(format!("{target}: the operator's own URL was refused"));
            }
            let all = policy.admit(&gate, targets.to_vec());
            match all {
                Ok(kept) => {
                    if let Some(bad) = kept.iter().find(|a| !targets.contains(a) || policy.permit(&gate, **a).is_err())
                    {
                        return Err(format!("{bad} was kept and is not allowed"));
                    }
                }
                Err(_) => {
                    if targets.iter().any(|a| policy.permit(&gate, *a).is_ok()) {
                        return Err("every address was refused and one is allowed".into());
                    }
                }
            }
        }
    }
    Ok(())
}
