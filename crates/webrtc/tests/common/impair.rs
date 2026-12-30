//! The lossy network of the real-path tests (F29 WQ3): a shim around the socket
//! a test peer sends from, the Rust twin of the bench's relay
//! (`bench/clients/udp_impair.py`) for what a test needs of it - loss, bursts of
//! loss, a datagram one late, a datagram twice - seeded, with every outcome
//! counted. Delay and rate limits are the bench relay's: a test asserts on what
//! arrives, not on when.

use std::net::SocketAddr;

use tokio::net::UdpSocket;

/// What the network does, in percent of the datagrams.
#[derive(Debug, Clone, Copy, Default)]
pub struct Faults {
    /// Datagrams lost.
    pub loss: u64,
    /// Datagrams lost in a row once one is (0 and 1 both mean one); the loss
    /// rate stays `loss`.
    pub burst: u64,
    /// Datagrams held until the next one has left (reordered by one).
    pub late: u64,
    /// Datagrams delivered twice.
    pub twice: u64,
}

/// What was done with the datagrams so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counted {
    pub seen: u64,
    pub lost: u64,
    pub late: u64,
    pub twice: u64,
}

/// One direction of a lossy network.
pub struct Impaired {
    faults: Faults,
    random: u64,
    burst_left: u64,
    held: Option<(Vec<u8>, SocketAddr)>,
    pub counted: Counted,
}

impl Impaired {
    pub fn new(faults: Faults, seed: u64) -> Self {
        // xorshift never leaves zero: a seed of zero takes a fixed one.
        let random = if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed };
        Self { faults, random, burst_left: 0, held: None, counted: Counted::default() }
    }

    fn roll(&mut self, of: u64) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random % of
    }

    /// What leaves the network for one datagram given to it, in the order it
    /// leaves: nothing (lost, or held), itself once or twice, then the one held.
    pub fn pass(&mut self, data: &[u8], to: SocketAddr) -> Vec<(Vec<u8>, SocketAddr)> {
        let Faults { loss, burst, late, twice } = self.faults;
        let burst = burst.max(1);
        self.counted.seen += 1;
        if self.burst_left > 0 {
            self.burst_left -= 1;
            self.counted.lost += 1;
            return Vec::new();
        }
        // A burst starts `burst` times more rarely than a single loss would.
        if loss > 0 && self.roll(100 * burst) < loss {
            self.burst_left = burst - 1;
            self.counted.lost += 1;
            return Vec::new();
        }
        let roll = if late + twice > 0 { self.roll(100) } else { 100 };
        let mut out = Vec::new();
        if roll < late {
            self.counted.late += 1;
            out.extend(self.held.replace((data.to_vec(), to)));
            return out;
        }
        out.push((data.to_vec(), to));
        if roll < late + twice {
            self.counted.twice += 1;
            out.push((data.to_vec(), to));
        }
        out.extend(self.held.take());
        out
    }

    /// `pass`, sent from `socket`.
    pub async fn send(&mut self, socket: &UdpSocket, data: &[u8], to: SocketAddr) {
        for (bytes, to) in self.pass(data, to) {
            let _ = socket.send_to(&bytes, to).await;
        }
    }
}
