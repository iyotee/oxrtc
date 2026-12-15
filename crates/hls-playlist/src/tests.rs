//! HSPL1: the media playlist parser, every tolerance and every limit.

use crate::{Context, KeyMethod, Limits, MarkerKind, Media, ParseError, Playlist, PlaylistType, parse, parse_in};

pub(crate) fn media(text: &str) -> Media {
    match parse(text.as_bytes(), &Limits::default()) {
        Ok(Playlist::Media(m)) => m,
        other => panic!("not a media playlist: {other:?}"),
    }
}

fn refused(text: &[u8]) -> ParseError {
    parse(text, &Limits::default()).unwrap_err()
}

const VOD: &str = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:9.97667,first\nseg7.ts\n#EXTINF:10,\nseg8.ts\n#EXT-X-ENDLIST\n";

#[test]
fn a_vod_playlist_is_read() {
    let m = media(VOD);
    assert_eq!((m.version, m.target_duration, m.media_sequence), (Some(3), Some(10), 7));
    assert_eq!(m.playlist_type, Some(PlaylistType::Vod));
    assert!(m.endlist);
    let uris: Vec<_> = m.segments.iter().map(|s| (s.uri.as_str(), s.duration_us, s.title.as_str())).collect();
    assert_eq!(uris, [("seg7.ts", 9_976_670, "first"), ("seg8.ts", 10_000_000, "")]);
    assert_eq!(m.sequence_of(1), 8);
    assert_eq!(m.duration_us(), 19_976_670);
    assert_eq!(m.quirks.over_target, 0);
}

#[test]
fn line_ends_blank_lines_comments_bom_and_padding_are_tolerated() {
    let lf = media(VOD);
    let crlf = media(&VOD.replace('\n', "\r\n"));
    assert!(crlf.quirks.crlf);
    assert_eq!(crlf.segments, lf.segments);
    let cr = media(&VOD.replace('\n', "\r"));
    assert!(cr.quirks.cr_only && !cr.quirks.crlf);
    assert_eq!(cr.segments, lf.segments);
    let messy =
        "\u{feff}  \t#EXTM3U  \n\n# a comment\n\n   #EXT-X-TARGETDURATION:10   \n#EXTINF:4.0,  \n\nseg.ts   \n\n\n";
    let m = media(messy);
    assert!(m.quirks.bom);
    assert_eq!(m.segments.len(), 1);
    assert_eq!(m.segments.first().map(|s| s.uri.as_str()), Some("seg.ts"));
    let no_newline = media("#EXTM3U\n#EXTINF:1,\nlast.ts");
    assert!(no_newline.quirks.no_final_newline);
    assert_eq!(no_newline.segments.len(), 1);
}

#[test]
fn missing_tags_are_flagged_and_defaulted() {
    let m = media("#EXTM3U\n#EXTINF:2,\na.ts\n");
    assert!(m.quirks.no_version && m.quirks.no_target_duration && m.quirks.no_media_sequence);
    assert_eq!((m.version, m.target_duration, m.media_sequence), (None, None, 0));
}

#[test]
fn extinf_forms() {
    let m = media(
        "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:0,\na.ts\n#EXTINF:6\nb.ts\n#EXTINF:.5,t,with,commas\nc.ts\n#EXTINF:-1,\nd.ts\n#EXTINF:2.0000005,\ne.ts\n",
    );
    let d: Vec<_> = m.segments.iter().map(|s| s.duration_us).collect();
    assert_eq!(d, [0, 6_000_000, 500_000, 0, 2_000_001]);
    assert_eq!(m.segments.get(2).map(|s| s.title.as_str()), Some("t,with,commas"));
    assert_eq!(m.quirks.zero_duration, 2);
    assert_eq!(m.quirks.extinf_without_comma, 1);
    assert!(parse(b"#EXTM3U\n#EXTINF:abc,\na.ts\n", &Limits::default()).is_err());
}

#[test]
fn an_overlong_segment_is_flagged_not_refused() {
    let m = media("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.4,\na.ts\n#EXTINF:5.2,\nb.ts\n#EXTINF:6.1,\nc.ts\n");
    let flags: Vec<_> = m.segments.iter().map(|s| s.over_target).collect();
    assert_eq!(flags, [false, true, true]);
    assert_eq!((m.quirks.over_target, m.quirks.over_one_and_a_half), (2, 1));
}

#[test]
fn uris_keep_spaces_hashes_and_unicode() {
    let m = media("#EXTM3U\n#EXTINF:1,\nmy segment #1/é.ts?a=b#frag\n#EXTINF:1,\nhttps://h/x.ts\n");
    assert_eq!(m.segments.first().map(|s| s.uri.as_str()), Some("my segment #1/é.ts?a=b#frag"));
}

#[test]
fn a_uri_line_without_extinf_is_ignored() {
    let m = media("#EXTM3U\nstray.ts\n#EXTINF:1,\na.ts\n");
    assert_eq!((m.segments.len(), m.quirks.stray_uris), (1, 1));
}

#[test]
fn byte_ranges_follow_the_previous_one_of_the_same_resource() {
    let m = media(
        "#EXTM3U\n#EXT-X-BYTERANGE:100@0\n#EXTINF:1,\nf.ts\n#EXT-X-BYTERANGE:50\n#EXTINF:1,\nf.ts\n#EXT-X-BYTERANGE:7\n#EXTINF:1,\ng.ts\n#EXT-X-BYTERANGE:9@1000\n#EXTINF:1,\ng.ts\n",
    );
    let r: Vec<_> = m.segments.iter().map(|s| s.byte_range.map(|r| (r.offset, r.length))).collect();
    assert_eq!(r, [Some((0, 100)), Some((100, 50)), Some((0, 7)), Some((1000, 9))]);
    assert_eq!(m.quirks.orphan_byte_ranges, 1);
    assert!(parse(b"#EXTM3U\n#EXT-X-BYTERANGE:x\n#EXTINF:1,\na.ts\n", &Limits::default()).is_err());
}

#[test]
fn maps_and_keys_stay_in_force_until_replaced() {
    let m = media(
        "#EXTM3U\n#EXT-X-MAP:URI=\"i1.mp4\",BYTERANGE=\"20@5\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"k1\",IV=0x01\n#EXTINF:1,\na.m4s\n#EXTINF:1,\nb.m4s\n#EXT-X-MAP:URI=\"i2.mp4\"\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"k2\",KEYFORMAT=\"com.apple.streamingkeydelivery\",KEYFORMATVERSIONS=\"1\"\n#EXTINF:1,\nc.m4s\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:1,\nd.m4s\n",
    );
    let s = &m.segments;
    let first_map = s.first().and_then(|s| s.map.as_ref()).unwrap();
    assert_eq!((first_map.uri.as_str(), first_map.byte_range.map(|r| (r.offset, r.length))), ("i1.mp4", Some((5, 20))));
    assert!(std::sync::Arc::ptr_eq(first_map, s.get(1).and_then(|s| s.map.as_ref()).unwrap()));
    assert_eq!(s.get(2).and_then(|s| s.map.as_ref()).map(|m| m.uri.as_str()), Some("i2.mp4"));
    let k0 = s.first().map(|s| s.keys.to_vec()).unwrap();
    assert_eq!(k0.len(), 1);
    assert_eq!(
        k0.first().map(|k| (&k.method, k.iv.map(|iv| iv[15]), k.uri.as_deref())),
        Some((&KeyMethod::Aes128, Some(1), Some("k1")))
    );
    // A second key format joins the first; METHOD=NONE replaces the identity key.
    assert_eq!(s.get(2).map(|s| s.keys.len()), Some(2));
    let last = s.get(3).map(|s| s.keys.to_vec()).unwrap();
    let formats: Vec<_> = last.iter().map(|k| (k.format().to_owned(), k.method.clone())).collect();
    assert_eq!(
        formats,
        [("com.apple.streamingkeydelivery".to_owned(), KeyMethod::SampleAes), ("identity".to_owned(), KeyMethod::None)]
    );
    assert!(parse(b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,IV=0xZZ\n#EXTINF:1,\na.ts\n", &Limits::default()).is_err());
    assert!(parse(b"#EXTM3U\n#EXT-X-MAP:BYTERANGE=\"1@2\"\n#EXTINF:1,\na.ts\n", &Limits::default()).is_err());
    let other = media("#EXTM3U\n#EXT-X-KEY:METHOD=ROT13\n#EXTINF:1,\na.ts\n");
    assert_eq!(
        other.segments.first().and_then(|s| s.keys.first()).map(|k| k.method.clone()),
        Some(KeyMethod::Other("ROT13".into()))
    );
}

#[test]
fn program_date_time_forms() {
    let t = |s: &str| {
        media(&format!("#EXTM3U\n#EXT-X-PROGRAM-DATE-TIME:{s}\n#EXTINF:1,\na.ts\n"))
            .segments
            .first()
            .and_then(|s| s.program_date_time_us)
    };
    let z = Some(1_577_934_245_678_000);
    assert_eq!(t("2020-01-02T03:04:05.678Z"), z);
    assert_eq!(t("2020-01-02T04:04:05.678+01:00"), z);
    assert_eq!(t("2020-01-02T04:04:05.678+0100"), z);
    assert_eq!(t("2020-01-01T22:04:05.678-05:00"), z);
    assert_eq!(t("2020-01-02T03:04:05.6789999Z"), Some(1_577_934_245_678_999));
    assert_eq!(t("2020-01-02T03:04:05Z"), Some(1_577_934_245_000_000));
    assert_eq!(t("2020-01-02T03:04:05"), Some(1_577_934_245_000_000));
    assert_eq!(t("2020-02-30T03:04:05Z"), None);
    assert_eq!(t("yesterday"), None);
    assert_eq!(media("#EXTM3U\n#EXT-X-PROGRAM-DATE-TIME:x\n#EXTINF:1,\na.ts\n").quirks.bad_dates, 1);
}

#[test]
fn discontinuities_gaps_bitrates_and_the_start() {
    let m = media(
        "#EXTM3U\n#EXT-X-DISCONTINUITY-SEQUENCE:4\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-START:TIME-OFFSET=-12.5,PRECISE=YES\n#EXT-X-BITRATE:800\n#EXTINF:1,\na.ts\n#EXT-X-DISCONTINUITY\n#EXT-X-GAP\n#EXTINF:1,\nb.ts\n#EXT-X-BITRATE:900\n#EXTINF:1,\nc.ts\n",
    );
    assert_eq!(m.discontinuity_sequence, 4);
    assert!(m.independent_segments);
    assert_eq!(m.start.map(|s| (s.time_offset_us, s.precise)), Some((-12_500_000, true)));
    let s: Vec<_> = m.segments.iter().map(|s| (s.discontinuity, s.gap, s.bitrate_kbps)).collect();
    assert_eq!(s, [(false, false, Some(800)), (true, true, Some(800)), (false, false, Some(900))]);
}

#[test]
fn date_ranges_keep_every_attribute() {
    let m = media(
        "#EXTM3U\n#EXT-X-DATERANGE:ID=\"splice-6FFFFFF0\",CLASS=\"com.apple.hls.interstitial\",START-DATE=\"2014-03-05T11:15:00Z\",DURATION=59.993,PLANNED-DURATION=60,SCTE35-OUT=0xFC002F0000,END-ON-NEXT=YES,X-ASSET-URI=\"http://a/b,c\",X-RESTRICT=SKIP\n#EXTINF:1,\na.ts\n",
    );
    let d = m.dateranges.first().unwrap();
    assert_eq!(
        (d.id.as_str(), d.class.as_deref(), d.start_us),
        ("splice-6FFFFFF0", Some("com.apple.hls.interstitial"), Some(1_394_018_100_000_000))
    );
    assert_eq!(
        (d.duration_us, d.planned_duration_us, d.scte35_out.as_deref(), d.end_on_next),
        (Some(59_993_000), Some(60_000_000), Some("0xFC002F0000"), true)
    );
    let extra: Vec<_> = d.extra.iter().map(|e| (e.name.as_str(), e.value.as_str(), e.quoted)).collect();
    assert_eq!(extra, [("X-ASSET-URI", "http://a/b,c", true), ("X-RESTRICT", "SKIP", false)]);
}

#[test]
fn vendor_markers_are_listed_for_the_engine() {
    let m = media(
        "#EXTM3U\n#EXTINF:1,\na.ts\n#EXT-X-CUE-OUT:DURATION=30\n#EXT-OATCLS-SCTE35:/DAlAAAAAAA\n#EXTINF:1,\nb.ts\n#EXT-X-CUE-IN\n#EXT-X-TWITCH-PREFETCH:https://t/c.ts\n#EXT-X-UNKNOWN:ignored\n",
    );
    let k: Vec<_> = m.markers.iter().map(|k| (k.kind, k.before_segment, k.value.as_str())).collect();
    assert_eq!(
        k,
        [
            (MarkerKind::CueOut, 1, "DURATION=30"),
            (MarkerKind::Scte35, 1, "/DAlAAAAAAA"),
            (MarkerKind::CueIn, 2, ""),
            (MarkerKind::TwitchPrefetch, 2, "https://t/c.ts"),
        ]
    );
}

#[test]
fn what_is_not_a_playlist_is_refused_without_echoing_it() {
    let cases: [(&[u8], &str); 6] = [
        (b"<!DOCTYPE html><html>token=SECRET", "HTML"),
        (b"#EXTM3U\x00\x01\x02", "binary"),
        (b"\x89PNG\r\n\x1a\n", "#EXTM3U"),
        (b"", "empty"),
        (b"hello world SECRET-TOKEN-1234567890123456789012345", "#EXTM3U"),
        (b"#EXTM3U\n#EXTINF:1,\n\xff\xfe.ts\n", "UTF-8"),
    ];
    for (body, word) in cases {
        let why = refused(body).to_string();
        assert!(why.contains(word), "{why}");
        assert!(!why.contains("SECRET") && why.len() < 80, "{why}");
    }
    let iptv = refused(b"#EXTM3U\n#EXTINF:-1 tvg-id=\"bbc\" tvg-name=\"BBC\" group-title=\"UK\",BBC One\nhttp://x/1\n");
    assert_eq!(iptv, ParseError::ChannelList);
}

#[test]
fn a_playlist_that_mixes_segments_and_variants_is_refused() {
    assert_eq!(refused(b"#EXTM3U\n#EXTINF:1,\na.ts\n#EXT-X-STREAM-INF:BANDWIDTH=1\nb.m3u8\n"), ParseError::Mixed);
}

#[test]
fn limits_are_held() {
    let small = Limits { max_bytes: 100, ..Limits::default() };
    assert_eq!(parse(VOD.as_bytes(), &small).unwrap_err(), ParseError::TooLarge { limit: 100 });
    let few = Limits { max_segments: 1, ..Limits::default() };
    assert_eq!(parse(VOD.as_bytes(), &few).unwrap_err(), ParseError::Limit { what: "segments", limit: 1 });
    let long = format!("#EXTM3U\n#EXTINF:1,\n{}\n", "a".repeat(20_000));
    assert!(matches!(refused(long.as_bytes()), ParseError::Line { line: 3, .. }));
    let many = format!(
        "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,{}\n#EXTINF:1,\na.ts\n",
        (0..70).map(|i| format!("A{i}=1")).collect::<Vec<_>>().join(",")
    );
    assert!(matches!(refused(many.as_bytes()), ParseError::Line { line: 2, .. }));
    let ranges: String =
        (0..1001).map(|i| format!("#EXT-X-DATERANGE:ID=\"{i}\",START-DATE=\"2020-01-01T00:00:00Z\"\n")).collect();
    assert_eq!(
        refused(format!("#EXTM3U\n{ranges}").as_bytes()),
        ParseError::Limit { what: "date ranges", limit: 1000 }
    );
    let lenient = Limits { max_bytes: 16 << 20, ..Limits::default() };
    let too_many = format!("#EXTM3U\n{}", "#EXTINF:1,\ns.ts\n".repeat(100_001));
    assert_eq!(
        parse(too_many.as_bytes(), &lenient).unwrap_err(),
        ParseError::Limit { what: "segments", limit: 100_000 }
    );
    let ok = format!("#EXTM3U\n{}", "#EXTINF:1,\ns.ts\n".repeat(100_000));
    assert!(parse(ok.as_bytes(), &lenient).is_ok());
}

#[test]
fn variables_are_substituted_in_uris_and_attributes() {
    let m = media(
        "#EXTM3U\n#EXT-X-DEFINE:NAME=\"host\",VALUE=\"cdn.example\"\n#EXT-X-DEFINE:NAME=\"k\",VALUE=\"key1\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://{$host}/{$k}\"\n#EXTINF:1,\nhttps://{$host}/a{$k}.ts\n",
    );
    assert_eq!(m.segments.first().map(|s| s.uri.as_str()), Some("https://cdn.example/akey1.ts"));
    assert_eq!(
        m.segments.first().and_then(|s| s.keys.first()).and_then(|k| k.uri.as_deref()),
        Some("https://cdn.example/key1")
    );
    let imports = vec![("base".to_owned(), "https://o/p".to_owned())];
    let ctx = Context { imports: &imports, query: Some("a=1&sig=abc%2Fdef") };
    let text = "#EXTM3U\n#EXT-X-DEFINE:IMPORT=\"base\"\n#EXT-X-DEFINE:QUERYPARAM=\"sig\"\n#EXTINF:1,\n{$base}/a.ts?sig={$sig}\n";
    let Ok(Playlist::Media(m)) = parse_in(text.as_bytes(), &Limits::default(), &ctx) else { panic!() };
    assert_eq!(m.segments.first().map(|s| s.uri.as_str()), Some("https://o/p/a.ts?sig=abc%2Fdef"));
    assert!(parse(text.as_bytes(), &Limits::default()).is_err(), "an import the master does not define");
}

#[test]
fn variable_errors_and_bombs() {
    let l = Limits::default();
    assert_eq!(
        parse(b"#EXTM3U\n#EXTINF:1,\n{$nope}/a.ts\n", &l).unwrap_err(),
        ParseError::UndefinedVariable { line: 3 }
    );
    assert!(
        parse(b"#EXTM3U\n#EXT-X-DEFINE:NAME=\"a\",VALUE=\"1\"\n#EXT-X-DEFINE:NAME=\"a\",VALUE=\"2\"\n", &l).is_err()
    );
    assert!(parse(b"#EXTM3U\n#EXT-X-DEFINE:NAME=\"a b\",VALUE=\"1\"\n", &l).is_err());
    // Text that only looks like a reference stays as it is.
    let kept = media("#EXTM3U\n#EXTINF:1,\na{$ b}c{$.ts\n");
    assert_eq!(kept.segments.first().map(|s| s.uri.as_str()), Some("a{$ b}c{$.ts"));
    // 300 references to a 1 KB value in one line: 300 KB, past 64 KiB.
    let big = "x".repeat(1000);
    let line = "{$v}".repeat(300);
    let bomb = format!("#EXTM3U\n#EXT-X-DEFINE:NAME=\"v\",VALUE=\"{big}\"\n#EXTINF:1,\n{line}\n");
    assert_eq!(parse(bomb.as_bytes(), &l).unwrap_err(), ParseError::VariableBomb { line: 4 });
    // Each line within its bound, the lines together past the total.
    let each = "{$v}".repeat(60);
    let total = Limits { max_expanded_total: 100_000, ..l };
    let many =
        format!("#EXTM3U\n#EXT-X-DEFINE:NAME=\"v\",VALUE=\"{big}\"\n{}", format!("#EXTINF:1,\n{each}\n").repeat(5));
    assert!(matches!(parse(many.as_bytes(), &total).unwrap_err(), ParseError::VariableBomb { .. }));
    let defines: String = (0..300).map(|i| format!("#EXT-X-DEFINE:NAME=\"v{i}\",VALUE=\"1\"\n")).collect();
    assert_eq!(
        parse(format!("#EXTM3U\n{defines}").as_bytes(), &l).unwrap_err(),
        ParseError::Limit { what: "variables", limit: 256 }
    );
}

#[test]
fn canonical_text_parses_back_equal() {
    for template in crate::fuzzing::templates() {
        let Ok(Playlist::Media(m)) = parse(&template, &Limits::default()) else { continue };
        if template.windows(2).any(|w| w == b"{$") {
            continue;
        }
        let again = media(&m.to_text());
        assert_eq!(again.segments, m.segments);
        assert_eq!(again.dateranges, m.dateranges);
        assert_eq!(again.markers, m.markers);
    }
}
