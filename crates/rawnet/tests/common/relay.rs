//! A deterministic UDP relay between an encoder and a listening source: it
//! drops, swaps neighbours and duplicates datagrams by a seeded generator, so
//! a run that lost three packets lost the same three the next time.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// What the relay does, in thousandths of the datagrams.
#[derive(Clone, Copy, Debug)]
pub struct Impairment {
    pub drop: u32,
    pub swap: u32,
    pub duplicate: u32,
    pub seed: u64,
}

/// What it did.
#[derive(Default, Debug)]
pub struct Tally {
    pub seen: AtomicU64,
    pub dropped: AtomicU64,
    pub swapped: AtomicU64,
    pub duplicated: AtomicU64,
}

pub struct Relay {
    pub port: u16,
    pub tally: Arc<Tally>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn next(state: &mut u64) -> u64 {
    // xorshift64*
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    state.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

impl Relay {
    /// Starts a relay that forwards what it receives to `target`.
    pub fn start(target: SocketAddr, impairment: Impairment) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let port = socket.local_addr().unwrap().port();
        let (stop, tally) = (Arc::new(AtomicBool::new(false)), Arc::new(Tally::default()));
        let (stop_in, tally_in) = (stop.clone(), tally.clone());
        let thread = std::thread::spawn(move || {
            let out = UdpSocket::bind("127.0.0.1:0").unwrap();
            let mut state = impairment.seed | 1;
            let mut buf = vec![0_u8; 65_536];
            let mut held: Option<Vec<u8>> = None;
            while !stop_in.load(Ordering::Relaxed) {
                let Ok((n, _)) = socket.recv_from(&mut buf) else { continue };
                tally_in.seen.fetch_add(1, Ordering::Relaxed);
                let datagram = buf[..n].to_vec();
                let roll = u32::try_from(next(&mut state) % 1000).unwrap();
                if roll < impairment.drop {
                    tally_in.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                if roll < impairment.drop + impairment.swap && held.is_none() {
                    held = Some(datagram);
                    tally_in.swapped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let _ = out.send_to(&datagram, target);
                if roll >= 1000 - impairment.duplicate {
                    tally_in.duplicated.fetch_add(1, Ordering::Relaxed);
                    let _ = out.send_to(&datagram, target);
                }
                if let Some(later) = held.take() {
                    let _ = out.send_to(&later, target);
                }
            }
        });
        Self { port, tally, stop, thread: Some(thread) }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
