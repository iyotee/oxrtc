//! FLV files FFmpeg writes, one for each codec set it puts in FLV, read by the
//! demuxer and held packet by packet against ffprobe's reading of the same
//! file. Skipped when FFmpeg is absent (a failure where OXRTC_NO_SKIP is set).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use common::{Read, packets, read, same_as_ffprobe};
use oxrtc_core::{Codec, CodecParams};
use tools::{ffmpeg, ffprobe, run};

const VIDEO: &[&str] = &["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"];
const SOUND: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100"];
const X264: &[&str] = &["-c:v", "libx264", "-g", "25", "-bf", "0", "-pix_fmt", "yuv420p"];
const BFRAMES: &[&str] = &["-c:v", "libx264", "-g", "25", "-bf", "3", "-pix_fmt", "yuv420p"];
const HEVC: &[&str] = &["-c:v", "libx265", "-x265-params", "log-level=error:keyint=25", "-pix_fmt", "yuv420p"];
const AAC: &[&str] = &["-c:a", "aac"];

struct Recipe {
    name: &'static str,
    args: Vec<&'static str>,
    codecs: &'static [Codec],
}

fn recipes() -> Vec<Recipe> {
    let recipe = |name, args: &[&[&'static str]], codecs| Recipe { name, args: args.concat(), codecs };
    vec![
        recipe("h264-aac", &[VIDEO, SOUND, X264, AAC], &[Codec::H264, Codec::Aac]),
        recipe("h264", &[VIDEO, X264], &[Codec::H264]),
        recipe("aac", &[SOUND, AAC], &[Codec::Aac]),
        recipe(
            "h264-alaw",
            &[VIDEO, SOUND, X264, &["-c:a", "pcm_alaw", "-ar", "8000", "-ac", "1"]],
            &[Codec::H264, Codec::Pcma],
        ),
        recipe(
            "h264-mulaw",
            &[VIDEO, SOUND, X264, &["-c:a", "pcm_mulaw", "-ar", "8000", "-ac", "1"]],
            &[Codec::H264, Codec::Pcmu],
        ),
        recipe("h264-pcm-le", &[VIDEO, SOUND, X264, &["-c:a", "pcm_s16le"]], &[Codec::H264, Codec::L16]),
        recipe("h264-mp3", &[VIDEO, SOUND, X264, &["-c:a", "libmp3lame"]], &[Codec::H264, Codec::MpegAudio]),
        recipe("hevc-aac", &[VIDEO, SOUND, HEVC, AAC], &[Codec::H265, Codec::Aac]),
        recipe("bframes-aac", &[VIDEO, SOUND, BFRAMES, AAC], &[Codec::H264, Codec::Aac]),
        recipe("late-start", &[VIDEO, SOUND, X264, AAC, &["-output_ts_offset", "20000"]], &[Codec::H264, Codec::Aac]),
    ]
}

async fn write_clip(ffmpeg: &Path, path: &str, args: &[&str]) {
    let mut all = vec!["-v", "error", "-y"];
    all.extend(args);
    all.extend(["-t", "3", "-f", "flv", path]);
    let (ok, _, err) = run(ffmpeg, &all, Duration::from_secs(90)).await;
    assert!(ok, "ffmpeg failed: {err}");
}

fn check_tracks(name: &str, read: &Read, codecs: &[Codec]) {
    let found: Vec<Codec> = read.tracks.iter().map(|t| t.codec).collect();
    assert_eq!(found.len(), codecs.len(), "{name}: {found:?}");
    for codec in codecs {
        let track = read.tracks.iter().find(|t| t.codec == *codec).unwrap_or_else(|| panic!("{name}: {found:?}"));
        let described = match codec {
            Codec::H264 => matches!(track.params, CodecParams::H264 { .. }),
            Codec::H265 => matches!(track.params, CodecParams::H265 { .. }),
            Codec::Aac => matches!(track.params, CodecParams::Aac { .. }) && track.clock_rate == 44_100,
            Codec::MpegAudio => matches!(track.params, CodecParams::MpegAudio { .. }) && track.clock_rate == 90_000,
            Codec::Pcma | Codec::Pcmu => track.clock_rate == 8000 && track.channels == 1,
            _ => track.clock_rate == 44_100,
        };
        assert!(described, "{name}: {track:?}");
        assert!(track.validate().is_ok(), "{name}: {:?}", track.validate());
    }
}

/// The enhanced `hvc1` tags of a file rewritten as the legacy codec id 12 the
/// Chinese CDNs send and FFmpeg's reader takes.
fn as_codec_id_12(file: &[u8]) -> Vec<u8> {
    let mut at = u32::from_be_bytes(file[5..9].try_into().unwrap()) as usize + 4;
    let mut out = file[..at].to_vec();
    while at + 11 <= file.len() {
        let size = u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]) as usize;
        let body = &file[at + 11..at + 11 + size];
        let mut new = body.to_vec();
        if file[at] == 9 && body[0] & 0x80 != 0 {
            let (frame_type, packet) = ((body[0] >> 4) & 7, body[0] & 0x0F);
            let (kind, cts, from) = match packet {
                0 => (0, [0; 3], 5),
                1 => (1, [body[5], body[6], body[7]], 8),
                3 => (1, [0; 3], 5),
                _ => (2, [0; 3], 5),
            };
            new = vec![(frame_type << 4) | 12, kind, cts[0], cts[1], cts[2]];
            new.extend(&body[from..]);
        }
        let length = (new.len() as u32).to_be_bytes();
        out.push(file[at]);
        out.extend(&length[1..]);
        out.extend(&file[at + 4..at + 11]);
        out.extend(&new);
        out.extend((new.len() as u32 + 11).to_be_bytes());
        at += 11 + size + 4;
    }
    out
}

/// The major version of the libavformat `program` is linked to (62 in FFmpeg 8.0).
async fn libavformat(program: &Path) -> u32 {
    let (ok, out, err) = tools::run(program, &["-version"], Duration::from_secs(30)).await;
    assert!(ok, "{err}");
    let line = out.lines().find_map(|l| l.strip_prefix("libavformat")).unwrap();
    line.split('.').next().unwrap().trim().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_file_ffmpeg_writes_reads_as_ffprobe_reads_it() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    for recipe in recipes() {
        let path = dir.path().join(format!("{}.flv", recipe.name)).to_string_lossy().into_owned();
        write_clip(&ffmpeg, &path, &recipe.args).await;
        let bytes = Bytes::from(std::fs::read(&path).unwrap());
        let theirs = packets(&ffprobe, &path).await;
        assert!(theirs.len() > 50, "{}: {} packets", recipe.name, theirs.len());
        let little_endian = recipe.name == "h264-pcm-le";
        // Whole, in network-sized pieces, and in pieces that cut every header.
        for piece in [bytes.len(), 1400, 7] {
            let ours = read(&bytes, piece);
            assert!(ours.refused.is_empty(), "{}: {:?}", recipe.name, ours.refused);
            check_tracks(recipe.name, &ours, recipe.codecs);
            same_as_ffprobe(recipe.name, &ours, &theirs, little_endian);
        }
        if recipe.name == "bframes-aac" {
            let ours = read(&bytes, bytes.len());
            let video: Vec<i64> = ours
                .frames
                .iter()
                .filter(|f| ours.tracks[usize::from(f.track)].codec == Codec::H264)
                .map(|f| f.pts)
                .collect();
            assert!(video.windows(2).any(|w| w[1] < w[0]), "the clip has no reordered picture");
        }
        if recipe.name == "h264-aac" {
            // A frame of a stream read whole is a slice of it, not a copy.
            let inside = bytes.as_ptr_range();
            assert!(read(&bytes, bytes.len()).frames.iter().all(|f| inside.contains(&f.data.as_ptr())));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hevc_under_codec_id_12_reads_as_ffprobe_reads_it() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hevc.flv").to_string_lossy().into_owned();
    let args: Vec<&str> = [VIDEO, SOUND, HEVC, AAC].concat();
    write_clip(&ffmpeg, &path, &args).await;
    let legacy = as_codec_id_12(&std::fs::read(&path).unwrap());
    let legacy_path = dir.path().join("legacy.flv").to_string_lossy().into_owned();
    std::fs::write(&legacy_path, &legacy).unwrap();
    let ours = read(&Bytes::from(legacy), 4096);
    check_tracks("codec id 12", &ours, &[Codec::H265, Codec::Aac]);
    // The file it was made from holds the same frames, in the form every FFmpeg reads.
    same_as_ffprobe("codec id 12", &ours, &packets(&ffprobe, &path).await, false);
    // Codec id 12 itself is read since FFmpeg 8.0: 7.1 hands the configuration on as a
    // frame, and four bytes of header with each picture (measured on 7.1.5).
    if libavformat(&ffprobe).await >= 62 {
        same_as_ffprobe("codec id 12", &ours, &packets(&ffprobe, &legacy_path).await, false);
    }
}
