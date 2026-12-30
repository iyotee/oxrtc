//! The harness of the `hls_playlist` fuzz target (`fuzz/`) and of its property
//! tests: any bytes as a playlist, valid playlists cut and mutated by the
//! input, attribute lists, codec lists and the variant selector. Returns an
//! error naming the invariant that broke; a panic is a defect by itself.

use crate::{
    Attrs, BandwidthPref, Context, Limits, Master, Media, Overrides, Playlist, Quirks, VideoPref, parse, parse_codecs,
    parse_in, select,
};

/// The limits of a fuzz run: small enough that the limits are reached.
pub fn limits() -> Limits {
    Limits {
        max_segments: 300,
        max_variants: 60,
        max_dateranges: 20,
        max_markers: 40,
        max_parts: 300,
        max_bytes: 64 * 1024,
        ..Limits::default()
    }
}

/// Valid playlists of every shape the parser reads: the seeds a mutation
/// starts from.
pub fn templates() -> Vec<Vec<u8>> {
    let texts = [
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:12\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"720@0\"\n#EXTINF:6.000,\nseg12.m4s\n#EXT-X-DISCONTINUITY\n#EXTINF:5.5,t\nseg13.m4s\n#EXT-X-ENDLIST\n",
        "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\",IV=0x00000000000000000000000000000001\n#EXT-X-PROGRAM-DATE-TIME:2026-12-15T10:00:00.250+01:00\n#EXT-X-BYTERANGE:1000@0\n#EXTINF:9.9,\na.ts\n#EXT-X-BYTERANGE:500\n#EXTINF:4,\na.ts\n#EXT-X-DATERANGE:ID=\"ad\",START-DATE=\"2026-12-15T10:00:10Z\",DURATION=15.5,X-C=\"1,2\",SCTE35-OUT=0xFC30\n#EXT-X-CUE-OUT:15\n#EXTINF:1,\nb.ts\n",
        "#EXTM3U\n#EXT-X-DEFINE:NAME=\"base\",VALUE=\"https://cdn.example/x\"\n#EXTINF:2,\n{$base}/1.ts\n#EXT-X-GAP\n#EXTINF:2,\n{$base}/2.ts\n",
        "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"English, main\",LANGUAGE=\"en\",DEFAULT=YES,AUTOSELECT=YES,CHANNELS=\"2\",URI=\"a/en.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"Francais\",LANGUAGE=\"fr\",AUTOSELECT=YES,URI=\"a/fr.m3u8\"\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"sub\",NAME=\"en\",URI=\"s.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,AVERAGE-BANDWIDTH=1800000,CODECS=\"avc1.64001F,mp4a.40.2\",RESOLUTION=1280x720,FRAME-RATE=29.970,AUDIO=\"aud\",SUBTITLES=\"sub\",CLOSED-CAPTIONS=NONE\nv720.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900000,CODECS=\"hvc1.1.6.L93.B0,ac-3\",RESOLUTION=640x360,AUDIO=\"aud\"\nv360.m3u8\n#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=100000,URI=\"i.m3u8\"\n#EXT-X-SESSION-DATA:DATA-ID=\"com.x\",VALUE=\"1\"\n#EXT-X-CONTENT-STEERING:SERVER-URI=\"https://s/steer\",PATHWAY-ID=\"a\"\n",
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=300000\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=300000\nlow-backup.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900000,CODECS=\"av01.0.05M.08,opus\"\nav1.m3u8\n",
        "#EXTM3U\n#EXT-X-VERSION:9\n#EXT-X-TARGETDURATION:4\n#EXT-X-SERVER-CONTROL:CAN-BLOCK-RELOAD=YES,CAN-SKIP-UNTIL=24,PART-HOLD-BACK=1.0\n#EXT-X-PART-INF:PART-TARGET=0.33334\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-SKIP:SKIPPED-SEGMENTS=2\n#EXT-X-PART:DURATION=0.33,URI=\"s9.mp4\",BYTERANGE=\"100@0\",INDEPENDENT=YES\n#EXT-X-PART:DURATION=0.33,URI=\"s9.mp4\",BYTERANGE=\"100\",GAP=YES\n#EXTINF:0.66,\ns9.mp4\n#EXT-X-DISCONTINUITY\n#EXT-X-PART:DURATION=0.33,URI=\"p10.0.mp4\"\n#EXT-X-PRELOAD-HINT:TYPE=PART,URI=\"p10.1.mp4\"\n#EXT-X-RENDITION-REPORT:URI=\"a.m3u8\",LAST-MSN=10,LAST-PART=0\n",
    ];
    texts.iter().map(|t| t.as_bytes().to_vec()).collect()
}

/// Everything about a playlist that survives writing it and reading it again.
fn content(media: &Media) -> Media {
    Media { quirks: Quirks::default(), ..media.clone() }
}

fn master_content(master: &Master) -> Master {
    Master { quirks: Quirks::default(), variants_without_uri: 0, variables: Vec::new(), ..master.clone() }
}

fn check_media(media: &Media, limits: &Limits, text_has_variables: bool) -> Result<(), String> {
    if media.segments.len() > limits.max_segments
        || media.dateranges.len() > limits.max_dateranges
        || media.markers.len() > limits.max_markers
    {
        return Err("a limit was not held".into());
    }
    if media.markers.iter().any(|m| m.before_segment > media.segments.len()) {
        return Err("a marker outside the segments".into());
    }
    let parts =
        media.segments.iter().map(|s| s.parts.len()).sum::<usize>() + media.open.as_ref().map_or(0, |o| o.parts.len());
    if parts > limits.max_parts || media.preload_hints.len() > 8 || media.rendition_reports.len() > limits.max_variants
    {
        return Err("a limit was not held".into());
    }
    if media.segments.iter().any(|s| s.uri.is_empty() || s.uri != s.uri.trim()) {
        return Err("a segment URI that is empty or not trimmed".into());
    }
    if text_has_variables {
        return Ok(());
    }
    let text = media.to_text();
    let again = parse(text.as_bytes(), limits).map_err(|e| format!("the canonical text does not parse: {e}"))?;
    match again {
        Playlist::Media(m) if content(&m) == content(media) => Ok(()),
        _ => Err("the canonical text does not parse back to the same media playlist".into()),
    }
}

fn check_master(master: &Master, limits: &Limits, text_has_variables: bool, steer: &[u8]) -> Result<(), String> {
    if master.variants.len() > limits.max_variants || master.renditions.len() > limits.max_variants {
        return Err("a limit was not held".into());
    }
    let n = steer.first().copied().unwrap_or(0);
    let pick = |i: usize| steer.get(i).copied().unwrap_or(0);
    let overrides = Overrides {
        variant: (n & 1 == 1).then(|| usize::from(pick(1)) % (master.variants.len() + 1)),
        bandwidth: match pick(2) % 4 {
            0 => None,
            1 => Some(BandwidthPref::Max),
            2 => Some(BandwidthPref::Min),
            _ => Some(BandwidthPref::AtMost(u64::from(pick(3)) * 10_000)),
        },
        resolution: (n & 2 == 2).then(|| (u32::from(pick(4)) * 10, u32::from(pick(5)) * 10)),
        audio: (n & 4 == 4).then(|| {
            ["en", "fr", "aud", "English, main", ""]
                .get(usize::from(pick(6)) % 5)
                .map_or(String::new(), |a| (*a).to_owned())
        }),
        video: match pick(7) % 3 {
            0 => None,
            1 => Some(VideoPref::H264),
            _ => Some(VideoPref::H265),
        },
    };
    if let Ok(selection) = select(master, &overrides) {
        let count = master.variants.len();
        if selection.variant >= count || selection.backups.iter().chain(&selection.failover).any(|&i| i >= count) {
            return Err("a selected variant that is not in the list".into());
        }
        if selection.audio.is_some_and(|a| a >= master.renditions.len()) {
            return Err("a selected rendition that is not in the list".into());
        }
        let mut seen: Vec<usize> = selection.failover.clone();
        seen.sort_unstable();
        seen.dedup();
        if seen.len() != selection.failover.len() || selection.failover.contains(&selection.variant) {
            return Err("a failover list with a repeat".into());
        }
        if select(master, &overrides) != Ok(selection) {
            return Err("a selection that is not deterministic".into());
        }
    }
    if text_has_variables {
        return Ok(());
    }
    let text = master.to_text();
    let defines_a_master =
        !master.variants.is_empty() || !master.renditions.is_empty() || !master.iframe_variants.is_empty();
    match parse(text.as_bytes(), limits) {
        Ok(Playlist::Master(m)) if master_content(&m) == master_content(master) => Ok(()),
        // Nothing but session tags: no tag tells a master from an empty media playlist.
        Ok(Playlist::Media(m)) if !defines_a_master && m.segments.is_empty() => Ok(()),
        Ok(_) => Err("the canonical text does not parse back to the same multivariant playlist".into()),
        Err(e) => Err(format!("the canonical text does not parse: {e}")),
    }
}

/// Any bytes as a playlist: parsed or refused, limits held, the canonical text
/// parses back equal, and a master's selection stays in the list.
pub fn playlist_bytes(data: &[u8]) -> Result<(), String> {
    let limits = limits();
    let ctx = Context { imports: &[], query: Some("a=1&token=xyz") };
    let has_variables = data.windows(2).any(|w| w == b"{$");
    // The selector's options come from the end of the input: a mutation
    // anywhere changes either the playlist or the options.
    let steer: Vec<u8> = data.iter().rev().take(8).copied().collect();
    let result = parse_in(data, &limits, &ctx);
    match result {
        Ok(Playlist::Media(media)) => check_media(&media, &limits, has_variables),
        Ok(Playlist::Master(master)) => check_master(&master, &limits, has_variables, &steer),
        Err(e) => {
            if e.to_string().is_empty() || e.to_string().len() > 200 {
                return Err("a refusal with no reason, or one that quotes the input".into());
            }
            Ok(())
        }
    }
}

/// Any bytes as an attribute list and as a codec list.
pub fn attribute_bytes(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    if let Ok(attrs) = Attrs::parse(&text, 8) {
        if attrs.len() > 8 {
            return Err("more attributes than the limit".into());
        }
        if attrs.iter().any(|a| a.name.is_empty()) {
            return Err("an attribute with no name".into());
        }
    }
    let codecs = parse_codecs(&text);
    if codecs.len() > crate::MAX_CODEC_ENTRIES || codecs.iter().any(|c| c.text.len() > crate::MAX_CODEC_TEXT) {
        return Err("a codec list past its bounds".into());
    }
    Ok(())
}
