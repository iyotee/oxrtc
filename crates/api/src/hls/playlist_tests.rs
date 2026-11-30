use std::time::{Duration, UNIX_EPOCH};

use bytes::Bytes;

use super::*;
use crate::hls::window::Settings;

fn window(gop: u64, seconds: u64) -> Window {
    let mut window = Window::new(Settings::default());
    window.new_init(true, None);
    for n in 0..seconds * 25 {
        let at = Duration::from_millis(n * 40);
        window.push(
            vec![Bytes::from_static(&[0; 4])],
            true,
            n % gop == 0,
            at,
            None,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000) + at,
        );
    }
    window
}

#[test]
fn rfc3339_in_utc_to_the_millisecond() {
    assert_eq!(rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    assert_eq!(rfc3339(UNIX_EPOCH + Duration::from_millis(1_700_000_000_250)), "2023-11-14T22:13:20.250Z");
    assert_eq!(rfc3339(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.000Z");
    assert_eq!(rfc3339(UNIX_EPOCH + Duration::from_secs(4_102_444_799)), "2099-12-31T23:59:59.000Z");
}

#[test]
fn the_master_playlist_is_go2rtcs() {
    let text = master("abc", &["avc1.64001f".to_owned(), "flac".to_owned()]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "#EXTM3U");
    assert!(lines.contains(&"#EXT-X-STREAM-INF:BANDWIDTH=192000,CODECS=\"avc1.64001f,fLaC\""));
    assert_eq!(lines.last(), Some(&"hls/playlist.m3u8?id=abc"));
}

#[test]
fn a_low_latency_fmp4_playlist() {
    let w = window(15, 5);
    let text = View { id: "s1", kind: Kind::Fmp4, window: &w, low_latency: true }.media();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(&lines[..3], &["#EXTM3U", "#EXT-X-VERSION:9", "#EXT-X-TARGETDURATION:2"]);
    assert!(lines.contains(&"#EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,PART-HOLD-BACK=0.200,HOLD-BACK=6.000"));
    assert!(lines.contains(&"#EXT-X-PART-INF:PART-TARGET=0.100"));
    assert!(lines.contains(&"#EXT-X-MEDIA-SEQUENCE:0"));
    assert_eq!(lines.iter().filter(|l| l.starts_with("#EXT-X-MAP:URI=\"init.mp4?id=s1&i=1\"")).count(), 1);
    let extinf: Vec<&str> = lines.iter().filter(|l| l.starts_with("#EXTINF:")).copied().collect();
    assert!(extinf.iter().all(|l| *l == "#EXTINF:1.200,"), "{extinf:?}");
    let segments: Vec<&str> = lines.iter().filter(|l| l.starts_with("segment.m4s")).copied().collect();
    assert_eq!(segments.first(), Some(&"segment.m4s?id=s1&n=0"));
    assert_eq!(lines.iter().filter(|l| l.starts_with("#EXT-X-PROGRAM-DATE-TIME:")).count(), segments.len() + 1);
    assert!(lines.contains(&"#EXT-X-PROGRAM-DATE-TIME:2023-11-14T22:13:20.000Z"));
    // Parts of the two newest complete segments and of the open one only.
    let parted: std::collections::BTreeSet<&str> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("#EXT-X-PART:"))
        .filter_map(|l| l.split("&n=").nth(1))
        .filter_map(|l| l.split('&').next())
        .collect();
    let open = w.open().unwrap().msn;
    let expected: std::collections::BTreeSet<String> = [open - 2, open - 1, open].iter().map(u64::to_string).collect();
    assert_eq!(parted, expected.iter().map(String::as_str).collect());
    assert!(lines.iter().any(|l| l.ends_with(",INDEPENDENT=YES")));
    let (msn, part) = w.next_part().unwrap();
    assert_eq!(
        lines.last().unwrap(),
        &format!("#EXT-X-PRELOAD-HINT:TYPE=PART,URI=\"segment.m4s?id=s1&n={msn}&p={part}\"")
    );
}

#[test]
fn a_ts_playlist_without_low_latency() {
    let w = window(160, 20);
    let text = View { id: "t", kind: Kind::Ts, window: &w, low_latency: false }.media();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(&lines[..3], &["#EXTM3U", "#EXT-X-VERSION:3", "#EXT-X-TARGETDURATION:7"]);
    assert!(!text.contains("EXT-X-PART") && !text.contains("EXT-X-MAP") && !text.contains("PRELOAD"));
    assert_eq!(lines.iter().filter(|l| **l == "#EXTINF:6.400,").count(), 3);
    assert!(lines.contains(&"segment.ts?id=t&n=2"));
    assert!(!text.contains("n=3"), "the open segment is not listed");
}

#[test]
fn a_dash_manifest_over_the_same_segments() {
    let w = window(25, 5);
    let zero = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let text = mpd("d", &w, &["avc1.64001f".to_owned()], None, zero, zero + Duration::from_secs(5), MpdAt::Session);
    assert!(text.contains("<Location>manifest.mpd?id=d</Location>") && !text.contains("BaseURL"));
    let api = mpd("d", &w, &["avc1.64001f".to_owned()], None, zero, zero, MpdAt::Api);
    assert!(api.contains("<BaseURL>hls/</BaseURL>\n  <Location>hls/manifest.mpd?id=d</Location>"), "{api}");
    assert!(text.contains("type=\"dynamic\""));
    assert!(text.contains("availabilityStartTime=\"2023-11-14T22:13:20.000Z\""));
    // By start time, with no number: FFmpeg reads `$Number$` as an index.
    assert!(text.contains("media=\"segment.m4s?id=d&amp;t=$Time$\">"), "{text}");
    assert!(!text.contains("startNumber") && !text.contains("$Number$"));
    assert!(text.contains("initialization=\"init.mp4?id=d&amp;i=1\""));
    assert!(text.contains("mimeType=\"video/mp4\"") && text.contains("codecs=\"avc1.64001f\""));
    assert_eq!(text.matches("<S t=").count(), w.segments().count());
    assert!(text.contains("<S t=\"1000\" d=\"1000\"/>"));
}
#[test]
fn a_dash_manifest_gives_the_picture_and_the_sound_a_set_each() {
    let w = window(25, 5);
    let zero = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let codecs = ["mp4a.40.2".to_owned(), "avc1.64001f".to_owned()];
    let text = mpd("d", &w, &codecs, Some(1), zero, zero, MpdAt::Session);
    assert_eq!(text.matches("<AdaptationSet ").count(), 2, "{text}");
    assert!(text.contains(r#"contentType="video" mimeType="video/mp4""#));
    assert!(text.contains(r#"contentType="audio" mimeType="audio/mp4""#));
    assert!(text.contains(r#"codecs="avc1.64001f""#) && text.contains(r#"codecs="mp4a.40.2""#), "one codec a set");
    for track in ["video", "audio"] {
        assert!(text.contains(&format!(r#"initialization="init.mp4?id=d&amp;i=1&amp;track={track}""#)), "{text}");
        assert!(text.contains(&format!(r#"media="segment.m4s?id=d&amp;t=$Time$&amp;track={track}""#)), "{text}");
    }
    assert_eq!(text.matches("<S t=").count(), 2 * w.segments().count(), "the same timeline in both");
    // A picture alone, or a sound alone: one set, no track named.
    for (codecs, video, content) in [(vec!["avc1.64001f"], Some(0), "video"), (vec!["opus"], None, "audio")] {
        let codecs: Vec<String> = codecs.into_iter().map(str::to_owned).collect();
        let text = mpd("d", &w, &codecs, video, zero, zero, MpdAt::Session);
        assert_eq!(text.matches("<AdaptationSet ").count(), 1);
        assert!(text.contains(&format!(r#"contentType="{content}""#)) && !text.contains("track="), "{text}");
    }
}

/// Every address a media playlist names is one of the four file names the
/// WebRTC Camera card's Home Assistant proxy forwards (`playlist.m3u8`,
/// `init.mp4`, `segment.m4s`, `segment.ts`: v3.6.1's `HLSView`), parts
/// and the preload hint included (D53). A part was `part.m4s` before, a
/// `404` through that proxy.
#[test]
fn every_address_of_a_media_playlist_passes_the_webrtc_camera_card_s_proxy() {
    let w = window(15, 5);
    for kind in [Kind::Fmp4, Kind::Ts] {
        let text = View { id: "s1", kind, window: &w, low_latency: true }.media();
        let mut uris: Vec<&str> = text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).collect();
        uris.extend(text.split("URI=\"").skip(1).filter_map(|rest| rest.split('"').next()));
        assert!(uris.iter().any(|u| u.contains("&p=")), "{kind:?} lists parts: {text}");
        for uri in &uris {
            let name = uri.split('?').next().unwrap_or_default();
            assert!(["playlist.m3u8", "init.mp4", "segment.m4s", "segment.ts"].contains(&name), "{kind:?}: {uri}");
        }
    }
}
