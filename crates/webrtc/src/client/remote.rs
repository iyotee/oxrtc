//! What of the peer's admitted candidates the session's I/O acts on: the TCP
//! passive ones to connect to, whether any goes over UDP, and the addresses a
//! relay needs a permission for.

use std::net::{IpAddr, SocketAddr};

use oxrtc_core::peer::MAX_CANDIDATES_PER_SESSION;

use super::tcp_active::{MAX_ATTEMPTS, is_udp, passive_tcp};

#[derive(Debug, Default)]
pub(crate) struct Remotes {
    /// TCP passive candidates, each once, the first [`MAX_ATTEMPTS`].
    pub(crate) tcp: Vec<SocketAddr>,
    /// Whether the peer listed a UDP candidate.
    pub(crate) udp: bool,
    ips: Vec<IpAddr>,
    /// Addresses noted since [`Self::take_new`].
    new: usize,
}

impl Remotes {
    /// One candidate line that passed the admission rule.
    pub(crate) fn note(&mut self, line: &str) {
        self.udp |= is_udp(line);
        if let Some(addr) = passive_tcp(line)
            && self.tcp.len() < MAX_ATTEMPTS
            && !self.tcp.contains(&addr)
        {
            self.tcp.push(addr);
        }
        let address = line.split_ascii_whitespace().nth(4).and_then(|a| a.parse::<IpAddr>().ok());
        if let Some(ip) = address
            && self.ips.len() < MAX_CANDIDATES_PER_SESSION
            && !self.ips.contains(&ip)
        {
            self.ips.push(ip);
            self.new += 1;
        }
    }

    /// The candidates of an SDP the admission rule has filtered.
    pub(crate) fn note_sdp(&mut self, sdp: &str) {
        sdp.lines().filter(|l| l.starts_with("a=candidate:")).for_each(|line| self.note(line));
    }

    /// The addresses not handed out yet.
    pub(crate) fn take_new(&mut self) -> Vec<IpAddr> {
        let start = self.ips.len() - std::mem::take(&mut self.new);
        self.ips.get(start..).map(<[IpAddr]>::to_vec).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_passive_candidates_are_kept_once_and_bounded() {
        let mut remotes = Remotes::default();
        let tcp = |port: u16| format!("a=candidate:1 1 tcp 1 192.0.2.7 {port} typ host tcptype passive");
        remotes.note_sdp(&format!("v=0\r\n{}\r\n{}\r\n", tcp(1000), tcp(1000)));
        assert_eq!((remotes.tcp.len(), remotes.udp), (1, false));
        (1001..1020).for_each(|port| remotes.note(&tcp(port)));
        assert_eq!(remotes.tcp.len(), MAX_ATTEMPTS);
        remotes.note("candidate:2 1 UDP 1 192.0.2.8 4000 typ host");
        assert!(remotes.udp);
        assert_eq!(remotes.take_new().len(), 2, "each address once: the TCP one and the UDP one");
        remotes.note("candidate:2 1 udp 1 192.0.2.9 4000 typ host");
        assert_eq!(remotes.take_new().len(), 1, "only the new one");
        assert!(remotes.take_new().is_empty());
    }
}
