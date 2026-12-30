//! What a pulled session reports of its reception (F29 WP2): the counters of
//! str0m's receive streams once a second, the bitrate from the bytes the
//! session has counted, and the sequence-number gaps the engine sees.
//!
//! str0m answers the repair itself (`NACK`s, retransmissions, the reordering
//! window), so the counts here are what it did, read from its statistics
//! event rather than counted a second time.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use str0m::media::Mid;
use str0m::stats::MediaIngressStats;

use super::session::Shared;

/// How often str0m reports the receive streams, and the window of the bitrate.
pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default, Clone, Copy)]
struct Line {
    nacks: u64,
    firs: u64,
    plis: u64,
    jitter_ms: u64,
    rtt_ms: u64,
    clock_rate: u32,
}

/// The reception counters of every line of a session.
#[derive(Default)]
pub(crate) struct Reception {
    lines: HashMap<Mid, Line>,
    window: Option<(Instant, u64)>,
}

impl Reception {
    /// The clock rate of `mid`'s payload, to turn its jitter into time.
    pub(crate) fn clock(&mut self, mid: Mid, clock_rate: u32) {
        if self.lines.len() < super::frames::MAX_LINES || self.lines.contains_key(&mid) {
            self.lines.entry(mid).or_default().clock_rate = clock_rate;
        }
    }

    /// One statistics event of str0m for a line, folded into `shared`.
    pub(crate) fn ingress(&mut self, stats: &MediaIngressStats, shared: &Shared) {
        if self.lines.len() >= super::frames::MAX_LINES && !self.lines.contains_key(&stats.mid) {
            return;
        }
        let line = self.lines.entry(stats.mid).or_default();
        line.nacks = stats.nacks;
        line.firs = stats.firs;
        line.plis = stats.plis;
        line.rtt_ms = stats.rtt.map_or(0, |rtt| u64::try_from(rtt.as_millis()).unwrap_or(u64::MAX));
        let rate = u64::from(line.clock_rate.max(1));
        line.jitter_ms = u64::from(stats.jitter).saturating_mul(1000) / rate;
        let total = |pick: fn(&Line) -> u64| self.lines.values().map(pick).fold(0u64, u64::saturating_add);
        shared.nack_sent.store(total(|l| l.nacks), Ordering::Relaxed);
        // Our own requests are counted where they are made (a request that
        // str0m could not send is not one); str0m's count is the floor.
        shared.pli_sent.fetch_max(total(|l| l.plis), Ordering::Relaxed);
        shared.fir_sent.fetch_max(total(|l| l.firs), Ordering::Relaxed);
        shared.jitter_ms.store(self.lines.values().map(|l| l.jitter_ms).max().unwrap_or(0), Ordering::Relaxed);
        shared.rtt_ms.store(self.lines.values().map(|l| l.rtt_ms).max().unwrap_or(0), Ordering::Relaxed);
    }

    /// What str0m's last event said of `mid`: the retransmission requests sent, the round trip and the
    /// jitter, both in milliseconds (the line's own numbers, of which `ingress` keeps the worst).
    pub(crate) fn counts(&self, mid: Mid) -> Option<(u64, u64, u64)> {
        self.lines.get(&mid).map(|line| (line.nacks, line.rtt_ms, line.jitter_ms))
    }

    /// The bitrate over the window that ends at `now`, in bits per second,
    /// from the bytes the session counted; the window restarts when read.
    pub(crate) fn bitrate(&mut self, now: Instant, bytes: u64, shared: &Shared) {
        match self.window {
            Some((since, before)) if now.saturating_duration_since(since) >= INTERVAL => {
                let micros = u64::try_from(now.saturating_duration_since(since).as_micros()).unwrap_or(u64::MAX).max(1);
                let bits = bytes.saturating_sub(before).saturating_mul(8);
                shared.bitrate_bps.store(bits.saturating_mul(1_000_000) / micros, Ordering::Relaxed);
                self.window = Some((now, bytes));
            }
            Some(_) => {}
            None => self.window = Some((now, bytes)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bitrate_is_the_bytes_of_a_window_in_bits_per_second() {
        let (mut reception, shared, t0) = (Reception::default(), Shared::default(), Instant::now());
        reception.bitrate(t0, 0, &shared);
        reception.bitrate(t0 + Duration::from_millis(500), 100_000, &shared);
        assert_eq!(shared.bitrate_bps.load(Ordering::Relaxed), 0, "a window is not closed before a second");
        reception.bitrate(t0 + Duration::from_secs(2), 500_000, &shared);
        assert_eq!(shared.bitrate_bps.load(Ordering::Relaxed), 2_000_000);
        reception.bitrate(t0 + Duration::from_secs(3), 500_000, &shared);
        assert_eq!(shared.bitrate_bps.load(Ordering::Relaxed), 0, "a silent second is zero, not the last rate");
    }
}
