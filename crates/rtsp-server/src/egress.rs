//! The sending side of a reading session: packetizers, sender reports and the
//! drop policy, whatever carries the packets (the connection's own queue for
//! RTP interleaved in TCP, a paced sender for UDP).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::BytesMut;
use oxrtc_core::{Frame, MediaKind, TrackInfo};
use tokio::time::Instant;

use crate::outbox::Outbox;
use crate::packetize::Packetizer;

/// Interval between RTCP sender reports.
const REPORT_INTERVAL: Duration = Duration::from_secs(5);

/// The sending side of a reader: packetizers and the drop policy.
#[derive(Debug)]
pub(crate) struct Egress {
    pub(crate) tracks: Arc<[TrackInfo]>,
    pub(crate) packetizers: Vec<Option<Packetizer>>,
    waiting_key: bool,
    dropped: u64,
    next_report: Instant,
    /// Largest RTP payload its packetizers make (`rtsp.pkt_size`).
    pub(crate) max_payload: usize,
}

impl Egress {
    pub(crate) fn new(tracks: Arc<[TrackInfo]>) -> Self {
        let packetizers = tracks.iter().map(|_| None).collect();
        Self {
            tracks,
            packetizers,
            waiting_key: false,
            dropped: 0,
            next_report: Instant::now() + REPORT_INTERVAL,
            max_payload: crate::packetize::MAX_PAYLOAD,
        }
    }

    /// The same with RTP payloads of at most `bytes`.
    pub(crate) fn with_max_payload(mut self, bytes: usize) -> Self {
        self.max_payload = bytes;
        self
    }

    /// Frames dropped because the reader was too slow.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Packetizes `frame` of `track` and offers it to the queue. When the queue
    /// is full the frame is dropped and video waits for the next keyframe.
    pub(crate) fn send(&mut self, track: usize, frame: &Frame, outbox: &Outbox) {
        let Some(info) = self.tracks.get(track) else { return };
        if self.packetizers.get(track).is_none_or(Option::is_none) {
            return;
        }
        let video = info.kind == MediaKind::Video;
        if video && self.waiting_key && !frame.keyframe {
            self.dropped += 1;
            return;
        }
        let mut out = BytesMut::with_capacity(frame.data.len() + 128);
        let now = Instant::now();
        let report_due = now >= self.next_report;
        if report_due {
            self.next_report = now + REPORT_INTERVAL;
            let wall = SystemTime::now();
            for packetizer in self.packetizers.iter().flatten() {
                packetizer.sender_report(wall, &mut out);
            }
        }
        let mut first = false;
        if let Some(Some(packetizer)) = self.packetizers.get_mut(track) {
            first = !packetizer.started();
            packetizer.packetize(frame, &info.params, &mut out);
        }
        if out.is_empty() {
            return;
        }
        if outbox.try_media(out.freeze()) {
            if video && frame.keyframe {
                self.waiting_key = false;
            }
        } else {
            self.dropped += 1;
            self.waiting_key = true;
            // The reports went with the frame: the track's first one is what
            // dates its packets for the reader (FFmpeg dates a track without
            // one by its own first packet, then moves it when one comes), so
            // it goes again with the next frame, as a due periodic one does.
            if first && let Some(Some(packetizer)) = self.packetizers.get_mut(track) {
                packetizer.unsent_first();
            }
            if report_due {
                self.next_report = now;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use oxrtc_core::{Codec, CodecParams};

    use super::*;
    use crate::outbox::outbox;

    fn egress() -> Egress {
        let tracks: Arc<[TrackInfo]> =
            vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Pcma, 8000, 1)].into();
        let mut egress = Egress::new(tracks.clone());
        egress.packetizers =
            tracks.iter().enumerate().map(|(i, t)| Some(Packetizer::new(t, 96, 2 * i as u8))).collect();
        egress
    }

    fn video(key: bool) -> Frame {
        Frame::new(0, 0, key, Bytes::from_static(&[0, 0, 0, 3, 0x65, 1, 2]))
    }

    #[test]
    fn a_full_queue_drops_until_the_next_keyframe() {
        let (out, _inbox) = outbox(3, usize::MAX);
        let mut e = egress();
        for _ in 0..3 {
            e.send(0, &video(false), &out);
        }
        assert_eq!(e.dropped(), 0);
        // Queue full: dropped, and now waiting for a keyframe.
        e.send(0, &video(false), &out);
        assert_eq!(e.dropped(), 1);
        drop(_inbox);
        let (out, _inbox) = outbox(16, usize::MAX);
        e.send(0, &video(false), &out);
        assert_eq!(e.dropped(), 2, "delta frames dropped while waiting");
        e.send(1, &Frame::new(1, 0, true, Bytes::from_static(&[0xd5; 160])), &out);
        assert_eq!(e.dropped(), 2, "audio keeps flowing");
        e.send(0, &video(true), &out);
        e.send(0, &video(false), &out);
        assert_eq!(e.dropped(), 2, "resumed at the keyframe");
    }

    /// Whether an interleaved item is a sender report on `channel`.
    fn is_report(item: &[u8], channel: u8) -> bool {
        item.get(1) == Some(&channel) && item.get(5) == Some(&200)
    }

    #[test]
    fn a_tracks_first_report_is_sent_again_when_its_frame_was_dropped() {
        // The queue is full of the cached GOP when the sound's first frame
        // comes: that frame and the report before it are dropped.
        let (out, _full) = outbox(1, usize::MAX);
        let mut e = egress();
        let sound = Frame::new(1, 0, true, Bytes::from_static(&[0xd5; 160]));
        e.send(0, &video(true), &out);
        e.send(1, &sound, &out);
        assert_eq!(e.dropped(), 1);
        // Room again: the next sound frame is the first the reader gets, and
        // it must come after its report, not 5 s later.
        let (out, mut inbox) = outbox(16, usize::MAX);
        e.send(1, &sound, &out);
        let item = inbox.try_recv_for_test().unwrap();
        assert!(is_report(&item, 3), "the sound's first packet went out without a sender report");
    }

    #[test]
    fn periodic_reports_dropped_with_a_frame_are_sent_with_the_next_one() {
        let (out, mut inbox) = outbox(16, usize::MAX);
        let mut e = egress();
        e.send(0, &video(true), &out);
        while inbox.try_recv_for_test().is_some() {}
        // A report is due, and the frame that would carry it is dropped.
        e.next_report = Instant::now();
        let (full, _full) = outbox(1, usize::MAX);
        assert!(full.try_media(Bytes::from_static(b"queued")));
        e.send(0, &video(false), &full);
        assert_eq!(e.dropped(), 1);
        e.send(0, &video(true), &out);
        let item = inbox.try_recv_for_test().unwrap();
        assert!(is_report(&item, 1), "the report waited another interval");
    }

    #[test]
    fn tracks_not_set_up_are_not_sent() {
        let (out, mut inbox) = outbox(16, usize::MAX);
        let tracks: Arc<[TrackInfo]> = vec![TrackInfo::video(Codec::H264).with_params(CodecParams::None)].into();
        let mut e = Egress::new(tracks);
        e.send(0, &video(true), &out);
        e.send(5, &video(true), &out);
        drop(out);
        assert!(inbox_is_empty(&mut inbox));
    }

    fn inbox_is_empty(inbox: &mut crate::outbox::Inbox) -> bool {
        inbox.try_recv_for_test().is_none()
    }
}
