//! The media fragments FFmpeg 8.0.1 writes (HLS fMP4 segments of 1 and 6 s, a
//! fragmented MP4 cut every 200 ms as LL-HLS parts are, with B-frames, H.265,
//! Opus, audio only), read by [`FragmentReader`] and compared packet for packet
//! with what FFmpeg itself demuxes from the same bytes: size, Adler-32 of the
//! payload, decode and presentation time, keyframe flag.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use bytes::Bytes;
use oxrtc_core::MediaKind;
use oxrtc_hls_media::{FragmentEvent, FragmentReader, Init, ReadFrame};

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

fn run(program: &Path, args: &[&str], cwd: &Path) -> String {
    let out = Command::new(program).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hsfm2").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// FFmpeg's `framecrc` starts the sum at 0, not at 1.
fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (0u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

/// What FFmpeg demuxes: per stream, in order.
struct Packet {
    dts: i64,
    pts: i64,
    size: usize,
    adler: u32,
    key: bool,
}

fn demux(ffmpeg: &Path, ffprobe: &Path, file: &Path, cwd: &Path) -> Vec<Vec<Packet>> {
    let name = file.to_str().unwrap();
    let crc = run(ffmpeg, &["-v", "error", "-i", name, "-map", "0", "-c", "copy", "-f", "framecrc", "-"], cwd);
    let flags =
        run(ffprobe, &["-v", "error", "-show_entries", "packet=stream_index,flags", "-of", "csv=p=0", name], cwd);
    let mut keys: Vec<Vec<bool>> = Vec::new();
    for line in flags.lines() {
        let (stream, flag) = line.split_once(',').unwrap();
        let stream: usize = stream.trim().parse().unwrap();
        while keys.len() <= stream {
            keys.push(Vec::new());
        }
        keys[stream].push(flag.starts_with('K'));
    }
    let mut out: Vec<Vec<Packet>> = Vec::new();
    for line in crc.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let stream: usize = f[0].parse().unwrap();
        while out.len() <= stream {
            out.push(Vec::new());
        }
        let key = keys[stream][out[stream].len()];
        out[stream].push(Packet {
            dts: f[1].parse().unwrap(),
            pts: f[2].parse().unwrap(),
            size: f[4].parse().unwrap(),
            adler: u32::from_str_radix(f[5].trim_start_matches("0x"), 16).unwrap(),
            key,
        });
    }
    out
}

struct Case {
    name: &'static str,
    video: &'static [&'static str],
    audio: &'static [&'static str],
    /// HLS segment length in seconds, or 0 for one fragmented file cut every 200 ms.
    seconds: u32,
    length: u32,
}

const CASES: &[Case] = &[
    Case {
        name: "h264_bframes_aac_1s",
        video: &["-c:v", "libx264", "-bf", "2", "-profile:v", "high"],
        audio: &["-c:a", "aac", "-ar", "48000", "-ac", "2"],
        seconds: 1,
        length: 4,
    },
    Case {
        name: "h264_bframes_aac_6s",
        video: &["-c:v", "libx264", "-bf", "2", "-profile:v", "high", "-x264-params", "open-gop=1"],
        audio: &["-c:a", "aac", "-ar", "44100", "-ac", "1"],
        seconds: 6,
        length: 6,
    },
    Case {
        name: "h265_hvc1_opus_1s",
        video: &["-c:v", "libx265", "-tag:v", "hvc1"],
        audio: &["-c:a", "libopus", "-ac", "2"],
        seconds: 1,
        length: 2,
    },
    Case {
        name: "h265_hev1_aac_parts",
        video: &["-c:v", "libx265", "-tag:v", "hev1"],
        audio: &["-c:a", "aac", "-ar", "48000", "-ac", "2"],
        seconds: 0,
        length: 2,
    },
    Case {
        name: "h264_parts",
        video: &["-c:v", "libx264", "-bf", "2"],
        audio: &["-c:a", "aac"],
        seconds: 0,
        length: 3,
    },
    Case {
        name: "aac_only_1s",
        video: &[],
        audio: &["-c:a", "aac", "-ar", "44100", "-ac", "2"],
        seconds: 1,
        length: 3,
    },
];

/// The init segment, and the segments after it, as separate pieces.
fn encode(ffmpeg: &Path, case: &Case, out: &Path) -> (Vec<u8>, Vec<Vec<u8>>) {
    let length = case.length.to_string();
    let mut args: Vec<&str> = vec!["-v", "error", "-y"];
    if !case.video.is_empty() {
        args.extend(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"]);
    }
    args.extend(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", &length, "-pix_fmt", "yuv420p"]);
    args.extend(case.video);
    args.extend(case.audio);
    if case.seconds > 0 {
        let seconds = case.seconds.to_string();
        args.extend(["-g", "25", "-f", "hls", "-hls_segment_type", "fmp4", "-hls_time", &seconds]);
        args.extend(["-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", "seg%d.m4s", "index.m3u8"]);
        run(ffmpeg, &args, out);
        let list = std::fs::read_to_string(out.join("index.m3u8")).unwrap();
        let segments =
            list.lines().filter(|l| l.ends_with(".m4s")).map(|l| std::fs::read(out.join(l)).unwrap()).collect();
        return (std::fs::read(out.join("init.mp4")).unwrap(), segments);
    }
    args.extend(["-g", "25", "-f", "mp4", "-frag_duration", "200000"]);
    args.extend(["-movflags", "empty_moov+default_base_moof", "parts.mp4"]);
    run(ffmpeg, &args, out);
    let file = std::fs::read(out.join("parts.mp4")).unwrap();
    let at = file.windows(4).position(|w| w == b"moof").unwrap() - 4;
    let (init, rest) = file.split_at(at);
    (init.to_vec(), vec![rest.to_vec()])
}

fn floor_div(value: i128, to: i128, from: i128) -> i64 {
    i64::try_from((value * to).div_euclid(from)).unwrap()
}

fn check(case: &Case, ffmpeg: &Path, ffprobe: &Path) {
    let out = dir(case.name);
    let (init_bytes, segments) = encode(ffmpeg, case, &out);
    assert!(!segments.is_empty(), "{}", case.name);
    let all = out.join("all.mp4");
    std::fs::write(&all, [init_bytes.clone(), segments.concat()].concat()).unwrap();
    let truth = demux(ffmpeg, ffprobe, &all, &out);
    let init = Init::parse(&init_bytes).unwrap();
    let mut reader = FragmentReader::new(&init);
    let mut got: Vec<Vec<ReadFrame>> = vec![Vec::new(); init.tracks.len()];
    let mut tracks_events = 0;
    for segment in &segments {
        let read = reader.read(&Bytes::from(segment.clone())).unwrap();
        for event in read.events {
            match event {
                FragmentEvent::Frame(frame) => {
                    let at = init.tracks.iter().position(|t| t.id == frame.track_id).unwrap();
                    got[at].push(frame);
                }
                FragmentEvent::Tracks(_) => tracks_events += 1,
                other => panic!("{}: {other:?}", case.name),
            }
        }
    }
    // FFmpeg writes the sets in the entry even for `hev1`, and repeats the
    // same ones in band: nothing changes, nothing is announced.
    assert_eq!(tracks_events, 0, "{}: parameter sets announced", case.name);
    assert_eq!(truth.len(), init.tracks.len(), "{}", case.name);
    for (n, (theirs, ours)) in truth.iter().zip(&got).enumerate() {
        let name = format!("{} track {n}", case.name);
        assert_eq!(ours.len(), theirs.len(), "{name}: packets");
        assert!(!ours.is_empty(), "{name}");
        let (scale, clock) = (i128::from(init.tracks[n].timescale), i128::from(reader.tracks()[n].clock_rate));
        // FFmpeg applies the edit list: every time of a track is shifted by one constant.
        let shift = i64::try_from(ours[0].ticks).unwrap() - theirs[0].dts;
        let video = reader.tracks()[n].kind == MediaKind::Video;
        for (i, (o, t)) in ours.iter().zip(theirs).enumerate() {
            assert_eq!(o.frame.data.len(), t.size, "{name} packet {i}: size");
            assert_eq!(adler32(&o.frame.data), t.adler, "{name} packet {i}: bytes");
            assert_eq!(i64::try_from(o.ticks).unwrap(), t.dts + shift, "{name} packet {i}: dts");
            assert_eq!(o.frame.pts, floor_div(i128::from(t.pts + shift), clock, scale), "{name} packet {i}: pts");
            assert_eq!(o.frame.keyframe, if video { t.key } else { true }, "{name} packet {i}: keyframe");
            assert_eq!(o.frame.track, u8::try_from(n).unwrap());
        }
        if video {
            assert!(ours[0].frame.keyframe, "{name}: starts on a keyframe");
            assert!(ours.iter().filter(|f| f.frame.keyframe).count() >= 2, "{name}: keyframes");
        }
    }
}

#[test]
fn ffmpeg_fragments_read_packet_for_packet_as_ffmpeg_demuxes_them() {
    let (Some(ffmpeg), Some(ffprobe)) = (tools::ffmpeg(), tools::ffprobe()) else { return };
    for case in CASES {
        let started = std::time::Instant::now();
        check(case, &ffmpeg, &ffprobe);
        eprintln!("{}: {:?}", case.name, started.elapsed());
    }
}
