//! The `onMetaData` of FLV files FFmpeg writes, one for each set of codecs it
//! puts in FLV, read by [`oxrtc_flv::amf`] and held against what ffprobe says
//! of the same file. Skipped when FFmpeg is absent (a failure where
//! OXRTC_NO_SKIP is set).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::path::Path;
use std::time::Duration;

use oxrtc_flv::amf::{AmfValue, Limits, read_items, write_items};
use tools::{ffmpeg, ffprobe, run};

const VIDEO: &[&str] = &["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"];
const SOUND: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100"];
const X264: &[&str] = &["-c:v", "libx264", "-g", "25", "-bf", "0", "-pix_fmt", "yuv420p"];
/// A title that is not ASCII, to see it come through as it was written.
const TITLE: &str = "Front door n\u{b0}1 \u{2014} caf\u{e9}";

struct Recipe {
    name: &'static str,
    args: Vec<&'static str>,
    /// `videocodecid`: the legacy number, or the FourCC of enhanced RTMP.
    video: Option<f64>,
    audio: Option<f64>,
}

fn fourcc(code: &[u8; 4]) -> f64 {
    f64::from(u32::from_be_bytes(*code))
}

fn recipes() -> Vec<Recipe> {
    let hevc: &[&str] = &["-c:v", "libx265", "-x265-params", "log-level=error", "-pix_fmt", "yuv420p"];
    let recipe = |name, args: Vec<&[&'static str]>, video, audio| Recipe { name, args: args.concat(), video, audio };
    vec![
        recipe("h264-aac", vec![VIDEO, SOUND, X264, &["-c:a", "aac"]], Some(7.0), Some(10.0)),
        recipe("h264", vec![VIDEO, X264], Some(7.0), None),
        recipe("aac", vec![SOUND, &["-c:a", "aac"]], None, Some(10.0)),
        recipe("h264-alaw", vec![VIDEO, SOUND, X264, &["-c:a", "pcm_alaw", "-ar", "8000"]], Some(7.0), Some(7.0)),
        recipe("h264-mulaw", vec![VIDEO, SOUND, X264, &["-c:a", "pcm_mulaw", "-ar", "8000"]], Some(7.0), Some(8.0)),
        recipe("h264-pcm", vec![VIDEO, SOUND, X264, &["-c:a", "pcm_s16le"]], Some(7.0), Some(3.0)),
        recipe("h264-mp3", vec![VIDEO, SOUND, X264, &["-c:a", "libmp3lame"]], Some(7.0), Some(2.0)),
        recipe("hevc-aac", vec![VIDEO, SOUND, hevc, &["-c:a", "aac"]], Some(fourcc(b"hvc1")), Some(10.0)),
    ]
}

/// The body of the first script tag of an FLV file.
fn script_tag(file: &[u8]) -> &[u8] {
    assert_eq!(&file[..3], b"FLV");
    let mut at = u32::from_be_bytes(file[5..9].try_into().unwrap()) as usize + 4;
    loop {
        let size = u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]) as usize;
        let body = &file[at + 11..at + 11 + size];
        if file[at] == 18 {
            return body;
        }
        at += 11 + size + 4;
    }
}

/// `key=value` lines of ffprobe's default output.
fn entry<'a>(output: &'a str, key: &str) -> Option<&'a str> {
    output.lines().find_map(|line| line.trim_end().strip_prefix(key)?.strip_prefix('='))
}

async fn probe(ffprobe: &Path, file: &str, entries: &str) -> String {
    let args = ["-v", "error", "-show_entries", entries, "-of", "default", file];
    let (ok, out, err) = run(ffprobe, &args, Duration::from_secs(30)).await;
    assert!(ok, "ffprobe failed: {err}");
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn on_meta_data_says_what_ffprobe_says() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    for Recipe { name, args, video, audio } in recipes() {
        let path = dir.path().join(format!("{name}.flv"));
        let path = path.to_str().unwrap();
        let mut all = vec!["-hide_banner", "-loglevel", "error"];
        all.extend_from_slice(&args);
        let title = format!("title={TITLE}");
        all.extend_from_slice(&["-t", "1", "-metadata", &title, "-f", "flv", "-y", path]);
        let (ok, _, err) = run(&ffmpeg, &all, Duration::from_secs(60)).await;
        assert!(ok, "{name}: {err}");

        let file = std::fs::read(path).unwrap();
        let body = script_tag(&file);
        let values = read_items(body, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(values.len(), 2, "{name}: {values:?}");
        assert_eq!(values[0].as_str(), Some("onMetaData"), "{name}");
        let data = &values[1];
        assert!(matches!(data, AmfValue::EcmaArray(_)), "{name}: {data:?}");
        let number = |key: &str| data.get(key).and_then(AmfValue::as_f64);

        let format = probe(&ffprobe, path, "format=duration,size:format_tags").await;
        // ffprobe takes an FLV file's duration from this very tag, and prints
        // six decimals of it.
        let duration: f64 = entry(&format, "duration").unwrap().parse().unwrap();
        assert!((number("duration").unwrap() - duration).abs() < 1e-5, "{name}: {duration}");
        assert_eq!(number("filesize"), Some(file.len() as f64), "{name}");
        assert_eq!(entry(&format, "size").unwrap(), file.len().to_string(), "{name}");
        assert_eq!(data.get("title").and_then(AmfValue::as_str), Some(TITLE), "{name}");
        assert_eq!(entry(&format, "TAG:title"), Some(TITLE), "{name}: {format}");
        let encoder = data.get("encoder").and_then(AmfValue::as_str);
        assert_eq!(entry(&format, "TAG:encoder"), encoder, "{name}");

        assert_eq!(number("videocodecid"), video, "{name}");
        assert_eq!(number("audiocodecid"), audio, "{name}");
        if video.is_some() {
            let streams = probe(&ffprobe, path, "stream=width,height,r_frame_rate").await;
            assert_eq!(number("width"), entry(&streams, "width").and_then(|w| w.parse().ok()), "{name}");
            assert_eq!(number("height"), entry(&streams, "height").and_then(|h| h.parse().ok()), "{name}");
            assert_eq!(number("framerate"), Some(25.0), "{name}");
        }
        if audio.is_some() {
            let streams = probe(&ffprobe, path, "stream=sample_rate,channels").await;
            let rate: f64 = entry(&streams, "sample_rate").unwrap().parse().unwrap();
            assert_eq!(number("audiosamplerate"), Some(rate), "{name}");
            assert_eq!(data.get("stereo").and_then(AmfValue::as_bool), Some(false), "{name}");
        }

        // Written by this crate, it is FFmpeg's tag byte for byte.
        assert_eq!(write_items(&values).unwrap(), body, "{name}");
    }
}
