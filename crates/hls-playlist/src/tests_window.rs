//! The window: each segment and part once, restarts, missed segments, delta
//! updates, stale copies, the reload query and the join point.

use std::fmt::Write as _;

use crate::{Event, Limits, Media, Playlist, Position, SkipRequest, Window, WindowError, parse};

fn media(text: &str) -> Media {
    match parse(text.as_bytes(), &Limits::default()) {
        Ok(Playlist::Media(m)) => m,
        other => panic!("not a media playlist: {other:?}"),
    }
}

/// A live playlist of 2 s segments `seg<n>.ts` from `first`, `count` of them.
fn live(first: u64, count: u64) -> String {
    let mut text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
    for n in first..first + count {
        let _ = write!(text, "#EXTINF:2,\nseg{n}.ts\n");
    }
    text
}

/// The events as short words.
fn words(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .map(|e| match e {
            Event::Reset => "reset".to_owned(),
            Event::Missed(n) => format!("missed {n}"),
            Event::Discontinuity { msn, sequence } => format!("disc {msn}/{sequence}"),
            Event::Part(p) => format!("part {}.{}", p.msn, p.index),
            Event::Segment(s) => {
                format!("seg {}{}", s.msn, if s.complete_in_parts { "+" } else { "" })
            }
            Event::Ended => "ended".to_owned(),
        })
        .collect()
}

fn feed(window: &mut Window, text: &str) -> Vec<String> {
    words(&window.update(&media(text)).expect("merged").events)
}

#[test]
fn each_segment_comes_once_whatever_its_name() {
    let mut w = Window::new();
    assert_eq!(feed(&mut w, &live(5, 3)), ["seg 5", "seg 6", "seg 7"]);
    assert_eq!(feed(&mut w, &live(5, 3)), Vec::<String>::new());
    assert_eq!(feed(&mut w, &live(6, 3)), ["seg 8"]);
    // The same name twice in a row, as MediaMTX's own source test serves.
    let repeat = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:7\n#EXTINF:2,\nseg7.ts\n\
#EXTINF:2,\nseg8.ts\n#EXTINF:2,\nseg2.ts\n#EXTINF:2,\nseg2.ts\n";
    assert_eq!(feed(&mut w, repeat), ["seg 9", "seg 10"]);
}

#[test]
fn an_unchanged_playlist_is_said_to_be() {
    let mut w = Window::new();
    let first = w.update(&media(&live(0, 2))).expect("merged");
    assert!(first.changed && !first.stale);
    let again = w.update(&media(&live(0, 2))).expect("merged");
    assert!(!again.changed && again.events.is_empty() && !again.stale);
}

#[test]
fn a_sequence_that_goes_back_is_a_restart() {
    let mut w = Window::new();
    feed(&mut w, &live(100, 4));
    assert_eq!(feed(&mut w, &live(0, 2)), ["reset", "seg 0", "seg 1"]);
}

#[test]
fn an_older_copy_is_ignored_and_a_persistent_one_is_a_restart() {
    let mut w = Window::new();
    feed(&mut w, &live(10, 5));
    for _ in 0..2 {
        let delta = w.update(&media(&live(9, 4))).expect("merged");
        assert!(delta.stale && delta.events.is_empty());
    }
    assert_eq!(feed(&mut w, &live(9, 4)), ["reset", "seg 9", "seg 10", "seg 11", "seg 12"]);
}

#[test]
fn a_restart_that_passes_the_old_numbers_is_seen_by_its_dates_or_names() {
    let dated = |first: u64, second: u64| {
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:{first}\n\
#EXT-X-PROGRAM-DATE-TIME:2026-12-30T10:{second:02}:00Z\n#EXTINF:2,\na.ts\n#EXTINF:2,\nb.ts\n"
        )
    };
    let mut w = Window::new();
    feed(&mut w, &dated(3, 0));
    assert_eq!(feed(&mut w, &dated(4, 5)), ["reset", "seg 4", "seg 5"]);

    let named = |prefix: &str, duration: &str| {
        format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:{duration},\n{prefix}0.ts\n#EXTINF:2,\n{prefix}1.ts\n")
    };
    let mut w = Window::new();
    feed(&mut w, &named("x", "2"));
    assert_eq!(feed(&mut w, &named("y", "1.5")), ["reset", "seg 0", "seg 1"]);
    // A token that changes in the path or the query is not a restart.
    let mut w = Window::new();
    feed(&mut w, "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nt1/s0.ts?k=1\n#EXTINF:2,\nt1/s1.ts?k=1\n");
    let next =
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nt2/s0.ts?k=2\n#EXTINF:2,\nt2/s1.ts?k=2\n#EXTINF:2,\nt2/s2.ts\n";
    assert_eq!(feed(&mut w, next), ["seg 2"]);
}

#[test]
fn a_jump_past_the_window_is_counted() {
    let mut w = Window::new();
    feed(&mut w, &live(0, 3));
    assert_eq!(feed(&mut w, &live(9, 2)), ["missed 6", "seg 9", "seg 10"]);
}

#[test]
fn discontinuities_are_events_at_their_segment() {
    let mut w = Window::new();
    let text = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-DISCONTINUITY-SEQUENCE:4\n#EXTINF:2,\na\n\
#EXT-X-DISCONTINUITY\n#EXTINF:2,\nb\n#EXTINF:2,\nc\n";
    assert_eq!(feed(&mut w, text), ["seg 0", "disc 1/5", "seg 1", "seg 2"]);
    // The break was in a segment that was missed: the sequence number says so.
    let later =
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:8\n#EXT-X-DISCONTINUITY-SEQUENCE:7\n#EXTINF:2,\nz\n";
    assert_eq!(feed(&mut w, later), ["missed 5", "disc 8/7", "seg 8"]);
}

#[test]
fn the_end_is_said_once() {
    let mut w = Window::new();
    let ended = format!("{}#EXT-X-ENDLIST\n", live(0, 2));
    assert_eq!(feed(&mut w, &ended), ["seg 0", "seg 1", "ended"]);
    assert_eq!(feed(&mut w, &ended), Vec::<String>::new());
    assert!(w.ended());
    assert_eq!(w.reload_query(None), "");
}

/// A Low-Latency playlist: `done` whole segments of four 1 s parts from
/// segment 0 (their parts listed), `open` parts of the next.
fn ll(done: u64, open: u32) -> String {
    let mut text = "#EXTM3U\n#EXT-X-VERSION:9\n#EXT-X-TARGETDURATION:4\n\
#EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,CAN-SKIP-UNTIL=24,PART-HOLD-BACK=3\n#EXT-X-PART-INF:PART-TARGET=1\n"
        .to_owned();
    let part = |text: &mut String, msn: u64, p: u32| {
        let independent = if p == 0 { ",INDEPENDENT=YES" } else { "" };
        let _ = writeln!(text, "#EXT-X-PART:DURATION=1,URI=\"p{msn}.{p}\"{independent}");
    };
    for msn in 0..done {
        (0..4).for_each(|p| part(&mut text, msn, p));
        let _ = write!(text, "#EXTINF:4,\nseg{msn}\n");
    }
    (0..open).for_each(|p| part(&mut text, done, p));
    text
}

#[test]
fn parts_come_as_they_are_listed_and_the_segment_says_it_has_them_all() {
    let mut w = Window::new();
    assert_eq!(feed(&mut w, &ll(0, 2)), ["part 0.0", "part 0.1"]);
    assert_eq!(feed(&mut w, &ll(0, 3)), ["part 0.2"]);
    assert_eq!(feed(&mut w, &ll(1, 1)), ["part 0.3", "seg 0+", "part 1.0"]);
    let events = w.update(&media(&ll(2, 0))).expect("merged").events;
    assert_eq!(words(&events), ["part 1.1", "part 1.2", "part 1.3", "seg 1+"]);
    let Some(Event::Segment(s)) = events.last() else { panic!("a segment") };
    assert_eq!(s.parts_given, 4);
    // A copy with fewer parts than were given is older, not a restart.
    feed(&mut w, &ll(2, 3));
    assert!(w.update(&media(&ll(2, 1))).expect("merged").stale);
}

#[test]
fn a_segment_whose_parts_are_no_longer_listed_is_to_be_fetched_whole() {
    let mut w = Window::new();
    feed(&mut w, &ll(0, 2));
    let plain = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\nseg0\n";
    let events = w.update(&media(plain)).expect("merged").events;
    let Some(Event::Segment(s)) = events.first() else { panic!("a segment") };
    assert!(!s.complete_in_parts);
    assert_eq!(s.parts_given, 2);
}

#[test]
fn the_reload_query_names_what_is_not_published_yet() {
    let mut w = Window::new();
    feed(&mut w, &ll(2, 2));
    assert_eq!(w.reload_query(None), "_HLS_msn=2&_HLS_part=2");
    feed(&mut w, &ll(2, 4));
    assert_eq!(w.reload_query(None), "_HLS_msn=3&_HLS_part=0");
    feed(&mut w, &ll(3, 0));
    assert_eq!(w.reload_query(None), "_HLS_msn=3&_HLS_part=0");
    let skip = w.skip_request(1_000_000);
    assert_eq!(skip, Some(SkipRequest::Segments));
    assert_eq!(w.reload_query(skip), "_HLS_msn=3&_HLS_part=0&_HLS_skip=YES");
    assert_eq!(w.skip_request(12_000_000), None, "half of CAN-SKIP-UNTIL");
    // Blocking reload without parts names the segment alone.
    let mut w = Window::new();
    feed(&mut w, "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES\n#EXTINF:4,\na\n");
    assert_eq!(w.reload_query(Some(SkipRequest::SegmentsAndDateRanges)), "_HLS_msn=1");
    // An origin that does not block is asked nothing.
    let mut w = Window::new();
    feed(&mut w, &live(0, 2));
    assert_eq!(w.reload_query(None), "");
}

#[test]
fn the_join_point_is_a_keyframe_start_behind_the_hold_back() {
    let mut w = Window::new();
    // Ends with segment 3 open holding one part; PART-HOLD-BACK 3 s: the
    // newest independent part 3 s behind is the start of segment 2.
    feed(&mut w, &ll(3, 1));
    assert_eq!(w.join_point(), Some(Position { msn: 2, part: None }));
    feed(&mut w, &ll(3, 3));
    assert_eq!(w.join_point(), Some(Position { msn: 3, part: Some(0) }));
    // Without parts: three target durations from the end.
    let mut w = Window::new();
    feed(&mut w, &live(0, 6));
    assert_eq!(w.join_point(), Some(Position { msn: 3, part: None }));
    let mut w = Window::new();
    feed(&mut w, &live(0, 2));
    assert_eq!(w.join_point(), Some(Position { msn: 0, part: None }));
    assert_eq!(Window::new().join_point(), None);
}

/// A delta update of `live(first, count)` that leaves out its first `skipped`.
fn delta(first: u64, count: u64, skipped: u64) -> String {
    let mut text = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:{first}\n#EXT-X-SKIP:SKIPPED-SEGMENTS={skipped}\n"
    );
    for n in first + skipped..first + count {
        let _ = write!(text, "#EXTINF:2,\nseg{n}.ts\n");
    }
    text
}

#[test]
fn a_delta_update_is_filled_from_what_is_held() {
    let mut w = Window::new();
    feed(&mut w, &live(0, 4));
    assert_eq!(feed(&mut w, &delta(1, 5, 3)), ["seg 4", "seg 5"]);
    assert_eq!(w.len(), 5);
    assert_eq!(w.first_msn(), Some(1));
    // It skips what was never held: a full reload is asked for, nothing changes.
    let before = w.len();
    assert_eq!(w.update(&media(&delta(5, 8, 7))), Err(WindowError::CannotCover { first_msn: 5, missing: 6 }));
    assert_eq!(w.len(), before);
    assert_eq!(
        Window::new().update(&media(&delta(0, 3, 2))),
        Err(WindowError::CannotCover { first_msn: 0, missing: 2 })
    );
}

#[test]
fn a_delta_update_keeps_the_map_and_key_of_what_it_skipped() {
    let full = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"i.mp4\"\n\
#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:2,\na\n#EXTINF:2,\nb\n";
    let mut w = Window::new();
    feed(&mut w, full);
    let next = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-SKIP:SKIPPED-SEGMENTS=2\n#EXTINF:2,\nc\n";
    let events = w.update(&media(next)).expect("merged").events;
    let Some(Event::Segment(s)) = events.first() else { panic!("a segment") };
    assert_eq!(s.segment.map.as_ref().map(|m| m.uri.as_str()), Some("i.mp4"));
    assert_eq!(s.segment.keys.len(), 1);
}

#[test]
fn a_delta_update_merges_date_ranges() {
    let range = |id: &str| format!("#EXT-X-DATERANGE:ID=\"{id}\",START-DATE=\"2026-12-30T10:00:00Z\"\n");
    let full = format!("{}{}{}", live(0, 2), range("a"), range("b"));
    let mut w = Window::new();
    feed(&mut w, &full);
    let next = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-SKIP:SKIPPED-SEGMENTS=2,RECENTLY-REMOVED-DATERANGES=\"a\"\n{}",
        range("c")
    );
    feed(&mut w, &next);
    let ids: Vec<_> = w.dateranges().iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["b", "c"]);
}

#[test]
fn a_hostile_sequence_or_length_is_refused() {
    let mut w = Window::new();
    let big = format!("#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:{}\n#EXTINF:1,\na\n", u64::MAX);
    assert_eq!(w.update(&media(&big)), Err(WindowError::Sequence));
    let mut huge = media(&live(0, 1));
    huge.skip = Some(crate::Skip { segments: u64::MAX, recently_removed: Vec::new() });
    assert!(matches!(w.update(&huge), Err(WindowError::TooLarge { .. })));
}

#[test]
fn a_delta_update_of_a_restarted_origin_is_not_taken_for_a_stale_copy() {
    let mut w = Window::new();
    feed(&mut w, &live(20, 4));
    assert_eq!(w.update(&media(&delta(1, 6, 5))), Err(WindowError::CannotCover { first_msn: 1, missing: 5 }));
    assert_eq!(feed(&mut w, &live(1, 2)), ["reset", "seg 1", "seg 2"]);
}
