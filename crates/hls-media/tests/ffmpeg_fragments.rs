//! The media fragments FFmpeg 8.0.1 writes (HLS fMP4 segments of 1 and 6 s, a
//! fragmented MP4 cut every 200 ms as LL-HLS parts are, with B-frames, H.265,
//! Opus, audio only), read by [`FragmentReader`] and compared packet for packet
//! with what FFmpeg itself demuxes from the same bytes: size, Adler-32 of the
//! payload, decode and presentation time, keyframe flag.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::Path;

use bytes::Bytes;
use oxrtc_hls_media::{FragmentEvent, FragmentReader, Init, ReadFrame};

mod common;
use common::{compare, demux, dir, run, tools};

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
    compare(case.name, &truth, &got, &init, &reader);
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
