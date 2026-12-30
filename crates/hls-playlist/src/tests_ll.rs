//! The Low-Latency HLS tags: every one read, the byte ranges of parts, the open
//! segment, delta updates, and the canonical text reading back equal.

use crate::{HintKind, Limits, Media, ParseError, Playlist, parse};

fn media(text: &str) -> Media {
    match parse(text.as_bytes(), &Limits::default()) {
        Ok(Playlist::Media(m)) => m,
        other => panic!("not a media playlist: {other:?}"),
    }
}

const LL: &str = "#EXTM3U\n#EXT-X-VERSION:9\n#EXT-X-TARGETDURATION:4\n\
#EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,CAN-SKIP-UNTIL=24,CAN-SKIP-DATERANGES=YES,HOLD-BACK=12,PART-HOLD-BACK=1.0\n\
#EXT-X-PART-INF:PART-TARGET=0.33334\n#EXT-X-MEDIA-SEQUENCE:266\n#EXT-X-MAP:URI=\"init.mp4\"\n\
#EXT-X-PROGRAM-DATE-TIME:2026-12-30T10:00:00.000Z\n#EXTINF:4.00008,\nfileSequence266.mp4\n\
#EXT-X-PART:DURATION=0.33334,URI=\"filePart267.0.mp4\",INDEPENDENT=YES\n#EXT-X-PART:DURATION=0.33334,URI=\"filePart267.1.mp4\",GAP=YES\n\
#EXTINF:4.00008,\nfileSequence267.mp4\n#EXT-X-DISCONTINUITY\n\
#EXT-X-PART:DURATION=0.33334,URI=\"filePart268.0.mp4\",INDEPENDENT=YES\n\
#EXT-X-PRELOAD-HINT:TYPE=PART,URI=\"filePart268.1.mp4\"\n\
#EXT-X-RENDITION-REPORT:URI=\"../1M/waitForMSN.php\",LAST-MSN=268,LAST-PART=1\n\
#EXT-X-RENDITION-REPORT:URI=\"../4M/waitForMSN.php\",LAST-MSN=268\n";

#[test]
fn every_low_latency_tag_is_read() {
    let m = media(LL);
    let control = m.server_control.expect("server control");
    assert!(control.can_block_reload && control.can_skip_dateranges);
    assert_eq!(control.can_skip_until_us, Some(24_000_000));
    assert_eq!((control.hold_back_us, control.part_hold_back_us), (Some(12_000_000), Some(1_000_000)));
    assert_eq!(m.part_target_us, Some(333_340));
    assert_eq!(m.segments.len(), 2);
    assert!(m.segments.first().is_some_and(|s| s.parts.is_empty()));
    let parts = &m.segments.get(1).expect("segment").parts;
    assert_eq!(parts.len(), 2);
    assert!(parts.first().is_some_and(|p| p.independent && !p.gap && p.duration_us == 333_340));
    assert!(parts.get(1).is_some_and(|p| p.gap && !p.independent));
    let open = m.open.as_ref().expect("an open segment");
    assert!(open.discontinuity && open.parts.len() == 1);
    assert_eq!(open.map.as_ref().map(|m| m.uri.as_str()), Some("init.mp4"));
    let hint = m.preload_hints.first().expect("hint");
    assert_eq!(
        (hint.kind, hint.uri.as_str(), hint.start, hint.length),
        (HintKind::Part, "filePart268.1.mp4", None, None)
    );
    assert_eq!(m.rendition_reports.len(), 2);
    assert_eq!(m.rendition_reports.first().map(|r| (r.last_msn, r.last_part)), Some((268, Some(1))));
    assert_eq!(m.rendition_reports.get(1).map(|r| r.last_part), Some(None));
}

#[test]
fn the_canonical_text_reads_back_equal() {
    let m = media(LL);
    assert_eq!(media(&m.to_text()), m);
}

#[test]
fn a_part_range_with_no_offset_follows_the_part_before_it_of_the_same_resource() {
    let m = media(
        "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-PART:DURATION=1,URI=\"s0.mp4\",BYTERANGE=\"100@0\"\n\
#EXT-X-PART:DURATION=1,URI=\"s0.mp4\",BYTERANGE=\"50\"\n#EXTINF:2,\ns0.mp4\n\
#EXT-X-PART:DURATION=1,URI=\"s0.mp4\",BYTERANGE=\"25\"\n#EXT-X-PART:DURATION=1,URI=\"s1.mp4\",BYTERANGE=\"10\"\n",
    );
    let ranges: Vec<_> = m
        .segments
        .iter()
        .flat_map(|s| &s.parts)
        .chain(m.open.iter().flat_map(|o| &o.parts))
        .map(|p| p.byte_range.map(|r| (r.offset, r.length)))
        .collect();
    assert_eq!(ranges, [Some((0, 100)), Some((100, 50)), Some((150, 25)), Some((0, 10))]);
    assert_eq!(m.quirks.orphan_byte_ranges, 1);
}

#[test]
fn a_delta_update_numbers_its_segments_after_the_skipped_ones() {
    let m = media(
        "#EXTM3U\n#EXT-X-VERSION:9\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:100\n\
#EXT-X-SKIP:SKIPPED-SEGMENTS=3,RECENTLY-REMOVED-DATERANGES=\"a\tb\"\n#EXTINF:4,\ns103.ts\n",
    );
    assert_eq!(m.skipped(), 3);
    assert_eq!(m.sequence_of(0), 103);
    assert_eq!(m.skip.as_ref().map(|s| s.recently_removed.as_slice()), Some(&["a".to_owned(), "b".to_owned()][..]));
    assert_eq!(media(&m.to_text()), m);
}

#[test]
fn a_skip_must_come_before_the_segments_and_stay_within_the_limit() {
    let late = "#EXTM3U\n#EXTINF:4,\na.ts\n#EXT-X-SKIP:SKIPPED-SEGMENTS=1\n#EXTINF:4,\nb.ts\n";
    assert!(matches!(parse(late.as_bytes(), &Limits::default()), Err(ParseError::Line { line: 4, .. })));
    let huge = "#EXTM3U\n#EXT-X-SKIP:SKIPPED-SEGMENTS=100001\n#EXTINF:4,\nb.ts\n";
    assert!(matches!(parse(huge.as_bytes(), &Limits::default()), Err(ParseError::Limit { what: "segments", .. })));
    let summed = "#EXTM3U\n#EXT-X-SKIP:SKIPPED-SEGMENTS=2\n#EXTINF:4,\nb.ts\n#EXTINF:4,\nc.ts\n";
    let limits = Limits { max_segments: 3, ..Limits::default() };
    assert!(matches!(parse(summed.as_bytes(), &limits), Err(ParseError::Limit { what: "segments", .. })));
}

#[test]
fn parts_are_bounded_and_need_a_uri_and_a_duration() {
    let limits = Limits { max_parts: 2, ..Limits::default() };
    let part = "#EXT-X-PART:DURATION=1,URI=\"p\"\n";
    let three = format!("#EXTM3U\n{part}{part}{part}");
    assert!(matches!(parse(three.as_bytes(), &limits), Err(ParseError::Limit { what: "parts", limit: 2 })));
    for bad in ["#EXT-X-PART:DURATION=1", "#EXT-X-PART:URI=\"p\"", "#EXT-X-PART:DURATION=1,URI=\"p\",BYTERANGE=\"x\""] {
        let text = format!("#EXTM3U\n{bad}\n");
        assert!(matches!(parse(text.as_bytes(), &limits), Err(ParseError::Line { .. })), "{bad}");
    }
}

#[test]
fn a_playlist_of_parts_alone_is_a_media_playlist() {
    let m = media("#EXTM3U\n#EXT-X-PART-INF:PART-TARGET=1\n#EXT-X-PART:DURATION=1,URI=\"p0\",INDEPENDENT=YES\n");
    assert!(m.segments.is_empty());
    assert_eq!(m.open.map(|o| o.parts.len()), Some(1));
}

#[test]
fn hints_and_reports_that_cannot_be_used_are_ignored() {
    let m = media(
        "#EXTM3U\n#EXTINF:1,\na\n#EXT-X-PRELOAD-HINT:TYPE=OTHER,URI=\"x\"\n#EXT-X-RENDITION-REPORT:URI=\"y\"\n\
#EXT-X-PRELOAD-HINT:TYPE=MAP,URI=\"m.mp4\",BYTERANGE-LENGTH=40\n",
    );
    assert!(m.rendition_reports.is_empty());
    assert_eq!(m.preload_hints.len(), 1);
    assert_eq!(m.preload_hints.first().map(|h| (h.kind, h.start, h.length)), Some((HintKind::Map, Some(0), Some(40))));
}
