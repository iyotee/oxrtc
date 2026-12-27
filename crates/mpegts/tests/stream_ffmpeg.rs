//! The streaming writer's output read by real FFmpeg and by this crate's
//! source: real encoded input (libx264, libx265, AAC, Opus, G.711 A-law) written
//! as `StreamMux` writes `stream.ts`; `ffmpeg -v warning -xerror` and
//! `ffprobe -v warning` say nothing, ffprobe's packets agree on every pts, dts
//! and keyframe flag, a reader that joins anywhere gets the tables and a
//! keyframe, a constant rate holds, a restart is followed, G.711 comes back
//! bit for bit. Skipped when the binaries are absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../mp4/tests/common/mod.rs"]
mod common;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use common::tools::{ffmpeg, ffprobe, run};
use common::{Media, interleave};
use oxrtc_core::{Codec, Frame, TrackInfo};
use oxrtc_mpegts::{MuxOptions, SourceEvent, StreamMux, TIME_OFFSET, TsSource};

fn fields(line: &str) -> HashMap<String, String> {
    line.split('|').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
}

/// `media` through `mux`, in the order of their decode times.
fn feed(mux: &mut StreamMux, media: &[&Media]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in interleave(media) {
        let frame = Frame::new(f.track as u8, f.pts, f.key, f.data.clone());
        out.extend_from_slice(&mux.push_decoded(f.track, &frame, f.dts).unwrap());
    }
    out
}

fn mux_of(media: &[&Media], options: MuxOptions) -> StreamMux {
    let tracks: Vec<TrackInfo> = media.iter().map(|m| m.info.clone()).collect();
    StreamMux::new(&tracks, options).unwrap()
}

async fn quiet(args: &[&str]) {
    let ff = ffmpeg().unwrap();
    let (ok, _, err) = run(&ff, args, Duration::from_secs(90)).await;
    assert!(ok && err.trim().is_empty(), "ffmpeg {args:?}: {err}");
}

/// ffprobe's streams and packets of `path`; `strict`: and nothing said on its error stream (a
/// stream cut in the middle, or whose times jump, makes FFmpeg's decoder and demuxer say so, whoever wrote it).
async fn probe(path: &str, strict: bool) -> (Vec<HashMap<String, String>>, Vec<HashMap<String, String>>) {
    let probe = ffprobe().unwrap();
    let entries = "stream=index,codec_name,codec_type:packet=stream_index,pts,dts,flags";
    let args = ["-v", if strict { "warning" } else { "error" }, "-show_entries", entries, "-of", "compact=p=1", path];
    let (ok, out, err) = run(&probe, &args, Duration::from_secs(90)).await;
    let streams = out.lines().filter_map(|l| l.strip_prefix("stream|")).map(fields).collect();
    assert!(ok && (!strict || err.trim().is_empty()), "ffprobe {path}: {err}");
    let packets = out.lines().filter_map(|l| l.strip_prefix("packet|")).map(fields).collect();
    (streams, packets)
}

async fn check(dir: &Path, name: &str, media: &[&Media], codecs: &[&str]) -> Vec<u8> {
    let bytes = feed(&mut mux_of(media, MuxOptions::default()), media);
    let path = dir.join(format!("{name}.ts"));
    std::fs::write(&path, &bytes).unwrap();
    let p = path.to_str().unwrap();
    let (streams, packets) = probe(p, true).await;
    let names: Vec<&str> = streams.iter().map(|s| s["codec_name"].as_str()).collect();
    assert_eq!(names, codecs, "{name}");
    for (index, m) in media.iter().enumerate() {
        let of: Vec<_> = packets.iter().filter(|p| p["stream_index"] == index.to_string()).collect();
        assert_eq!(of.len(), m.frames.len(), "{name}: packets of stream {index}");
        let rate = i64::from(m.info.clock_rate);
        for (packet, frame) in of.iter().zip(&m.frames) {
            let to90 = |t: i64| t * 90_000 / rate + TIME_OFFSET as i64;
            assert_eq!(packet["pts"].parse::<i64>().unwrap(), to90(frame.pts), "{name}: stream {index} pts");
            assert_eq!(packet["dts"].parse::<i64>().unwrap(), to90(frame.dts), "{name}: stream {index} dts");
            if m.info.codec.kind() == oxrtc_core::MediaKind::Video {
                assert_eq!(packet["flags"].starts_with('K'), frame.key, "{name}: a keyframe flag");
            }
        }
    }
    quiet(&["-v", "warning", "-xerror", "-i", p, "-map", "0", "-f", "null", "-"]).await;
    bytes
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_reads_the_stream_with_nothing_to_say() {
    let Some(ff) = ffmpeg() else { return };
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let h264 = common::video(&ff, Codec::H264, 4).await;
    let aac = common::aac(&ff, 4, 1).await;
    check(dir.path(), "h264_aac", &[&h264, &aac], &["h264", "aac"]).await;
    check(dir.path(), "aac_alone", &[&common::aac(&ff, 2, 0).await], &["aac"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_reads_h265_with_opus() {
    let Some(ff) = ffmpeg() else { return };
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let h265 = common::video(&ff, Codec::H265, 4).await;
    let opus = common::opus(&ff, 4, 1).await;
    check(dir.path(), "h265_opus", &[&h265, &opus], &["hevc", "opus"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_joins_anywhere_gets_the_tables_and_a_keyframe() {
    let Some(ff) = ffmpeg() else { return };
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let h264 = common::video(&ff, Codec::H264, 4).await;
    let aac = common::aac(&ff, 4, 1).await;
    joins_anywhere(dir.path(), &[&h264, &aac]).await;
}

/// A reader that joins at any byte: this crate's source at 200 offsets
/// (tracks, then a first picture that is a keyframe), FFmpeg at 6.
async fn joins_anywhere(dir: &Path, media: &[&Media]) {
    // Three runs five seconds apart: a keyframe stays ahead of every offset in the first 60 %.
    let runs: Vec<Media> = (0..3).flat_map(|k| shifted(media, 5 * k)).collect();
    let tracks = media.len();
    let runs: Vec<Media> = (0..tracks).map(|t| merge(&runs, t, tracks)).collect();
    let refs: Vec<&Media> = runs.iter().collect();
    let bytes = feed(&mut mux_of(&refs, MuxOptions::default()), &refs);
    let bytes = &bytes[..];
    for i in 0..200usize {
        let at = i * (bytes.len() * 6 / 10) / 200 + (i * 37) % 188;
        let mut source = TsSource::new();
        let mut events = Vec::new();
        for piece in bytes[at..].chunks(1316) {
            source.push(piece, &mut events);
        }
        source.finish(&mut events);
        let tracks = events.iter().position(|e| matches!(e, SourceEvent::Tracks(t) if t.len() == 2));
        assert!(tracks.is_some(), "joined at {at}: no tracks");
        let first = events.iter().find_map(|e| match e {
            SourceEvent::Frame { track: 0, keyframe, .. } => Some(*keyframe),
            _ => None,
        });
        assert_eq!(first, Some(true), "joined at {at}: the first picture is a keyframe");
    }
    for i in 0..6usize {
        let at = (i + 1) * (bytes.len() * 6 / 10) / 7 + 61 * i;
        let path = dir.join(format!("cut{i}.ts"));
        std::fs::write(&path, &bytes[at..]).unwrap();
        let (streams, packets) = probe(path.to_str().unwrap(), false).await;
        assert_eq!(streams.len(), 2, "FFmpeg joined at {at}");
        assert!(packets.iter().any(|p| p["stream_index"] == "0" && p["flags"].starts_with('K')));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn g711_comes_back_bit_for_bit_through_the_source_when_asked() {
    // FFmpeg 8.0.1 reads no stream type for G.711 (0x90 and 0x91: an unknown codec, 0x06: a
    // data stream; D169), so the writer carries it only when asked, for the readers that do:
    // go2rtc's Tapo type and this crate's source.
    let Some(ff) = ffmpeg() else { return };
    let (pcma, raw) = common::pcma(&ff, 3, 0).await;
    let refused = StreamMux::new(std::slice::from_ref(&pcma.info), MuxOptions::default());
    assert!(refused.is_err(), "not by default");
    for (codec, stream_type) in [(Codec::Pcma, 0x90), (Codec::Pcmu, 0x91)] {
        let media = Media { info: TrackInfo::audio(codec, 8000, 1), frames: pcma.frames.clone() };
        let options = MuxOptions { g711: true, ..MuxOptions::default() };
        let bytes = feed(&mut mux_of(&[&media], options), &[&media]);
        let mut source = TsSource::new();
        let mut events = Vec::new();
        for piece in bytes.chunks(1316) {
            source.push(piece, &mut events);
        }
        source.finish(&mut events);
        let tracks = events.iter().find_map(|e| if let SourceEvent::Tracks(t) = e { Some(t.clone()) } else { None });
        assert_eq!(tracks.unwrap()[0].codec, codec, "the type {stream_type:#x}");
        let samples: Vec<u8> = events
            .iter()
            .filter_map(|e| if let SourceEvent::Frame { data, .. } = e { Some(data.to_vec()) } else { None })
            .flatten()
            .collect();
        assert_eq!(samples, raw);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_constant_rate_holds_and_ffmpeg_reads_it_with_nothing_to_say() {
    let Some(ff) = ffmpeg() else { return };
    let Some(probe_bin) = ffprobe() else { return };
    let dir = tempfile::tempdir().unwrap();
    let h264 = common::video(&ff, Codec::H264, 4).await;
    let aac = common::aac(&ff, 4, 1).await;
    let rate = 4_000_000u32;
    let options = MuxOptions { muxrate: Some(rate), ..MuxOptions::default() };
    let bytes = feed(&mut mux_of(&[&h264, &aac], options), &[&h264, &aac]);
    let path = dir.path().join("cbr.ts");
    std::fs::write(&path, &bytes).unwrap();
    let p = path.to_str().unwrap();
    quiet(&["-v", "warning", "-xerror", "-i", p, "-map", "0", "-f", "null", "-"]).await;
    let (ok, out, err) = run(
        &probe_bin,
        &["-v", "warning", "-show_entries", "format=duration:format=bit_rate", "-of", "compact=p=0", p],
        Duration::from_secs(60),
    )
    .await;
    assert!(ok && err.trim().is_empty(), "{err}");
    let seen = fields(out.lines().next().unwrap());
    let measured: f64 = seen["bit_rate"].parse().unwrap();
    // The 4 s of pictures at 4 Mbit/s: within 5 % (the first and last frames are partial slots).
    assert!((measured - f64::from(rate)).abs() / f64::from(rate) < 0.05, "{measured} against {rate}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_restarts_is_followed_by_ffmpeg_and_by_the_source() {
    let Some(ff) = ffmpeg() else { return };
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let h264 = common::video(&ff, Codec::H264, 2).await;
    let aac = common::aac(&ff, 2, 1).await;
    // The source starts again 100 s later: FFmpeg follows it with nothing to say.
    let later = shifted(&[&h264, &aac], 100);
    let mut mux = mux_of(&[&h264, &aac], MuxOptions::default());
    let mut bytes = feed(&mut mux, &[&h264, &aac]);
    mux.mark_discontinuity();
    bytes.extend_from_slice(&feed(&mut mux, &[&later[0], &later[1]]));
    let path = dir.path().join("restart.ts");
    std::fs::write(&path, &bytes).unwrap();
    let p = path.to_str().unwrap();
    let (streams, packets) = probe(p, false).await;
    assert_eq!(streams.len(), 2);
    let video = packets.iter().filter(|p| p["stream_index"] == "0").count();
    assert_eq!(video, 2 * h264.frames.len(), "every picture of both runs");
    quiet(&["-v", "error", "-xerror", "-i", p, "-map", "0", "-f", "null", "-"]).await;
    assert_eq!(mux.counters().discontinuities, 1);
    // The times start again from the same values (FFmpeg itself warns of a DTS out of order
    // there, whatever the stream): this crate's source reads every picture of both runs.
    let mut mux = mux_of(&[&h264, &aac], MuxOptions::default());
    let mut bytes = feed(&mut mux, &[&h264, &aac]);
    mux.mark_discontinuity();
    bytes.extend_from_slice(&feed(&mut mux, &[&h264, &aac]));
    let mut source = TsSource::new();
    let mut events = Vec::new();
    source.push(&bytes, &mut events);
    source.finish(&mut events);
    let pictures = events.iter().filter(|e| matches!(e, SourceEvent::Frame { track: 0, .. })).count();
    assert!(pictures >= 2 * h264.frames.len() - 2, "{pictures} pictures read through the restart");
}

/// `media` again, every time `seconds` later.
fn shifted(media: &[&Media], seconds: i64) -> Vec<Media> {
    media
        .iter()
        .map(|m| {
            let shift = seconds * i64::from(m.info.clock_rate);
            let frames = m.frames.iter().map(|f| common::Timed { pts: f.pts + shift, dts: f.dts + shift, ..f.clone() });
            Media { info: m.info.clone(), frames: frames.collect() }
        })
        .collect()
}

/// The runs' track `track` (of `tracks`) as one track.
fn merge(runs: &[Media], track: usize, tracks: usize) -> Media {
    let mine: Vec<&Media> = runs.iter().skip(track).step_by(tracks).collect();
    Media { info: mine[0].info.clone(), frames: mine.iter().flat_map(|m| m.frames.iter().cloned()).collect() }
}

/// The comparison with go2rtc's `GET /api/stream.ts` (D192): the file it served, read by the source
/// and written again by the streaming writer, to be read by FFmpeg beside the original
/// (`OXRTC_COMPARE_TS` the input, `OXRTC_COMPARE_OUT` the output).
#[test]
#[ignore = "needs a stream.ts of go2rtc"]
fn remux_a_foreign_stream_for_the_comparison() {
    let (Some(input), Some(output)) = (std::env::var_os("OXRTC_COMPARE_TS"), std::env::var_os("OXRTC_COMPARE_OUT"))
    else {
        return;
    };
    let bytes = std::fs::read(input).unwrap();
    let mut source = TsSource::new();
    let mut events = Vec::new();
    for piece in bytes.chunks(1316) {
        source.push(piece, &mut events);
    }
    source.finish(&mut events);
    let tracks = events
        .iter()
        .find_map(|e| if let SourceEvent::Tracks(t) = e { Some(t.clone()) } else { None })
        .expect("the source found no tracks");
    let mut mux = StreamMux::new(&tracks, MuxOptions::default()).unwrap();
    let mut out = Vec::new();
    // A subscription hands frames over in the order of their times, whatever the wire's interleave was.
    let rate = |track: u8| f64::from(tracks[usize::from(track)].clock_rate);
    let mut frames: Vec<_> = events.iter().filter(|e| matches!(e, SourceEvent::Frame { .. })).collect();
    frames.sort_by(|a, b| match (a, b) {
        (SourceEvent::Frame { track: ta, pts: pa, .. }, SourceEvent::Frame { track: tb, pts: pb, .. }) => {
            (*pa as f64 / rate(*ta)).total_cmp(&(*pb as f64 / rate(*tb)))
        }
        _ => std::cmp::Ordering::Equal,
    });
    for e in frames {
        if let SourceEvent::Frame { track, pts, dts, keyframe, data, .. } = e {
            let frame = Frame::new(*track, *pts, *keyframe, data.clone());
            out.extend_from_slice(&mux.push_decoded(usize::from(*track), &frame, dts.unwrap_or(*pts)).unwrap());
        }
    }
    std::fs::write(output, out).unwrap();
}
