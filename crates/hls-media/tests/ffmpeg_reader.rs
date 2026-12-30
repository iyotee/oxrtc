//! [`SegmentReader`] on the playlists FFmpeg writes: two encodes of different
//! sizes with an `EXT-X-DISCONTINUITY` between them (`-hls_flags
//! discont_start`), the sound of the second 300 ms late, then an origin that
//! starts again at media sequence 0. The playlists are read by oxrtc's own
//! parser; the offsets and packet counts are ffprobe's.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};

use bytes::Bytes;
use oxrtc_core::MediaKind;
use oxrtc_hls_media::{Event, MediaFrame, SegmentCtx, SegmentReader};
use oxrtc_hls_playlist::{Limits, Playlist, parse};

mod common;
use common::{dir, run, tools};

/// One encode as a playlist gives it.
struct Run {
    /// The init segment, then each segment and whether a discontinuity precedes it.
    map: Bytes,
    segments: Vec<(Bytes, bool)>,
    /// Sound start less picture start, in seconds, and the packets of each, as
    /// ffprobe says.
    offset: f64,
    packets: [usize; 2],
}

fn encode(ffmpeg: &Path, ffprobe: &Path, out: &Path, size: &str, late: &str) -> Run {
    let video = format!("testsrc=size={size}:rate=25");
    let mut args = vec!["-v", "error", "-y", "-f", "lavfi", "-i", video.as_str()];
    args.extend(["-itsoffset", late, "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "3"]);
    args.extend(["-pix_fmt", "yuv420p", "-c:v", "libx264", "-bf", "2", "-c:a", "aac", "-ac", "2", "-g", "25"]);
    args.extend(["-f", "hls", "-hls_segment_type", "fmp4", "-hls_time", "1", "-hls_list_size", "0"]);
    args.extend(["-hls_flags", "discont_start", "-hls_fmp4_init_filename", "init.mp4"]);
    args.extend(["-hls_segment_filename", "seg%d.m4s", "index.m3u8"]);
    run(ffmpeg, &args, out);
    let text = std::fs::read(out.join("index.m3u8")).unwrap();
    let Playlist::Media(list) = parse(&text, &Limits::default()).unwrap() else { panic!("a media playlist") };
    let read = |name: &str| Bytes::from(std::fs::read(out.join(name)).unwrap());
    let map = read(&list.segments[0].map.as_ref().expect("EXT-X-MAP").uri);
    let segments: Vec<(Bytes, bool)> = list.segments.iter().map(|s| (read(&s.uri), s.discontinuity)).collect();
    assert!(segments[0].1, "discont_start");

    let whole = segments.iter().fold(map.to_vec(), |mut all, s| {
        all.extend_from_slice(&s.0);
        all
    });
    std::fs::write(out.join("whole.mp4"), whole).unwrap();
    let ask = |entries: &str| {
        run(ffprobe, &["-v", "error", "-show_entries", entries, "-of", "csv=p=0", "whole.mp4"], out)
    };
    let starts = ask("stream=codec_type,start_time");
    let start = |kind: &str| {
        let line = starts.lines().find(|l| l.starts_with(kind)).unwrap();
        line.split(',').nth(1).unwrap().trim().parse::<f64>().unwrap()
    };
    let indices = ask("packet=stream_index");
    let count = |n: &str| indices.lines().filter(|l| l.trim().trim_end_matches(',') == n).count();
    Run { map, segments, offset: start("audio") - start("video"), packets: [count("0"), count("1")] }
}

/// What one pass over a run's segments gave.
#[derive(Default)]
struct Pass {
    events: Vec<Event>,
}

impl Pass {
    fn read(reader: &mut SegmentReader, run: &Run, first_msn: u64, announce: bool) -> Self {
        let mut events = Vec::new();
        for (i, (data, discontinuity)) in run.segments.iter().enumerate() {
            let ctx = SegmentCtx {
                msn: first_msn + i as u64,
                map: Some(run.map.clone()),
                discontinuity: announce && *discontinuity,
                ..SegmentCtx::default()
            };
            events.extend(reader.push(data, &ctx).unwrap());
        }
        Self { events }
    }

    fn frames(&self, track: u8) -> Vec<&MediaFrame> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Frame(f) if f.track == track => Some(f),
                _ => None,
            })
            .collect()
    }

    fn count(&self, wanted: fn(&Event) -> bool) -> usize {
        self.events.iter().filter(|e| wanted(e)).count()
    }

    fn check(&self, name: &str, run: &Run, tracks: usize, breaks: usize) {
        assert_eq!(self.count(|e| matches!(e, Event::Tracks(_))), tracks, "{name}: track lists");
        assert_eq!(self.count(|e| matches!(e, Event::Discontinuity)), breaks, "{name}: discontinuities");
        let other = self.count(|e| matches!(e, Event::Skipped { .. } | Event::Truncated | Event::Skew { .. }));
        assert_eq!(other, 0, "{name}");
        let (video, sound) = (self.frames(0), self.frames(1));
        assert_eq!([video.len(), sound.len()], run.packets, "{name}: packets");
        assert!(video[0].keyframe, "{name}");
        // Sound and picture keep the offset the stream gave them.
        #[allow(clippy::cast_precision_loss)]
        let first = |frames: &[&MediaFrame], rate: f64| frames.iter().map(|f| f.pts).min().unwrap() as f64 / rate;
        let offset = first(&sound, 48_000.0) - first(&video, 90_000.0);
        assert!((offset - run.offset).abs() < 0.002, "{name}: offset {offset} for ffprobe's {}", run.offset);
        // The pictures keep the camera's cadence, to the tick.
        let mut times: Vec<i64> = video.iter().map(|f| f.pts).collect();
        times.sort_unstable();
        assert!(times.windows(2).all(|w| w[1] - w[0] == 3600), "{name}: {times:?}");
    }
}

fn kinds(reader: &SegmentReader) -> Vec<MediaKind> {
    reader.tracks().iter().map(|t| t.kind).collect()
}

#[test]
fn ffmpegs_discontinuity_late_sound_and_a_restarted_origin() {
    let (Some(ffmpeg), Some(ffprobe)) = (tools::ffmpeg(), tools::ffprobe()) else { return };
    let base: PathBuf = dir("reader");
    let (a, b) = (base.join("a"), base.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let a = encode(&ffmpeg, &ffprobe, &a, "640x360", "0");
    let b = encode(&ffmpeg, &ffprobe, &b, "320x240", "0.3");
    assert!((b.offset - a.offset - 0.3).abs() < 0.05, "ffmpeg wrote the delay: {} and {}", a.offset, b.offset);

    let mut reader = SegmentReader::new();
    let first = Pass::read(&mut reader, &a, 0, true);
    first.check("the first encode", &a, 1, 0);
    let second = Pass::read(&mut reader, &b, a.segments.len() as u64, true);
    second.check("after EXT-X-DISCONTINUITY", &b, 1, 1);
    assert_eq!(kinds(&reader), [MediaKind::Video, MediaKind::Audio]);
    // The origin starts again, the same stream at media sequence 0, unannounced.
    let third = Pass::read(&mut reader, &b, 0, false);
    third.check("after the restart", &b, 0, 1);

    // One clock for the three: never back on a track, and each stretch starts
    // within a frame or so of the end of the one before.
    let passes = [&first, &second, &third];
    for track in 0..2 {
        let all: Vec<i64> = passes.iter().flat_map(|p| p.frames(track)).map(|f| f.dts).collect();
        assert!(all.windows(2).all(|w| w[1] > w[0]), "track {track}");
    }
    let times = |p: &Pass| [p.frames(0), p.frames(1)].concat().iter().map(|f| f.media_time).collect::<Vec<_>>();
    for pair in passes.windows(2) {
        let end = *times(pair[0]).iter().max().unwrap();
        let start = *times(pair[1]).iter().min().unwrap();
        let gap = start.checked_sub(end).expect("the next stretch starts after the last frame");
        assert!(gap.as_millis() <= 50, "{gap:?}");
    }
}
