//! The window replayed over traces of real origins (`tests/corpus/traces`,
//! recorded by `bench/hls_src/record_traces.py`): MediaMTX 1.21.3's
//! Low-Latency fMP4 playlists with a publisher restarted and their delta
//! updates, its MPEG-TS ones, oxrtc's own Low-Latency HLS session, go2rtc
//! 1.9.15's (two segments, no parts) and FFmpeg 8.0.1's event playlist.

use std::collections::BTreeMap;

use proptest::prelude::*;

use crate::trace::{self, Snapshot};
use crate::{Event, Limits, Media, Playlist, Skip, Window, WindowError, parse};

const TRACES: [(&str, &str); 5] = [
    ("mediamtx-ll-fmp4", include_str!("../tests/corpus/traces/mediamtx-ll-fmp4.trace")),
    ("mediamtx-mpegts", include_str!("../tests/corpus/traces/mediamtx-mpegts.trace")),
    ("oxrtc-ll-fmp4", include_str!("../tests/corpus/traces/oxrtc-ll-fmp4.trace")),
    ("go2rtc-ts", include_str!("../tests/corpus/traces/go2rtc-ts.trace")),
    ("ffmpeg-event", include_str!("../tests/corpus/traces/ffmpeg-event.trace")),
];

fn media(text: &str) -> Media {
    match parse(text.as_bytes(), &Limits::default()) {
        Ok(Playlist::Media(m)) => m,
        other => panic!("not a media playlist: {other:?}\n{text}"),
    }
}

fn full(trace: &str) -> Vec<(Snapshot, Media)> {
    trace::read(trace).into_iter().filter(|s| !s.delta).map(|s| (s.clone(), media(&s.text))).collect()
}

/// `(epoch, msn)` of segments, `(epoch, msn, index)` of parts, with their URIs.
#[derive(Debug, Default, PartialEq, Eq)]
struct Seen {
    epoch: u32,
    segments: BTreeMap<(u32, u64), String>,
    parts: BTreeMap<(u32, u64, u32), String>,
    missed: u64,
    stale: u32,
    last_segment: Option<u64>,
    last_part: Option<(u64, u32)>,
}

impl Seen {
    fn take(&mut self, events: &[Event]) {
        for event in events {
            match event {
                Event::Reset => {
                    self.epoch += 1;
                    self.last_segment = None;
                    self.last_part = None;
                }
                Event::Missed(n) => self.missed += n,
                Event::Segment(s) => {
                    assert!(self.last_segment.is_none_or(|last| s.msn > last), "segment {} again", s.msn);
                    self.last_segment = Some(s.msn);
                    self.segments.insert((self.epoch, s.msn), s.segment.uri.clone());
                }
                Event::Part(p) => {
                    let key = (p.msn, p.index);
                    assert!(self.last_part.is_none_or(|last| key > last), "part {key:?} again");
                    self.last_part = Some(key);
                    self.parts.insert((self.epoch, p.msn, p.index), p.part.uri.clone());
                }
                Event::Discontinuity { .. } | Event::Ended => {}
            }
        }
    }

    fn feed(&mut self, window: &mut Window, media: &Media) {
        let delta = window.update(media).expect("merged");
        self.stale += u32::from(delta.stale);
        self.take(&delta.events);
    }
}

/// What the playlists of a trace list, numbered as the window numbers it: a
/// restart (marked by the recorder) begins an epoch.
fn listed(snapshots: &[(Snapshot, Media)]) -> Seen {
    let mut seen = Seen::default();
    for (snapshot, media) in snapshots {
        seen.epoch += u32::from(snapshot.after_restart);
        for (i, segment) in media.segments.iter().enumerate() {
            let msn = media.sequence_of(i);
            seen.segments.insert((seen.epoch, msn), segment.uri.clone());
            for (p, part) in (0u32..).zip(&segment.parts) {
                seen.parts.insert((seen.epoch, msn, p), part.uri.clone());
            }
        }
        let end = media.sequence_of(media.segments.len());
        for (p, part) in (0u32..).zip(media.open.iter().flat_map(|o| &o.parts)) {
            seen.parts.insert((seen.epoch, end, p), part.uri.clone());
        }
    }
    seen
}

fn restarts(snapshots: &[(Snapshot, Media)]) -> u32 {
    snapshots.iter().map(|(s, _)| u32::from(s.after_restart)).sum()
}

#[test]
fn every_trace_gives_each_listed_segment_and_part_once() {
    for (name, text) in TRACES {
        let snapshots = full(text);
        assert!(snapshots.len() >= 8, "{name}: {} playlists", snapshots.len());
        let mut window = Window::new();
        let mut seen = Seen::default();
        for (_, media) in &snapshots {
            seen.feed(&mut window, media);
        }
        let expected = listed(&snapshots);
        assert_eq!(seen.epoch, restarts(&snapshots), "{name}: restarts seen");
        assert_eq!((seen.missed, seen.stale), (0, 0), "{name}");
        assert_eq!(seen.segments, expected.segments, "{name}: segments");
        assert_eq!(seen.parts, expected.parts, "{name}: parts");
        // The window ends as the last playlist reads.
        let last = &snapshots.last().expect("a playlist").1;
        assert_eq!(window.len(), last.segments.len(), "{name}");
        assert_eq!(window.end_msn(), Some(last.sequence_of(last.segments.len())), "{name}");
    }
}

#[test]
fn the_traces_hold_what_they_are_there_to_prove() {
    let of = |name: &str| full(TRACES.iter().find(|(n, _)| *n == name).expect("a trace").1);
    let mediamtx = of("mediamtx-ll-fmp4");
    assert_eq!(restarts(&mediamtx), 1);
    assert!(mediamtx.iter().any(|(_, m)| m.open.is_some() && !m.preload_hints.is_empty()));
    assert!(trace::read(TRACES[0].1).iter().any(|s| s.delta && media(&s.text).skipped() > 0));
    let oxrtc = of("oxrtc-ll-fmp4");
    assert!(oxrtc.iter().any(|(_, m)| m.part_target_us == Some(100_000) && m.open.is_some()));
    assert!(of("go2rtc-ts").iter().all(|(_, m)| m.part_target_us.is_none()));
    assert!(of("ffmpeg-event").last().is_some_and(|(_, m)| m.endlist));
}

/// The recorded delta updates read where the full playlist was, after the
/// first: what comes out is the same. A delta the window cannot fill (after
/// the restart) is asked for in full, as the engine will.
#[test]
fn mediamtx_delta_updates_give_what_the_full_playlists_give() {
    let text = TRACES[0].1;
    let all = trace::read(text);
    let (mut window, mut seen, mut deltas, mut refused) = (Window::new(), Seen::default(), 0, 0);
    let mut i = 0;
    while let Some(snapshot) = all.get(i) {
        i += 1;
        let next = all.get(i).filter(|s| s.delta);
        i += usize::from(next.is_some());
        match next.map(|d| window.update(&media(&d.text))) {
            Some(Ok(delta)) => {
                deltas += 1;
                seen.take(&delta.events);
                continue;
            }
            Some(Err(WindowError::CannotCover { .. })) => refused += 1,
            Some(Err(e)) => panic!("{e}"),
            None => {}
        }
        seen.feed(&mut window, &media(&snapshot.text));
    }
    let snapshots = full(text);
    let expected = listed(&snapshots);
    assert!(deltas > 20, "{deltas} delta updates merged, {refused} refused");
    assert_eq!(seen.epoch, restarts(&snapshots));
    assert_eq!(seen.segments, expected.segments);
    // A delta read a moment after its full playlist may hold a later part.
    assert!(expected.parts.iter().all(|(k, v)| seen.parts.get(k) == Some(v)));
}

/// `media` as a server would send it to a client holding the first `skip` of
/// its segments.
fn as_delta(media: &Media, skip: usize) -> String {
    let mut delta = media.clone();
    delta.segments.drain(..skip);
    delta.skip = Some(Skip { segments: skip as u64, recently_removed: Vec::new() });
    delta.to_text()
}

#[test]
fn a_delta_of_every_playlist_gives_the_events_of_the_full_one() {
    for (name, text) in TRACES {
        let (mut whole, mut short) = (Window::new(), Window::new());
        for (n, (_, listing)) in full(text).iter().enumerate() {
            let held = whole.end_msn();
            let skip = held
                .and_then(|end| end.checked_sub(listing.media_sequence))
                .map_or(0, |known| usize::try_from(known).unwrap_or(0).min(listing.segments.len().saturating_sub(1)));
            let expected = whole.update(listing).expect("merged");
            let delta = media(&as_delta(listing, skip));
            let got = match short.update(&delta) {
                Ok(got) => got,
                // A restart: the delta cannot be filled, the full one is read.
                Err(WindowError::CannotCover { .. }) => short.update(listing).expect("merged"),
                Err(e) => panic!("{name} {n}: {e}"),
            };
            assert_eq!(got.events, expected.events, "{name} playlist {n}, {skip} skipped");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Reloads missed at random: nothing twice, nothing that was not listed,
    /// and without a restart every segment either comes or is counted.
    #[test]
    fn any_split_of_a_trace_gives_no_segment_twice(trace in 0..TRACES.len(), keep in prop::collection::vec(any::<bool>(), 250)) {
        let (name, text) = TRACES.get(trace).copied().expect("a trace");
        let snapshots = full(text);
        let last = snapshots.len() - 1;
        let mut window = Window::new();
        let mut seen = Seen::default();
        for (i, (_, media)) in snapshots.iter().enumerate() {
            if i == 0 || i == last || keep.get(i).copied().unwrap_or(false) {
                seen.feed(&mut window, media);
            }
        }
        let expected = listed(&snapshots);
        let uris: std::collections::BTreeSet<&String> = expected.segments.values().collect();
        prop_assert!(seen.segments.values().all(|u| uris.contains(u)), "{name}");
        if restarts(&snapshots) == 0 {
            prop_assert_eq!(seen.epoch, 0, "{}", name);
            prop_assert_eq!(seen.segments.len() as u64 + seen.missed, expected.segments.len() as u64, "{}", name);
            prop_assert!(seen.segments.iter().all(|(k, v)| expected.segments.get(k) == Some(v)), "{}", name);
        } else {
            prop_assert!(seen.epoch <= 1, "{}", name);
        }
    }
}
