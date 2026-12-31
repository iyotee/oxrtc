use std::num::NonZeroU32;

use super::*;

const HZ: NonZeroU32 = NonZeroU32::new(90_000).unwrap();

pub(crate) fn rtp(seq: u16, ts: u32, ssrc: u32) -> Vec<u8> {
    let mut packet = vec![0x80, 96];
    packet.extend_from_slice(&seq.to_be_bytes());
    packet.extend_from_slice(&ts.to_be_bytes());
    packet.extend_from_slice(&ssrc.to_be_bytes());
    packet.extend_from_slice(&[1, 2, 3]);
    packet
}

fn track(queue: usize) -> (Arc<TrackIn>, mpsc::Receiver<Datagram>, Arc<Uplink>) {
    let (tx, rx) = mpsc::channel(queue);
    let uplink = Uplink::new();
    (TrackIn::new(uplink.clone(), 0, tx, HZ), rx, uplink)
}

#[test]
fn the_header_is_read_and_what_is_no_rtp_is_not() {
    assert_eq!(rtp_header(&rtp(7, 9, 0xabcd)), Some((7, 9, 0xabcd)));
    assert_eq!(rtp_header(rtp(7, 9, 1).get(..11).unwrap_or_default()), None);
    let mut wrong = rtp(1, 1, 1);
    wrong[0] = 0x40;
    assert_eq!(rtp_header(&wrong), None);
    assert_eq!(rtp_header(&[]), None);
}

#[tokio::test]
async fn the_first_packet_locks_the_ssrc_and_another_is_counted_and_dropped() {
    let (track, mut rx, _) = track(8);
    let now = Instant::now();
    assert_eq!(track.rtp(&rtp(1, 0, 0x1111), now), Taking::Queued);
    assert_eq!(track.rtp(&rtp(2, 3600, 0x2222), now), Taking::Foreign);
    assert_eq!(track.rtp(&rtp(2, 3600, 0x1111), now), Taking::Queued);
    assert_eq!(rx.recv().await.unwrap().seq, 1);
    assert_eq!(rx.recv().await.unwrap().seq, 2);
    assert!(rx.try_recv().is_err());
    assert_eq!(track.counts(), (2, 2));
}

#[tokio::test]
async fn a_packet_the_queue_cannot_take_does_not_lock_or_count() {
    let (track, _rx, _) = track(1);
    let now = Instant::now();
    assert_eq!(track.rtp(&rtp(1, 0, 5), now), Taking::Queued);
    assert_eq!(track.rtp(&rtp(2, 0, 5), now), Taking::Full);
    assert_eq!(track.counts().0, 1);
    // A first packet that found the queue full does not decide the SSRC.
    let (stranger, _rx2, _) = track_full();
    assert_eq!(stranger.rtp(&rtp(1, 0, 9), now), Taking::Full);
    assert_eq!(stranger.report(now), None);
}

fn track_full() -> (Arc<TrackIn>, mpsc::Receiver<Datagram>, Arc<Uplink>) {
    let (tx, rx) = mpsc::channel(1);
    let uplink = Uplink::new();
    tx.try_send(Datagram { track: 0, packet: Bytes::new(), seq: 0, at: Instant::now() }).unwrap();
    (TrackIn::new(uplink.clone(), 0, tx, HZ), rx, uplink)
}

#[tokio::test]
async fn a_datagram_that_is_no_rtp_is_malformed() {
    let (track, _rx, uplink) = track(8);
    assert_eq!(track.rtp(&[0x80; 5], Instant::now()), Taking::Malformed);
    assert!(uplink.last_heard().is_none());
}

#[tokio::test]
async fn a_sender_report_of_the_stream_is_kept_and_another_ssrcs_is_not() {
    let (track, _rx, _) = track(8);
    let now = Instant::now();
    // Before any media the stream has no SSRC: a report is nobody's.
    let before = [Packet::Sender { ssrc: 7, ntp_seconds: 1, ntp_fraction: 2, rtp: 3 }];
    assert_eq!(track.rtcp(&before, now), Taken::Foreign);
    track.rtp(&rtp(1, 0, 7), now);
    assert_eq!(track.rtcp(&before, now), Taken::Report);
    assert_eq!(track.sender().map(|s| (s.ntp_seconds, s.ntp_fraction, s.rtp)), Some((1, 2, 3)));
    let other = [Packet::Sender { ssrc: 8, ntp_seconds: 9, ntp_fraction: 9, rtp: 9 }];
    assert_eq!(track.rtcp(&other, now), Taken::Foreign);
    assert_eq!(track.sender().map(|s| s.rtp), Some(3));
    // The report comes back as the last-SR word of the next block.
    let (ssrc, block) = track.report(now).unwrap();
    assert_eq!((ssrc, block.last_sr), (7, 0x0001_0000));
}

#[tokio::test]
async fn a_goodbye_ends_the_publication_only_when_it_names_the_stream() {
    let (track, _rx, uplink) = track(8);
    let now = Instant::now();
    track.rtp(&rtp(1, 0, 7), now);
    assert_eq!(track.rtcp(&[Packet::Bye { sources: vec![99] }], now), Taken::Foreign);
    assert!(!uplink.bye.is_cancelled());
    assert_eq!(track.rtcp(&[Packet::Bye { sources: vec![99, 7] }], now), Taken::Goodbye);
    assert!(uplink.bye.is_cancelled());
}

#[tokio::test]
async fn the_uplink_remembers_when_it_last_heard() {
    let (track, _rx, uplink) = track(8);
    assert!(uplink.last_heard().is_none());
    let at = Instant::now();
    track.rtp(&rtp(1, 0, 7), at);
    let heard = uplink.last_heard().unwrap();
    assert!(heard >= at.checked_sub(Duration::from_millis(2)).unwrap() && heard <= at + Duration::from_millis(2));
}

#[tokio::test]
async fn a_report_before_the_first_packet_counts_only_for_the_ssrc_it_names() {
    // FFmpeg sends its first sender report before its first packet.
    let now = Instant::now();
    let (named, _rx, _) = track(8);
    let early = [Packet::Sender { ssrc: 7, ntp_seconds: 1, ntp_fraction: 2, rtp: 3 }];
    assert_eq!(named.rtcp(&early, now), Taken::Foreign);
    assert!(named.sender().is_none());
    named.rtp(&rtp(1, 0, 7), now);
    assert_eq!(named.sender().map(|s| s.rtp), Some(3));

    let (other, _rx2, _) = track(8);
    other.rtcp(&early, now);
    other.rtp(&rtp(1, 0, 8), now);
    assert!(other.sender().is_none(), "a report for another SSRC was adopted");
}

#[tokio::test]
async fn a_goodbye_of_one_track_leaves_the_others_publishing() {
    // A BYE is about one source (RFC 3550 6.6): the sound of a publisher may
    // end while its picture goes on.
    let (tx, _rx) = mpsc::channel(8);
    let uplink = Uplink::new();
    let picture = TrackIn::new(uplink.clone(), 0, tx.clone(), HZ);
    let sound = TrackIn::new(uplink.clone(), 1, tx, HZ);
    let now = Instant::now();
    picture.rtp(&rtp(1, 0, 7), now);
    sound.rtp(&rtp(1, 0, 8), now);
    for _ in 0..2 {
        assert_eq!(sound.rtcp(&[Packet::Bye { sources: vec![8] }], now), Taken::Goodbye);
        assert!(!uplink.bye.is_cancelled(), "one track's goodbye ended the publication");
    }
    assert_eq!(picture.rtcp(&[Packet::Bye { sources: vec![7] }], now), Taken::Goodbye);
    assert!(uplink.bye.is_cancelled());
}
