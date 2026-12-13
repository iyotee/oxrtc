//! The interarrival jitter of a stream's RTP packets (RFC 3550, 6.4.1), which
//! `GET /api/streams` shows as `jitter_ms`.
//!
//! MediaMTX 1.21.3 reports it for a static source over TCP as well as over UDP
//! (`inboundRTPPacketsJitter`, measured: 672 clock units on a 90 kHz stream
//! interleaved in the RTSP connection), so a source here measures it whatever
//! carries the media. Over TCP it is a measure of the camera and of the
//! network's buffering together, which is what the figure means for a reader.

use std::num::NonZeroU32;
use std::time::Instant;

/// A difference between the arrival gap and the timestamp gap of two
/// consecutive packets above this is the camera starting its timestamps over
/// (or a pause in its stream), not jitter: the next packet is the new
/// reference and the figure is left alone. A jump of an hour would otherwise
/// show minutes of jitter for the next few hundred packets.
const DISCONTINUITY_SECS: f64 = 5.0;

/// One stream's running figure.
#[derive(Debug, Default)]
pub(crate) struct Jitter {
    /// When and at which timestamp the previous packet came.
    last: Option<(Instant, i64)>,
    /// `J` of the RFC, in seconds.
    seconds: f64,
}

impl Jitter {
    /// A packet of the stream: `timestamp` is retina's extended RTP timestamp
    /// in `clock_rate` units, `arrival` when it was read.
    pub(crate) fn packet(&mut self, arrival: Instant, timestamp: i64, clock_rate: NonZeroU32) {
        let Some((last_arrival, last_timestamp)) = self.last.replace((arrival, timestamp)) else { return };
        let arrived = arrival.saturating_duration_since(last_arrival).as_secs_f64();
        let sent = (timestamp.saturating_sub(last_timestamp)) as f64 / f64::from(clock_rate.get());
        let difference = (arrived - sent).abs();
        if difference > DISCONTINUITY_SECS {
            return;
        }
        self.seconds += (difference - self.seconds) / 16.0;
    }

    /// The figure so far, in microseconds; zero until the second packet.
    pub(crate) fn micros(&self) -> u64 {
        (self.seconds * 1_000_000.0).round() as u64
    }

    /// Whether two packets have come, so that a figure exists.
    pub(crate) fn measured(&self) -> bool {
        self.seconds > 0.0
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const HZ: NonZeroU32 = NonZeroU32::new(90_000).unwrap();

    /// Packets sent every `step` clock units that arrive after `gaps`, each
    /// gap in milliseconds.
    fn run(jitter: &mut Jitter, start: Instant, step: i64, gaps: &[u64]) {
        let (mut at, mut ts) = (start, 0_i64);
        jitter.packet(at, ts, HZ);
        for gap in gaps {
            at += Duration::from_millis(*gap);
            ts += step;
            jitter.packet(at, ts, HZ);
        }
    }

    #[test]
    fn a_steady_stream_has_none() {
        let mut jitter = Jitter::default();
        // 40 ms apart on a 90 kHz clock is 3600 units.
        run(&mut jitter, Instant::now(), 3600, &[40; 200]);
        assert_eq!(jitter.micros(), 0);
        assert!(!jitter.measured());
    }

    #[test]
    fn the_first_packet_has_no_figure() {
        let mut jitter = Jitter::default();
        jitter.packet(Instant::now(), 12_345, HZ);
        assert_eq!(jitter.micros(), 0);
    }

    #[test]
    fn a_constant_error_of_8_ms_converges_on_8_ms() {
        // Packets 48 ms apart that were sent 40 ms apart: D is 8 ms each time
        // and J moves one sixteenth of the way to it per packet.
        let mut jitter = Jitter::default();
        run(&mut jitter, Instant::now(), 3600, &[48; 400]);
        let micros = jitter.micros();
        assert!((7_990..=8_010).contains(&micros), "{micros}");
        assert!(jitter.measured());
    }

    #[test]
    fn one_late_packet_moves_it_by_a_sixteenth_and_it_decays() {
        let mut jitter = Jitter::default();
        // Steady, one packet 16 ms late (D = 16 ms, then the next one is 16 ms
        // early: D = 16 ms again), then steady.
        run(&mut jitter, Instant::now(), 3600, &[40, 40, 56, 24, 40, 40]);
        let after = jitter.micros();
        // Two differences of 16 ms: 1 ms, then 1 ms + 15/16 ms = 1.9375 ms; the
        // two steady packets after them took it down by a sixteenth each.
        assert!((1_690..=1_720).contains(&after), "{after}");
        let mut more = Jitter::default();
        run(&mut more, Instant::now(), 3600, &[40, 40, 56, 24, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40]);
        assert!(more.micros() < after, "{} < {after}", more.micros());
    }

    #[test]
    fn a_restart_of_the_timestamps_is_not_jitter() {
        let mut jitter = Jitter::default();
        let now = Instant::now();
        run(&mut jitter, now, 3600, &[40; 50]);
        // The camera starts its clock over: an hour of difference.
        jitter.packet(now + Duration::from_millis(2_040), -3_600 * 90_000, HZ);
        assert_eq!(jitter.micros(), 0);
        // The next packet is read against the new reference.
        jitter.packet(now + Duration::from_millis(2_080), -3_600 * 90_000 + 3600, HZ);
        assert_eq!(jitter.micros(), 0);
    }

    proptest::proptest! {
        /// Whatever a camera sends (any timestamps, any clock rate, any gaps),
        /// the figure is finite and never above the discontinuity bound: J
        /// moves a sixteenth of the way toward a difference of at most 5 s.
        #[test]
        fn any_packets_give_a_bounded_figure(
            rate in 1_u32..=u32::MAX,
            packets in proptest::collection::vec((0_u64..20_000, proptest::num::i64::ANY), 0..200),
        ) {
            let rate = NonZeroU32::new(rate).unwrap();
            let mut jitter = Jitter::default();
            let mut at = Instant::now();
            for (gap_ms, timestamp) in packets {
                at += Duration::from_millis(gap_ms);
                jitter.packet(at, timestamp, rate);
                proptest::prop_assert!(jitter.micros() <= 5_000_000, "{}", jitter.micros());
            }
        }
    }

    #[test]
    fn an_extreme_timestamp_cannot_overflow_or_produce_a_nonsense_figure() {
        let mut jitter = Jitter::default();
        let now = Instant::now();
        jitter.packet(now, i64::MIN, HZ);
        jitter.packet(now + Duration::from_millis(1), i64::MAX, HZ);
        jitter.packet(now + Duration::from_millis(2), i64::MIN, HZ);
        assert_eq!(jitter.micros(), 0);
    }
}
