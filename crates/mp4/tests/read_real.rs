//! The production reader against FFmpeg 8.0.1's `ffprobe` on real files: what
//! MediaMTX 1.21.3 recorded (the fixtures of `oxrtc-recstore`) and what the
//! writer writes from real encoder output. `ffprobe -show_packets` is the
//! oracle: every packet's stream, position, size, decode time and key flag
//! must be the scanner's sample, and a copy cut anywhere must stop at its last
//! complete part, which ffprobe then reads whole. Skipped when the binaries
//! are absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use common::tools::{ffmpeg, ffprobe, run};
use oxrtc_core::Codec;
use oxrtc_mp4::read::{Init, SampleRef, ScanEnd, Scanner, summarize};
use oxrtc_mp4::{Fragmenting, Options};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../recstore/tests/fixtures/rec");

/// ffprobe's packets of `path`: stream index, position, size, decode time, key flag.
async fn packets(path: &Path) -> Vec<(usize, u64, u32, i64, bool)> {
    let ffprobe = ffprobe().unwrap();
    let args = [
        "-v",
        "error",
        "-show_entries",
        "packet=stream_index,pos,size,dts,flags",
        "-of",
        "compact=p=1",
        path.to_str().unwrap(),
    ];
    let (ok, out, err) = run(&ffprobe, &args, Duration::from_secs(60)).await;
    assert!(ok && err.trim().is_empty(), "ffprobe: {err}");
    out.lines()
        .filter_map(|l| l.strip_prefix("packet|"))
        .map(|l| {
            let f: HashMap<&str, &str> = l.split('|').filter_map(|kv| kv.split_once('=')).collect();
            (
                f["stream_index"].parse().unwrap(),
                f["pos"].parse().unwrap(),
                f["size"].parse().unwrap(),
                f["dts"].parse().unwrap(),
                f["flags"].starts_with('K'),
            )
        })
        .collect()
}

/// The scanner's samples of `file`, with the track's index in `moov` order.
fn scanned(file: &[u8]) -> (Vec<(usize, SampleRef)>, Init, ScanEnd, u64) {
    let init = Init::parse(file).unwrap();
    let mut scanner = Scanner::new(file, &init).unwrap();
    let samples: Vec<SampleRef> = scanner.by_ref().map(Result::unwrap).collect();
    let indexed = samples.into_iter().map(|s| (init.tracks.iter().position(|t| t.id == s.track).unwrap(), s)).collect();
    (indexed, init, scanner.end().unwrap(), scanner.valid_len())
}

/// The scanner's samples are ffprobe's packets, one for one.
async fn same_as_ffprobe(dir: &Path, name: &str, file: &[u8]) {
    let path = dir.join(name);
    std::fs::write(&path, file).unwrap();
    let (samples, init, end, valid) = scanned(file);
    assert_eq!((end, valid), (ScanEnd::Clean, file.len() as u64), "{name}");
    let mut probed = packets(&path).await;
    let mut ours: Vec<(usize, u64, u32, i64, bool)> =
        samples.iter().map(|(i, s)| (*i, s.offset, s.size, s.dts as i64, s.sync)).collect();
    probed.sort_unstable();
    ours.sort_unstable();
    assert!(!ours.is_empty(), "{name}: no samples");
    assert_eq!(ours.len(), probed.len(), "{name}: sample count");
    for (a, b) in ours.iter().zip(&probed) {
        // Key flags: ffprobe marks every audio packet a key, as the writers do.
        assert_eq!(a, b, "{name}: sample (stream, offset, size, dts, key) against ffprobe");
    }
    assert_eq!(init.tracks.len(), probed.iter().map(|p| p.0).max().unwrap() + 1, "{name}: tracks");
}

#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_files_scan_to_ffprobes_packets() {
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for (n, rel) in [
        "h264aac/2026-12-08_09-59-55-717514_+0100.mp4",
        "h264aac/2026-12-08_09-59-59-622291_+0100.mp4",
        "mjpegg711/2026-12-08_09-59-53-435935_+0100.mp4",
        "mjpegg711/2026-12-08_09-59-56-163788_+0100.mp4",
    ]
    .iter()
    .enumerate()
    {
        same_as_ffprobe(dir.path(), &format!("m{n}.mp4"), &std::fs::read(format!("{FIXTURES}/{rel}")).unwrap()).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_writers_files_from_real_encoders_scan_to_ffprobes_packets() {
    let Some(ffmpeg) = ffmpeg() else { return };
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let h264 = common::video(&ffmpeg, Codec::H264, 3).await;
    let h265 = common::video(&ffmpeg, Codec::H265, 3).await;
    let aac = common::aac(&ffmpeg, 3, 1).await;
    let opus = common::opus(&ffmpeg, 3, 1).await;
    let (pcma, _) = common::pcma(&ffmpeg, 3, 1).await;
    let (pcma_alone, _) = common::pcma(&ffmpeg, 3, 0).await;
    let cases: [(&str, Vec<&common::Media>, Fragmenting); 4] = [
        ("h264_aac", vec![&h264, &aac], Fragmenting::EveryFrame),
        ("h265_opus", vec![&h265, &opus], Fragmenting::GroupOfPictures),
        ("h264_pcma", vec![&h264, &pcma], Fragmenting::Duration(Duration::from_millis(500))),
        ("pcma", vec![&pcma_alone], Fragmenting::Duration(Duration::from_millis(100))),
    ];
    for (name, media, fragmenting) in cases {
        let (writer, fragments) = common::write(&media, Options { fragmenting, ..Options::default() });
        let file = common::file(&writer, &fragments);
        same_as_ffprobe(dir.path(), &format!("{name}.mp4"), &file).await;
        // The duration of the parts is the longest track's.
        let init = Init::parse(&file).unwrap();
        let summary = summarize(&file, &init).unwrap();
        let longest = media.iter().map(|m| m.frames.len()).max().unwrap();
        assert!(summary.parts as usize == fragments.len(), "{name}: {} parts of {}", summary.parts, fragments.len());
        assert!(summary.duration_ns > 2_000_000_000, "{name}: {} ns for {longest} frames", summary.duration_ns);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_copy_stops_at_its_last_complete_part_and_ffprobe_reads_it_whole() {
    if ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = std::fs::read(format!("{FIXTURES}/h264aac/2026-12-08_09-59-55-717514_+0100.mp4")).unwrap();
    let init = Init::parse(&source).unwrap();
    let step = source.len() / 200;
    let mut seen = std::collections::BTreeSet::new();
    for cut in (init.header_len as usize..source.len()).step_by(step) {
        let part = &source[..cut];
        let (samples, _, end, valid) = scanned(part);
        assert!(valid <= cut as u64);
        assert_eq!(end == ScanEnd::Clean, valid == cut as u64, "cut at {cut}");
        if seen.insert(valid) {
            // One ffprobe per distinct end: the copy cut to it reads without a complaint.
            let path = dir.path().join(format!("cut{valid}.mp4"));
            std::fs::write(&path, &source[..valid as usize]).unwrap();
            assert_eq!(packets(&path).await.len(), samples.len(), "cut at {cut}, valid {valid}");
        }
    }
    assert!(seen.len() > 2, "the cuts fell in several parts");
}
