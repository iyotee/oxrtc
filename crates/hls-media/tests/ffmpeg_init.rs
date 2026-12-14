//! The init segments FFmpeg 8.0.1 writes (a fragmented MP4 and an HLS
//! `init.mp4`), read by [`Init::parse`] and compared with what `ffprobe`
//! says of the same file and with the parameter sets and the AAC configuration
//! FFmpeg itself extracts from it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use oxrtc_core::aac::AudioConfig;
use oxrtc_core::{Codec, CodecParams, MediaKind};
use oxrtc_hls_media::{Entry, Init};

const FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
const FFPROBE: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffprobe.exe";

fn tool(var: &str, default: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(var).unwrap_or_else(|_| default.to_owned()));
    if path.is_file() {
        return Some(path);
    }
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{} not found: a skip is a failure here", path.display());
    eprintln!("SKIP: {} not found (set {var})", path.display());
    None
}

fn run(program: &Path, args: &[&str]) -> Vec<u8> {
    run_in(program, args, Path::new("."))
}

fn run_in(program: &Path, args: &[&str], cwd: &Path) -> Vec<u8> {
    let out = Command::new(program).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hsfm1").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The bytes before the first `moof`.
fn init_of(file: &[u8]) -> &[u8] {
    let mut at = 0;
    while at + 8 <= file.len() {
        let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        if &file[at + 4..at + 8] == b"moof" {
            return &file[..at];
        }
        at += size.max(8);
    }
    file
}

/// `key=value` pairs of `ffprobe -of flat`, as (stream index, key, value).
fn probe(ffprobe: &Path, file: &Path) -> Vec<(usize, String, String)> {
    let text = run(ffprobe, &["-v", "error", "-show_streams", "-of", "flat", file.to_str().unwrap()]);
    String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("streams.stream.")?;
            let (index, rest) = rest.split_once('.')?;
            let (key, value) = rest.split_once('=')?;
            Some((index.parse().ok()?, key.to_owned(), value.trim_matches('"').to_owned()))
        })
        .collect()
}

fn field<'a>(p: &'a [(usize, String, String)], stream: usize, key: &str) -> &'a str {
    p.iter().find(|(i, k, _)| *i == stream && k == key).map_or("", |(_, _, v)| v.as_str())
}

/// The NAL units of an Annex B stream.
fn nals(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (n, &s) in starts.iter().enumerate() {
        let mut e = starts.get(n + 1).map_or(stream.len(), |next| next - 3);
        while e > s && stream[e - 1] == 0 {
            e -= 1;
        }
        out.push(&stream[s..e]);
    }
    out
}

struct Case {
    name: &'static str,
    video: &'static [&'static str],
    audio: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "h264_aac_stereo_48k",
        video: &["-c:v", "libx264"],
        audio: &["-c:a", "aac", "-ar", "48000", "-ac", "2"],
    },
    Case {
        name: "h264_bframes_aac_mono_44k",
        video: &["-c:v", "libx264", "-bf", "2", "-profile:v", "high"],
        audio: &["-c:a", "aac", "-ar", "44100", "-ac", "1"],
    },
    Case {
        name: "h265_hvc1_opus",
        video: &["-c:v", "libx265", "-tag:v", "hvc1"],
        audio: &["-c:a", "libopus", "-ac", "2"],
    },
    Case {
        name: "h265_hev1_aac",
        video: &["-c:v", "libx265", "-tag:v", "hev1"],
        audio: &["-c:a", "aac", "-ar", "48000", "-ac", "2"],
    },
    Case { name: "h264_opus_mono", video: &["-c:v", "libx264"], audio: &["-c:a", "libopus", "-ac", "1"] },
    Case { name: "aac_only", video: &[], audio: &["-c:a", "aac", "-ar", "44100", "-ac", "2"] },
];

fn encode(ffmpeg: &Path, case: &Case, out: &Path, hls: bool) {
    let single = out.join("out.mp4");
    let mut args: Vec<&str> = vec!["-v", "error", "-y"];
    if !case.video.is_empty() {
        args.extend(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"]);
    }
    args.extend(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]);
    args.extend(["-t", "2", "-pix_fmt", "yuv420p"]);
    args.extend(case.video);
    args.extend(case.audio);
    if hls {
        args.extend(["-g", "25", "-f", "hls", "-hls_segment_type", "fmp4", "-hls_time", "1"]);
        args.extend(["-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", "seg%d.m4s", "index.m3u8"]);
        return drop(run_in(ffmpeg, &args, out));
    } else {
        args.extend(["-f", "mp4", "-movflags", "frag_keyframe+empty_moov+default_base_moof"]);
        args.push(single.to_str().unwrap());
    }
    run(ffmpeg, &args);
}

fn check(case: &Case, ffmpeg: &Path, ffprobe: &Path, file: &Path) {
    let bytes = std::fs::read(file).unwrap();
    let init = Init::parse(init_of(&bytes)).unwrap_or_else(|e| panic!("{}: {e}", case.name));
    let probed = probe(ffprobe, file);
    // The whole file parses to the same tracks: what follows moov is not read.
    assert_eq!(Init::parse(&bytes).map(|i| i.tracks.len()), Ok(init.tracks.len()), "{}", case.name);
    let wanted = usize::from(!case.video.is_empty()) + 1;
    assert_eq!(init.tracks.len(), wanted, "{}", case.name);
    for (n, track) in init.tracks.iter().enumerate() {
        let info = track.track_info().unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let name = format!("{} track {n}", case.name);
        let probe_name = field(&probed, n, "codec_name");
        let timescale = field(&probed, n, "time_base").rsplit('/').next().unwrap();
        assert_eq!(timescale.parse::<u32>().unwrap(), track.timescale, "{name} timescale");
        match info.kind {
            MediaKind::Video => {
                let (Entry::Hevc { width, height, .. } | Entry::Avc { width, height, .. }) = &track.entry else {
                    panic!("{name}: {:?}", track.entry)
                };
                assert_eq!(field(&probed, n, "width"), width.to_string(), "{name}");
                assert_eq!(field(&probed, n, "height"), height.to_string(), "{name}");
                video_sets(case, ffmpeg, file, &info.params, probe_name);
            }
            _ => {
                assert_eq!(field(&probed, n, "sample_rate"), info.clock_rate.to_string(), "{name}");
                assert_eq!(field(&probed, n, "channels"), info.channels.to_string(), "{name}");
                let expected = match info.codec {
                    Codec::Aac => "aac",
                    Codec::Opus => "opus",
                    other => panic!("{other:?}"),
                };
                assert_eq!(probe_name, expected, "{name}");
                if let CodecParams::Aac { config } = &info.params {
                    aac_config(ffmpeg, file, n, config, &name);
                }
            }
        }
        assert_eq!(track.id, field(&probed, n, "id").trim_start_matches("0x").parse::<u32>().unwrap_or(track.id));
    }
    let hevc_in_band = case.video.contains(&"hev1");
    assert_eq!(
        init.tracks.first().is_some_and(|t| t.entry.in_band() && !case.video.is_empty()),
        hevc_in_band,
        "{}",
        case.name
    );
}

/// The parameter sets FFmpeg's own bitstream filter finds in the stream are
/// the entry's.
fn video_sets(case: &Case, ffmpeg: &Path, file: &Path, params: &CodecParams, probe_name: &str) {
    let (filter, format) =
        if probe_name == "hevc" { ("hevc_mp4toannexb", "hevc") } else { ("h264_mp4toannexb", "h264") };
    let annexb = run(
        ffmpeg,
        &[
            "-v",
            "error",
            "-i",
            file.to_str().unwrap(),
            "-map",
            "0:v",
            "-c",
            "copy",
            "-bsf:v",
            filter,
            "-f",
            format,
            "-",
        ],
    );
    let units = nals(&annexb);
    let find = |kind: u8, hevc: bool| {
        units.iter().find(|n| n.first().is_some_and(|b| if hevc { (b >> 1) & 0x3F == kind } else { b & 0x1F == kind }))
    };
    match params {
        CodecParams::H264 { sps, pps } => {
            assert_eq!(&sps[..], *find(7, false).unwrap(), "{} SPS", case.name);
            assert_eq!(&pps[..], *find(8, false).unwrap(), "{} PPS", case.name);
        }
        CodecParams::H265 { vps, sps, pps } => {
            assert_eq!(&vps[..], *find(32, true).unwrap(), "{} VPS", case.name);
            assert_eq!(&sps[..], *find(33, true).unwrap(), "{} SPS", case.name);
            assert_eq!(&pps[..], *find(34, true).unwrap(), "{} PPS", case.name);
        }
        CodecParams::None => assert!(case.video.contains(&"hev1"), "{}: no parameter sets", case.name),
        other => panic!("{other:?}"),
    }
}

/// The ADTS header FFmpeg writes carries the object type, rate and channels
/// of the configuration.
fn aac_config(ffmpeg: &Path, file: &Path, stream: usize, config: &[u8], name: &str) {
    let map = format!("0:{stream}");
    let adts =
        run(ffmpeg, &["-v", "error", "-i", file.to_str().unwrap(), "-map", &map, "-c", "copy", "-f", "adts", "-"]);
    assert!(adts[0] == 0xFF && adts[1] & 0xF0 == 0xF0, "{name}: no ADTS sync");
    let object = (adts[2] >> 6) + 1;
    let rate_index = (adts[2] >> 2) & 0x0F;
    let channels = ((adts[2] & 1) << 2) | (adts[3] >> 6);
    let asc = AudioConfig::parse(config).unwrap();
    assert_eq!(
        (asc.object_type, asc.core_rate_index, asc.channel_configuration),
        (object, Some(rate_index), channels),
        "{name}"
    );
}

#[test]
fn ffmpeg_fragmented_mp4_inits_read_as_ffprobe_says() {
    let (Some(ffmpeg), Some(ffprobe)) = (tool("OXRTC_FFMPEG", FFMPEG), tool("OXRTC_FFPROBE", FFPROBE)) else { return };
    for case in CASES {
        let out = dir(case.name);
        encode(&ffmpeg, case, &out, false);
        check(case, &ffmpeg, &ffprobe, &out.join("out.mp4"));
    }
}

#[test]
fn ffmpeg_hls_fmp4_init_segments_read_as_ffprobe_says() {
    let (Some(ffmpeg), Some(ffprobe)) = (tool("OXRTC_FFMPEG", FFMPEG), tool("OXRTC_FFPROBE", FFPROBE)) else { return };
    for case in CASES.iter().filter(|c| matches!(c.name, "h264_aac_stereo_48k" | "h265_hvc1_opus" | "aac_only")) {
        let out = dir(&format!("hls_{}", case.name));
        encode(&ffmpeg, case, &out, true);
        let init = std::fs::read(out.join("init.mp4")).unwrap();
        let parsed = Init::parse(&init).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert!(parsed.tracks.iter().all(|t| t.track_info().is_ok()), "{}", case.name);
        // The playlist's first segment, init prepended, probes to the same tracks.
        let seg = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "m4s"))
            .unwrap();
        let joined = out.join("joined.mp4");
        std::fs::write(&joined, [init.as_slice(), &std::fs::read(seg).unwrap()].concat()).unwrap();
        check(case, &ffmpeg, &ffprobe, &joined);
    }
}
