//! The forms go2rtc's `webrtc.candidates` takes beyond an address
//! (internal/webrtc/README.md, "Full configuration"):
//!
//! - `stun:8555`: the public address a STUN server sees this machine as, with
//!   the port written (a port forwarded by the router). go2rtc asks STUN for
//!   the public IP every five minutes; here it is the one the STUN servers of
//!   `webrtc.ice_servers` already learn for the shared socket and ask again
//!   every five minutes (`turn::reflexive`), so nothing more is sent.
//! - `home.duckdns.org:8555`: a name, resolved at start and again every
//!   [`REFRESH`], for an address that changes (go2rtc resolves it for each
//!   answer, which blocks the answer on the resolver).
//!
//! Everything is bounded: at most [`MAX_NAMES`] names, [`LOOKUP`] to resolve one, and
//! the first IPv4 address of a name (its first, when it has none), as go2rtc
//! takes the first.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tracing::{debug, info, warn};

/// Most names resolved.
pub(crate) const MAX_NAMES: usize = 8;
/// How long a name is given to resolve.
const LOOKUP: Duration = Duration::from_secs(3);
/// How often the names are resolved again.
pub(crate) const REFRESH: Duration = Duration::from_secs(300);
/// Longest name (DNS's).
const MAX_NAME_BYTES: usize = 253;

/// What an entry of `webrtc.candidates` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Extra {
    /// `ip`, `ip:port`, `[v6]:port`.
    Address(String),
    /// `name:port` (the listen port when none).
    Name(String, Option<u16>),
    /// `stun:port`, or `stun` (the listen port).
    Stun(Option<u16>),
}

/// The candidates of a configuration, by kind, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Extras {
    pub(crate) addresses: Vec<String>,
    pub(crate) names: Vec<(String, Option<u16>)>,
    pub(crate) stun: Vec<Option<u16>>,
}

/// Reads one entry; `None` for what is no address, no name and no `stun`.
pub(crate) fn classify(raw: &str) -> Option<Extra> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower == "stun" {
        return Some(Extra::Stun(None));
    }
    if let Some(port) = lower.strip_prefix("stun:") {
        return port.parse().ok().map(|p| Extra::Stun(Some(p)));
    }
    if raw.parse::<SocketAddr>().is_ok() || raw.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_ok()
    {
        return Some(Extra::Address(raw.to_owned()));
    }
    let (host, port) = match raw.rsplit_once(':') {
        Some((host, port)) => (host, Some(port.parse::<u16>().ok()?)),
        None => (raw, None),
    };
    let name_ok = !host.is_empty()
        && host.len() <= MAX_NAME_BYTES
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                && !label.starts_with('-')
        })
        // An address that is not one (1.2.3.4.5, 999.1.1.1) is a mistake, not a name.
        && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    name_ok.then(|| Extra::Name(host.to_owned(), port))
}

impl Extras {
    /// `candidates` sorted by kind; what is none of them is warned about
    /// (once, without its text beyond 64 characters), names past [`MAX_NAMES`] too.
    pub(crate) fn of(candidates: &[String]) -> Self {
        let mut out = Self::default();
        for raw in candidates {
            match classify(raw) {
                Some(Extra::Address(address)) => out.addresses.push(address),
                Some(Extra::Name(name, port)) if out.names.len() < MAX_NAMES => out.names.push((name, port)),
                Some(Extra::Name(..)) => {
                    warn!(max = MAX_NAMES, "webrtc.candidates: too many names, the rest are left out")
                }
                Some(Extra::Stun(port)) => out.stun.push(port),
                None => warn!(candidate = %raw.chars().take(64).collect::<String>(), "ignoring an unusable candidate"),
            }
        }
        out
    }
}

/// The names of `names` resolved, as `ip:port` (`port` for those that have none),
/// all together, within [`LOOKUP`] each. A name that does not resolve is left out.
pub(crate) async fn resolve(names: &[(String, Option<u16>)], port: u16) -> Vec<String> {
    let mut lookups = tokio::task::JoinSet::new();
    for (index, (name, named)) in names.iter().enumerate() {
        let (name, port) = (name.clone(), named.unwrap_or(port));
        lookups.spawn(async move {
            let found = tokio::time::timeout(LOOKUP, tokio::net::lookup_host((name.as_str(), port))).await;
            let address = match found {
                Ok(Ok(addresses)) => {
                    let all: Vec<SocketAddr> = addresses.collect();
                    all.iter().find(|a| a.is_ipv4()).or_else(|| all.first()).copied()
                }
                Ok(Err(error)) => {
                    debug!(%error, "webrtc.candidates: a name does not resolve");
                    None
                }
                Err(_) => {
                    debug!("webrtc.candidates: a name took too long to resolve");
                    None
                }
            };
            (index, address.map(|a| a.to_string()))
        });
    }
    let mut found: Vec<(usize, String)> = Vec::new();
    while let Some(done) = lookups.join_next().await {
        if let Ok((index, Some(address))) = done {
            found.push((index, address));
        }
    }
    found.sort();
    found.into_iter().map(|(_, address)| address).collect()
}

/// Says what changed between two resolutions, once each, at the info level.
pub(crate) fn report(before: &[String], after: &[String]) {
    if before != after {
        info!(before = ?before, after = ?after, "webrtc.candidates: names resolved");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_is_told_from_the_others() {
        for (raw, expected) in [
            ("192.168.1.20", Extra::Address("192.168.1.20".into())),
            ("203.0.113.5:8555", Extra::Address("203.0.113.5:8555".into())),
            ("[2001:db8::1]:8555", Extra::Address("[2001:db8::1]:8555".into())),
            ("2001:db8::1", Extra::Address("2001:db8::1".into())),
            ("stun:8555", Extra::Stun(Some(8555))),
            ("STUN:9", Extra::Stun(Some(9))),
            ("stun", Extra::Stun(None)),
            ("home.duckdns.org:8555", Extra::Name("home.duckdns.org".into(), Some(8555))),
            ("camera_gateway", Extra::Name("camera_gateway".into(), None)),
            ("a-b.example.com", Extra::Name("a-b.example.com".into(), None)),
        ] {
            assert_eq!(classify(raw), Some(expected), "{raw}");
        }
        for junk in [
            "",
            "  ",
            "stun:",
            "stun:99999",
            "stun:abc",
            "1.2.3.4.5",
            "999.1.1.1",
            "bad name",
            "-x.com",
            "a..b",
            "host:99999",
            "host:",
            "a/b",
            "ho st:1",
        ] {
            assert_eq!(classify(junk), None, "{junk:?}");
        }
        assert_eq!(classify(&"a".repeat(64)), None, "a label of 64");
        assert_eq!(classify(&format!("{}.com", "a.".repeat(130))), None, "a name over 253 bytes");
    }

    #[test]
    fn the_candidates_are_sorted_by_kind_and_bounded() {
        let mut list: Vec<String> =
            vec!["10.0.0.1".into(), "stun:8555".into(), "home.example.com:8555".into(), "???".into()];
        list.extend((0..MAX_NAMES + 3).map(|i| format!("n{i}.example.com:1")));
        let extras = Extras::of(&list);
        assert_eq!(extras.addresses, ["10.0.0.1"]);
        assert_eq!(extras.stun, [Some(8555)]);
        assert_eq!(extras.names.len(), MAX_NAMES, "{:?}", extras.names);
        assert_eq!(extras.names[0], ("home.example.com".to_owned(), Some(8555)));
    }

    #[tokio::test]
    async fn names_resolve_together_and_one_that_does_not_is_left_out() {
        let names = [
            ("localhost".to_owned(), Some(4000)),
            ("no-such-host.invalid".to_owned(), None),
            ("127.0.0.1".to_owned(), None),
        ];
        let found = resolve(&names[..2], 8555).await;
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].ends_with(":4000") && (found[0].starts_with("127.0.0.1") || found[0].starts_with("[::1]")),
            "{found:?}"
        );
        // No port written: the listen port.
        let found = resolve(&[("localhost".to_owned(), None)], 8555).await;
        assert!(found[0].ends_with(":8555"), "{found:?}");
        assert!(resolve(&[], 1).await.is_empty());
    }
}
