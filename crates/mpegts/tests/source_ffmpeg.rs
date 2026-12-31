//! The source on streams real FFmpeg 8 writes, against what FFmpeg itself
//! reads from the same file: H.264 with and without B-frames, intra refresh and
//! access unit delimiters, H.265, AAC in ADTS and in LATM, and Opus. Every
//! picture's NAL units equal those of `ffmpeg -c copy -f h264|hevc` (access unit
//! delimiters and filler apart), every AAC frame those of `-f adts`, every Opus
//! packet's size ffprobe's, and every time and keyframe flag `ffprobe
//! -show_packets`'. Each file is read whole, byte by byte, and cut in pieces
//! with the same events. Skipped when the binaries are absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::path::{Path, PathBuf};
use std::time::Duration;

use oxrtc_core::frame::{AnnexBUnits, NalUnits, validate_avcc};
use oxrtc_core::{Codec, CodecParams};
use oxrtc_mpegts::{SourceEvent, TsSource};
use tools::{ffmpeg, ffprobe, run};

const SECONDS: &str = "1.4";
const VIDEO: [&str; 4] = ["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"];
const SOUND: [&str; 4] = ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"];

fn args(parts: &[&[&str]]) -> Vec<String> {
    parts.iter().flat_map(|p| p.iter().map(|s| (*s).to_owned())).collect()
}

async fn ffmpeg_run(ff: &Path, a: &[String]) {
    let mut all: Vec<&str> = vec!["-hide_banner", "-loglevel", "error", "-y"];
    all.extend(a.iter().map(String::as_str));
    let (ok, _, err) = run(ff, &all, Duration::from_secs(120)).await;
    assert!(ok, "ffmpeg {all:?}: {err}");
}

/// A transport stream FFmpeg writes, and its path.
async fn encode(ff: &Path, dir: &Path, name: &str, a: &[String]) -> PathBuf {
    let path = dir.join(name);
    let mut all = a.to_vec();
    all.extend(args(&[&["-t", SECONDS, "-f", "mpegts", path.to_str().unwrap()]]));
    ffmpeg_run(ff, &all).await;
    path
}

/// The elementary stream FFmpeg copies out of `ts`.
async fn copy_out(ff: &Path, dir: &Path, ts: &Path, map: &str, format: &str) -> Vec<u8> {
    let out = dir.join(format!("out-{map}.{format}").replace(':', "_"));
    ffmpeg_run(
        ff,
        &args(&[&["-i", ts.to_str().unwrap(), "-map", map, "-c", "copy", "-f", format, out.to_str().unwrap()]]),
    )
    .await;
    std::fs::read(out).unwrap()
}

/// (pts, dts, keyframe, size) of every packet of `select`, in the order FFmpeg gives them.
async fn packets(ts: &Path, select: &str) -> Vec<(i64, i64, bool, usize)> {
    let p = ffprobe().unwrap();
    let a = [
        "-v",
        "error",
        "-select_streams",
        select,
        "-show_entries",
        "packet=pts,dts,flags,size",
        "-of",
        "compact=p=0",
        ts.to_str().unwrap(),
    ];
    let (ok, out, err) = run(&p, &a, Duration::from_secs(60)).await;
    assert!(ok, "ffprobe: {err}");
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            let (mut pts, mut dts, mut key, mut size) = (0, 0, false, 0);
            for field in f {
                match field.split_once('=') {
                    Some(("pts", v)) => pts = v.parse().unwrap_or(0),
                    Some(("dts", v)) => dts = v.parse().unwrap_or(0),
                    Some(("flags", v)) => key = v.starts_with('K'),
                    Some(("size", v)) => size = v.parse().unwrap(),
                    _ => {}
                }
            }
            (pts, dts, key, size)
        })
        .collect()
}

fn read(data: &[u8], chunk: usize) -> Vec<SourceEvent> {
    let mut source = TsSource::new();
    let mut events = Vec::new();
    for c in data.chunks(chunk) {
        source.push(c, &mut events);
    }
    source.finish(&mut events);
    events
}

struct Frame {
    pts: i64,
    dts: Option<i64>,
    keyframe: bool,
    recovery_point: bool,
    data: Vec<u8>,
}

fn frames(events: &[SourceEvent], track: u8) -> Vec<Frame> {
    events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Frame { track: t, pts, dts, keyframe, recovery_point, data } if *t == track => Some(Frame {
                pts: *pts,
                dts: *dts,
                keyframe: *keyframe,
                recovery_point: *recovery_point,
                data: data.to_vec(),
            }),
            _ => None,
        })
        .collect()
}

fn tracks(events: &[SourceEvent]) -> Vec<oxrtc_core::TrackInfo> {
    match events.first() {
        Some(SourceEvent::Tracks(t)) => t.clone(),
        other => panic!("the first event is not the tracks: {other:?}"),
    }
}

/// The NAL units of an Annex B stream, without delimiters and filler.
fn annex_b_nals(es: &[u8], h265: bool) -> Vec<Vec<u8>> {
    AnnexBUnits::new(es).filter(|n| !skipped(n, h265)).map(<[u8]>::to_vec).collect()
}

fn skipped(nal: &[u8], h265: bool) -> bool {
    let kind = if h265 { (nal[0] >> 1) & 0x3F } else { nal[0] & 0x1F };
    if h265 { matches!(kind, 35 | 38) } else { matches!(kind, 9 | 12) }
}

fn picture_nals(frames: &[Frame]) -> Vec<Vec<u8>> {
    frames
        .iter()
        .flat_map(|f| {
            assert!(validate_avcc(&f.data).is_ok());
            NalUnits::new(&f.data).map(<[u8]>::to_vec).collect::<Vec<_>>()
        })
        .collect()
}

/// The frames of an ADTS file: the payloads.
fn adts_payloads(mut data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while data.len() >= 7 {
        assert!(data[0] == 0xFF && data[1] & 0xF0 == 0xF0);
        let len = (usize::from(data[3] & 3) << 11) | (usize::from(data[4]) << 3) | usize::from(data[5] >> 5);
        let header = if data[1] & 1 == 0 { 9 } else { 7 };
        out.push(data[header..len].to_vec());
        data = &data[len..];
    }
    out
}

/// The pictures against FFmpeg's: the units, the flags and the times in decode order.
async fn check_video(ff: &Path, dir: &Path, ts: &Path, h265: bool, name: &str) -> Vec<SourceEvent> {
    let data = std::fs::read(ts).unwrap();
    let events = read(&data, data.len());
    let video = frames(&events, 0);
    assert!(video.len() >= 30, "{name}: {} pictures", video.len());
    let es = copy_out(ff, dir, ts, "0:v:0", if h265 { "hevc" } else { "h264" }).await;
    assert_eq!(picture_nals(&video), annex_b_nals(&es, h265), "{name}: the NAL units are FFmpeg's");
    let theirs = packets(ts, "v:0").await;
    assert_eq!(theirs.len(), video.len(), "{name}: the pictures are FFmpeg's packets");
    for (i, (ours, (pts, dts, key, _))) in video.iter().zip(&theirs).enumerate() {
        assert_eq!(ours.pts - video[0].pts, pts - theirs[0].0, "{name}: pts of picture {i}");
        let eff = |f: &Frame| f.dts.unwrap_or(f.pts);
        assert_eq!(eff(ours) - eff(&video[0]), dts - theirs[0].1, "{name}: dts of picture {i}");
        assert_eq!(ours.keyframe || ours.recovery_point, *key, "{name}: keyframe flag of picture {i}");
    }
    let track = &tracks(&events)[0];
    assert_eq!(track.clock_rate, 90_000);
    match (&track.params, h265) {
        (CodecParams::H264 { .. }, false) | (CodecParams::H265 { .. }, true) => {}
        other => panic!("{name}: {other:?}"),
    }
    // Every keyframe is decodable on its own: the parameter sets are in band.
    for f in video.iter().filter(|f| f.keyframe) {
        let kinds: Vec<u8> =
            NalUnits::new(&f.data).map(|n| if h265 { (n[0] >> 1) & 0x3F } else { n[0] & 0x1F }).collect();
        let sets: &[u8] = if h265 { &[32, 33, 34] } else { &[7, 8] };
        assert!(sets.iter().all(|s| kinds.contains(s)), "{name}: a keyframe without its parameter sets: {kinds:?}");
    }
    // Any pieces, the same events.
    for chunk in [1usize, 188, 4093] {
        assert_eq!(read(&data, chunk), events, "{name}: chunks of {chunk}");
    }
    events
}

async fn check_adts(
    ff: &Path,
    dir: &Path,
    ts: &Path,
    track: u8,
    events: &[SourceEvent],
    name: &str,
    oracle: Option<Vec<u8>>,
) {
    let aac = frames(events, track);
    let es = match oracle {
        Some(es) => es,
        None => copy_out(ff, dir, ts, "0:a:0", "adts").await,
    };
    let want = adts_payloads(&es);
    let got: Vec<Vec<u8>> = aac.iter().map(|f| f.data.clone()).collect();
    // A second encode may end a frame sooner or later; every frame both have is the same.
    let common = got.len().min(want.len());
    assert!(got.len().abs_diff(want.len()) <= 2, "{name}: {} frames against FFmpeg's {}", got.len(), want.len());
    for i in 0..common {
        assert_eq!(got[i], want[i], "{name}: AAC frame {i} is FFmpeg's");
    }
    assert!(aac.iter().all(|f| f.keyframe));
    let theirs = packets(ts, "a:0").await;
    assert_eq!(theirs.len(), aac.len(), "{name}");
    for (i, (ours, (pts, ..))) in aac.iter().zip(&theirs).enumerate() {
        let ticks = (ours.pts - aac[0].pts) * 90_000 / 48_000;
        assert!(
            (ticks - (pts - theirs[0].0)).abs() <= 2,
            "{name}: pts of AAC frame {i}: {ticks} against {}",
            pts - theirs[0].0
        );
    }
    let t = &tracks(events)[usize::from(track)];
    assert_eq!((t.codec, t.clock_rate, t.channels), (Codec::Aac, 48_000, 1));
}

/// The input of the picture, then its encoder's options (the inputs come first).
fn h264(extra: &[&str]) -> Vec<String> {
    args(&[&VIDEO, &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "10"], extra])
}

#[tokio::test]
async fn h264_with_b_frames_and_aac() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let a = args(&[
        &VIDEO,
        &SOUND,
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "10", "-bf", "2"],
        &["-c:a", "aac", "-b:a", "64k", "-ac", "1"],
    ]);
    let ts = encode(&ff, dir.path(), "a.ts", &a).await;
    let events = check_video(&ff, dir.path(), &ts, false, "h264+aac").await;
    assert_eq!(tracks(&events).len(), 2);
    check_adts(&ff, dir.path(), &ts, 1, &events, "h264+aac", None).await;
    // Lip sync: the first AAC frame is where the first picture's decode time is, give or take
    // the encoders' own delays: well under a second.
    let (v, au) = (frames(&events, 0), frames(&events, 1));
    assert!((au[0].pts * 90_000 / 48_000 - v[0].dts.unwrap_or(v[0].pts)).abs() < 90_000);
}

#[tokio::test]
async fn h264_without_b_frames_with_its_own_delimiters_and_three_byte_start_codes() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let a = h264(&["-bf", "0", "-x264-params", "aud=1:annexb=1"]);
    let ts = encode(&ff, dir.path(), "b.ts", &a).await;
    check_video(&ff, dir.path(), &ts, false, "aud").await;
    // The writer of oxrtc's own HLS segments and `stream.ts`: no delimiter in the frames.
    let events = read(&std::fs::read(&ts).unwrap(), 4096);
    for f in frames(&events, 0) {
        assert!(NalUnits::new(&f.data).all(|n| n[0] & 0x1F != 9));
    }
}

#[tokio::test]
async fn h264_intra_refresh_has_one_keyframe_and_recovery_points() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let a = h264(&["-bf", "0", "-x264-params", "intra-refresh=1:keyint=12"]);
    let ts = encode(&ff, dir.path(), "r.ts", &a).await;
    let events = check_video(&ff, dir.path(), &ts, false, "intra-refresh").await;
    let v = frames(&events, 0);
    // IDR only is a keyframe (go2rtc's and MediaMTX's rule); the recovery points are told apart.
    assert_eq!(v.iter().filter(|f| f.keyframe).count(), 1);
    assert!(v.iter().any(|f| f.recovery_point), "the recovery point of the next wave is told");
}

#[tokio::test]
async fn h265_and_opus() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let a = args(&[
        &VIDEO,
        &SOUND,
        &["-c:v", "libx265", "-x265-params", "log-level=error:keyint=10:bframes=2", "-pix_fmt", "yuv420p"],
        &["-c:a", "libopus", "-b:a", "48k", "-ac", "2"],
    ]);
    let ts = encode(&ff, dir.path(), "h.ts", &a).await;
    let events = check_video(&ff, dir.path(), &ts, true, "hevc+opus").await;
    let t = tracks(&events);
    assert_eq!((t[1].codec, t[1].clock_rate, t[1].channels), (Codec::Opus, 48_000, 2));
    let opus = frames(&events, 1);
    let theirs = packets(&ts, "a:0").await;
    assert_eq!(opus.iter().map(|f| f.data.len()).collect::<Vec<_>>(), theirs.iter().map(|p| p.3).collect::<Vec<_>>());
    // 20 ms packets, each one after the one before in the sample clock.
    assert!(
        opus.windows(2).all(|w| w[1].pts - w[0].pts == 960),
        "{:?}",
        opus.iter().map(|f| f.pts).take(5).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn aac_in_latm_is_read_like_adts() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    // A LOAS file of the encoder's frames, then a transport stream that carries it as stream type 0x11.
    let latm = dir.path().join("a.latm");
    let adts = dir.path().join("a.aac");
    for (path, format) in [(&latm, "latm"), (&adts, "adts")] {
        let out = args(&[&SOUND, &["-c:a", "aac", "-ac", "1", "-t", SECONDS, "-f", format, path.to_str().unwrap()]]);
        ffmpeg_run(&ff, &out).await;
    }
    let a = args(&[
        &VIDEO,
        &["-i", latm.to_str().unwrap()],
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "10", "-bf", "0", "-c:a", "copy"],
    ]);
    let ts = encode(&ff, dir.path(), "l.ts", &a).await;
    let data = std::fs::read(&ts).unwrap();
    let events = read(&data, data.len());
    let kinds = tracks(&events);
    assert_eq!(kinds.len(), 2, "{events:?}");
    // The same encoder twice gives the same frames: the ADTS file is the oracle of the LOAS one.
    check_adts(&ff, dir.path(), &ts, 1, &events, "latm", Some(std::fs::read(adts).unwrap())).await;
}

/// The decode times (90 kHz) of the pictures and the times (48 kHz) of the
/// sound frames of a read, and how many jumps of the clock it closed.
fn clocks(data: &[u8]) -> (Vec<i64>, Vec<i64>, u64) {
    let mut source = TsSource::new();
    let mut events = Vec::new();
    source.push(data, &mut events);
    source.finish(&mut events);
    let video = frames(&events, 0);
    for f in &video {
        assert!(f.dts.is_none_or(|d| d <= f.pts), "decoded after it is shown: {} {:?}", f.pts, f.dts);
    }
    let decoded = video.iter().map(|f| f.dts.unwrap_or(f.pts)).collect();
    let sound = frames(&events, 1).iter().map(|f| f.pts).collect();
    (decoded, sound, source.counters().clock_jumps)
}

/// Pictures with B-frames and AAC, their clock starting at `offset` seconds.
async fn b_frames_at(ff: &Path, dir: &Path, name: &str, offset: &str) -> Vec<u8> {
    let a = args(&[
        &VIDEO,
        &SOUND,
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "10", "-bf", "2"],
        &["-c:a", "aac", "-b:a", "64k", "-ac", "1", "-output_ts_offset", offset],
    ]);
    std::fs::read(encode(ff, dir, name, &a).await).unwrap()
}

#[tokio::test]
async fn times_go_on_across_the_wrap_of_the_33_bit_clock() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    // 2^33 ticks of 90 kHz are 95 443.72 s; FFmpeg adds 1.4 s of its own.
    let data = b_frames_at(&ff, dir.path(), "wrap.ts", "95441.3").await;
    let written = packets(&dir.path().join("wrap.ts"), "v").await;
    let (decoded, sound, jumps) = clocks(&data);
    assert_eq!(decoded.len(), written.len());
    assert_eq!(jumps, 0, "a wrap is not a jump");
    // FFprobe unwraps too: its decode times are the reference.
    let first = written.first().unwrap().1;
    let want: Vec<i64> = written.iter().map(|p| p.1 - first).collect();
    let got: Vec<i64> = decoded.iter().map(|d| d - decoded.first().unwrap()).collect();
    assert_eq!(got, want);
    assert!(decoded.windows(2).all(|w| w[1] > w[0]));
    assert!(sound.windows(2).all(|w| w[1] - w[0] == 1024), "{:?}", &sound[..8]);
}

#[tokio::test]
async fn two_encodes_spliced_read_as_one_clock_with_the_sound_beside_its_picture() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut data = b_frames_at(&ff, dir.path(), "late.ts", "1000").await;
    let (first_pictures, ..) = clocks(&data);
    data.extend(b_frames_at(&ff, dir.path(), "early.ts", "0").await);
    let (decoded, sound, jumps) = clocks(&data);
    assert_eq!(jumps, 1, "the clock went back once");
    assert!(decoded.len() >= first_pictures.len() * 2 - 2, "{} pictures", decoded.len());
    let bad: Vec<_> = decoded.windows(2).enumerate().filter(|(_, w)| w[1] <= w[0] || w[1] - w[0] >= 90_000).collect();
    assert!(bad.is_empty(), "the clock stopped or went back: {bad:?} of {}", decoded.len());
    assert!(sound.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] < 48_000), "the sound stopped or went back");
    // The sound ends where the picture ends, as in each encode alone.
    let gap_ms = sound.last().unwrap() / 48 - decoded.last().unwrap() / 90;
    assert!(gap_ms.abs() < 500, "{gap_ms} ms between the last sound and the last picture");
}

#[tokio::test]
async fn joined_between_keyframes_the_picture_is_waited_for_and_not_left_out() {
    let (Some(ff), Some(_)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("join.ts");
    // A keyframe every 2 s: twice the time the tracks are waited for.
    let a = args(&[
        &VIDEO,
        &SOUND,
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "50", "-bf", "2"],
        &["-c:a", "aac", "-b:a", "64k", "-ac", "1", "-t", "4", "-f", "mpegts", path.to_str().unwrap()],
    ]);
    ffmpeg_run(&ff, &a).await;
    let data = std::fs::read(&path).unwrap();
    // Half a second in: past the first keyframe.
    let events = read(&data[data.len() / 8 / 188 * 188..], 1316);
    let lists: Vec<usize> =
        events.iter().filter_map(|e| if let SourceEvent::Tracks(t) = e { Some(t.len()) } else { None }).collect();
    assert_eq!(lists, vec![2], "the picture and the sound, said once");
    assert!(frames(&events, 0).first().is_some_and(|f| f.keyframe));
}
