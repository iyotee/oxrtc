use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use super::*;

const HZ: NonZeroU32 = NonZeroU32::new(90_000).unwrap();

fn sender(n: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 40_000 + n))
}

/// An RTP packet: payload type, sequence number, timestamp, SSRC, payload.
fn rtp(pt: u8, seq: u16, ts: u32, ssrc: u32) -> Vec<u8> {
    let mut packet = vec![0x80, pt];
    packet.extend_from_slice(&seq.to_be_bytes());
    packet.extend_from_slice(&ts.to_be_bytes());
    packet.extend_from_slice(&ssrc.to_be_bytes());
    packet.extend_from_slice(&seq.to_be_bytes());
    packet
}

fn receiver() -> Receiver {
    Receiver::new(&[(0, 96, HZ), (1, 97, HZ)], 50_000)
}

/// The sequence numbers delivered, in order.
struct Sink(Vec<(usize, u16)>);

impl Sink {
    fn take(&mut self) -> Vec<u16> {
        self.0.drain(..).map(|(_, seq)| seq).collect()
    }
}

fn feed(r: &mut Receiver, sink: &mut Sink, now: Instant, from: SocketAddr, packet: &[u8]) -> Result<(), NewSender> {
    let mut deliver = |track: usize, data: &[u8]| {
        let seq = u16::from_be_bytes([data[2], data[3]]);
        sink.0.push((track, seq));
    };
    r.push(now, from, packet, &mut deliver)
}

fn poll(r: &mut Receiver, sink: &mut Sink, now: Instant) {
    let mut deliver = |track: usize, data: &[u8]| {
        let seq = u16::from_be_bytes([data[2], data[3]]);
        sink.0.push((track, seq));
    };
    r.poll(now, &mut deliver);
}

#[test]
fn packets_in_order_pass_straight_through() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    for seq in 10..15 {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    assert_eq!(sink.take(), [10, 11, 12, 13, 14]);
    assert_eq!(r.counts().packets, 5);
    assert_eq!(r.counts().lost, 0);
    assert!(r.deadline().is_none());
}

#[test]
fn the_tracks_are_told_apart_by_payload_type() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 1, 0, 7)).unwrap();
    feed(&mut r, &mut sink, t, sender(1), &rtp(97, 500, 0, 8)).unwrap();
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 2, 0, 7)).unwrap();
    assert_eq!(sink.0, [(0, 1), (1, 500), (0, 2)]);
}

#[test]
fn a_packet_that_came_late_is_put_back_in_order() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    for seq in [1, 2, 4, 5, 3, 6] {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    assert_eq!(sink.take(), [1, 2, 3, 4, 5, 6]);
    assert_eq!((r.counts().reordered, r.counts().lost), (2, 0));
}

#[test]
fn a_gap_is_given_up_after_the_wait_and_counted_as_lost() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    for seq in [1, 2, 5, 6] {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    assert_eq!(sink.take(), [1, 2]);
    assert_eq!(r.deadline(), Some(t + REORDER_WAIT));
    poll(&mut r, &mut sink, t + REORDER_WAIT - Duration::from_millis(1));
    assert!(sink.take().is_empty(), "not before the wait is over");
    poll(&mut r, &mut sink, t + REORDER_WAIT);
    assert_eq!(sink.take(), [5, 6]);
    assert_eq!(r.counts().lost, 2);
    // The packet that comes after all that is late, not a duplicate.
    feed(&mut r, &mut sink, t + REORDER_WAIT, sender(1), &rtp(96, 3, 0, 7)).unwrap();
    assert_eq!((r.counts().late, r.counts().duplicate), (1, 0));
    assert!(sink.take().is_empty());
}

#[test]
fn a_full_window_gives_up_without_waiting() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 100, 0, 7)).unwrap();
    // 101 never comes; 102 to 133 fill the window.
    for seq in 102..134 {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    let delivered = sink.take();
    assert_eq!(delivered.first(), Some(&100));
    assert_eq!(delivered.get(1), Some(&102));
    assert_eq!(delivered.last(), Some(&133));
    assert_eq!(r.counts().lost, 1);
}

#[test]
fn a_packet_far_ahead_gives_up_everything_before_it() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    for seq in [1, 3] {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 200, 0, 7)).unwrap();
    assert_eq!(sink.take(), [1, 3, 200]);
    assert_eq!(r.counts().lost, 1 + 196);
}

#[test]
fn a_duplicate_is_told_from_a_late_packet() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    for seq in [1, 2, 3, 3, 2, 5, 5] {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    assert_eq!(sink.take(), [1, 2, 3]);
    assert_eq!(r.counts().duplicate, 3);
}

#[test]
fn sequence_numbers_wrap() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    for seq in [65_534, 65_535, 1, 0] {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    assert_eq!(sink.take(), [65_534, 65_535, 0, 1]);
    assert_eq!(r.counts().lost, 0);
}

#[test]
fn a_jump_beyond_any_loss_is_a_sender_starting_over() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 100, 0, 7)).unwrap();
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 30_000, 0, 7)).unwrap();
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 30_001, 0, 7)).unwrap();
    assert_eq!(sink.take(), [100, 30_000, 30_001]);
    assert_eq!(r.counts().lost, 0);
}

#[test]
fn a_second_sender_is_ignored_while_the_first_talks() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 1, 0, 7)).unwrap();
    feed(&mut r, &mut sink, t, sender(2), &rtp(96, 2, 0, 666)).unwrap();
    feed(&mut r, &mut sink, t + Duration::from_secs(1), sender(2), &rtp(96, 3, 0, 666)).unwrap();
    feed(&mut r, &mut sink, t + Duration::from_secs(1), sender(1), &rtp(96, 2, 0, 7)).unwrap();
    assert_eq!(sink.take(), [1, 2]);
    assert_eq!(r.counts().dropped, 2);
    assert_eq!(r.peer(), Some(sender(1)));
}

#[test]
fn a_new_sender_is_taken_after_the_first_was_silent() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    feed(&mut r, &mut sink, t, sender(1), &rtp(96, 1, 0, 7)).unwrap();
    let late = t + LOCK_RELEASE;
    assert_eq!(feed(&mut r, &mut sink, late, sender(2), &rtp(96, 1, 0, 666)), Err(NewSender { track: 0 }));
    // The other track was never locked: it is not the one that restarted.
    feed(&mut r, &mut sink, late, sender(2), &rtp(97, 1, 0, 9)).unwrap();
}

#[test]
fn what_is_not_rtp_is_dropped_and_rtcp_is_counted() {
    let (mut r, mut sink, t) = (receiver(), Sink(vec![]), Instant::now());
    let mut report = vec![0x80, 200];
    report.extend_from_slice(&[0; 26]);
    for datagram in [&[][..], &[0x80][..], &[0x40; 20][..], &rtp(50, 1, 0, 7)[..], &rtp(96, 1, 0, 7)[..11], &report[..]]
    {
        feed(&mut r, &mut sink, t, sender(1), datagram).unwrap();
    }
    assert!(sink.take().is_empty());
    assert_eq!((r.counts().dropped, r.counts().control, r.counts().packets), (5, 1, 0));
}

#[test]
fn a_header_longer_than_the_datagram_is_refused() {
    let mut csrc = rtp(96, 1, 0, 7);
    csrc[0] |= 0x0f;
    assert!(header(&csrc).is_none());
    let mut padded = rtp(96, 1, 0, 7);
    padded[0] |= 0x20;
    let last = padded.len() - 1;
    padded[last] = 200;
    assert!(header(&padded).is_none());
    padded[last] = 0;
    assert!(header(&padded).is_none(), "padding of zero bytes is not valid");
    padded[last] = 2;
    assert!(header(&padded).is_some());
    let mut extension = rtp(96, 1, 0, 7)[..12].to_vec();
    extension[0] |= 0x10;
    extension.extend_from_slice(&[0xbe, 0xde, 0, 1, 1, 2, 3, 4, 9]);
    assert!(header(&extension).is_some());
    extension.truncate(extension.len() - 3);
    assert!(header(&extension).is_none());
}

#[test]
fn what_comes_faster_than_the_ceiling_is_shed() {
    let mut r = Receiver::new(&[(0, 96, HZ)], 10);
    let (mut sink, t) = (Sink(vec![]), Instant::now());
    for seq in 0..25 {
        feed(&mut r, &mut sink, t, sender(1), &rtp(96, seq, 0, 7)).unwrap();
    }
    assert_eq!(sink.take().len(), 10);
    assert_eq!((r.counts().shed, r.counts().dropped), (15, 15));
    // The next second starts with a clean count.
    feed(&mut r, &mut sink, t + Duration::from_millis(1100), sender(1), &rtp(96, 100, 0, 7)).unwrap();
    assert_eq!(r.counts().shed, 15);
}

#[test]
fn the_jitter_of_even_packets_is_zero_and_a_late_one_shows() {
    let mut r = Receiver::new(&[(0, 96, HZ)], 50_000);
    let (mut sink, t) = (Sink(vec![]), Instant::now());
    for n in 0..20_u16 {
        let at = t + Duration::from_millis(40 * u64::from(n));
        feed(&mut r, &mut sink, at, sender(1), &rtp(96, n, u32::from(n) * 3600, 7)).unwrap();
    }
    assert!(r.jitter_us() < 50, "{}", r.jitter_us());
    feed(&mut r, &mut sink, t + Duration::from_millis(800 + 60), sender(1), &rtp(96, 20, 20 * 3600, 7)).unwrap();
    assert!(r.jitter_us() > 1000, "{}", r.jitter_us());
}

proptest::proptest! {
    #[test]
    fn any_datagrams_are_taken_without_panic_and_never_held_past_the_window(
        datagrams in proptest::collection::vec(
            (proptest::collection::vec(proptest::num::u8::ANY, 0..40), 0_u64..400, 0_u16..3),
            0..200,
        ),
        seqs in proptest::collection::vec((0_u16..70, 0_u8..4), 0..200),
    ) {
        let mut r = receiver();
        let (mut sink, t) = (Sink(vec![]), Instant::now());
        let mut now = t;
        for (bytes, step, who) in &datagrams {
            now += Duration::from_millis(*step);
            let _ = feed(&mut r, &mut sink, now, sender(*who), bytes);
            poll(&mut r, &mut sink, now);
        }
        for (seq, who) in &seqs {
            now += Duration::from_millis(7);
            let _ = feed(&mut r, &mut sink, now, sender(1), &rtp(96, *seq, 0, u32::from(*who)));
            poll(&mut r, &mut sink, now);
            for lane in &r.lanes {
                proptest::prop_assert!(lane.held.len() <= REORDER_PACKETS);
            }
        }
        poll(&mut r, &mut sink, now + Duration::from_secs(1));
        proptest::prop_assert!(r.deadline().is_none());
        let counts = r.counts();
        proptest::prop_assert!(u64::try_from(sink.0.len()).unwrap_or(0) <= counts.packets);
    }
}
