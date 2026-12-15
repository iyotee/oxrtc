//! The public demuxer on streams real FFmpeg 8 writes (H.264 with B-frames
//! and AAC, H.265 with Opus, the 192-byte M2TS layout, a 204-byte layout,
//! null packets from `-muxrate`, tables at every frame, two programs, and
//! two encodes with other tables joined), against what ffprobe reads from the
//! same bytes: every packet's size, hash and times, the PES's bytes cut as
//! ffprobe cuts them. Each input is read whole, in single bytes, and cut in
//! two at the offsets that matter (the tables, every packet's edges) with the
//! same events every time. Skipped when the binaries are absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use oxrtc_mpegts::{DemuxEvent, Demuxer, PesPacket, Selection};
use tools::{ffmpeg, ffprobe, run};

const SECONDS: &str = "0.6";

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for x in data {
        a = (a + u32::from(*x)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn fields(line: &str) -> HashMap<String, String> {
    line.split('|').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
}

/// A file FFmpeg writes with `args` (inputs, codecs, muxer options).
async fn make(ff: &Path, dir: &Path, name: &str, args: &[&str]) -> Vec<u8> {
    let path = dir.join(name);
    let path_s = path.to_str().unwrap().to_owned();
    let mut all = vec!["-hide_banner", "-loglevel", "error", "-y"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", SECONDS, &path_s]);
    let (ok, _, err) = run(ff, &all, Duration::from_secs(120)).await;
    assert!(ok, "{name}: ffmpeg: {err}");
    std::fs::read(&path).unwrap()
}

const VIDEO: [&str; 4] = ["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"];
const SOUND: [&str; 4] = ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"];

fn h264_aac(extra: &[&str]) -> Vec<String> {
    let mut a: Vec<String> = VIDEO.iter().chain(SOUND.iter()).map(|s| (*s).to_owned()).collect();
    for s in ["-c:v", "libx264", "-g", "10", "-bf", "2", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "64k"] {
        a.push(s.to_owned());
    }
    a.extend(extra.iter().map(|s| (*s).to_owned()));
    a.extend(["-f".to_owned(), "mpegts".to_owned()]);
    a
}

fn hevc_opus(extra: &[&str]) -> Vec<String> {
    let mut a: Vec<String> = VIDEO.iter().chain(SOUND.iter()).map(|s| (*s).to_owned()).collect();
    for s in [
        "-c:v",
        "libx265",
        "-x265-params",
        "log-level=error:keyint=10:bframes=2",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "libopus",
        "-b:a",
        "48k",
    ] {
        a.push(s.to_owned());
    }
    a.extend(extra.iter().map(|s| (*s).to_owned()));
    a.extend(["-f".to_owned(), "mpegts".to_owned()]);
    a
}

async fn made(ff: &Path, dir: &Path, name: &str, args: Vec<String>) -> Vec<u8> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    make(ff, dir, name, &refs).await
}

/// (stream index, pts, dts, size, hash) of a packet.
type ProbedPacket = (String, Option<i64>, Option<i64>, usize, u32);

struct Probed {
    /// PID by ffprobe's stream index.
    pids: HashMap<String, u16>,
    /// Each packet, in order.
    packets: Vec<ProbedPacket>,
}

async fn probe(path: &Path) -> Probed {
    let p = ffprobe().unwrap();
    let args = [
        "-v",
        "error",
        "-show_entries",
        "stream=index,id:packet=stream_index,pts,dts,size,data_hash",
        "-show_data_hash",
        "adler32",
        "-of",
        "compact=p=1",
        path.to_str().unwrap(),
    ];
    let (ok, out, err) = run(&p, &args, Duration::from_secs(60)).await;
    assert!(ok && err.trim().is_empty(), "ffprobe: {err}");
    let mut pids = HashMap::new();
    let mut packets = Vec::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("stream|") {
            let f = fields(rest);
            let id = f["id"].trim_start_matches("0x");
            pids.insert(f["index"].clone(), u16::from_str_radix(id, 16).unwrap());
        } else if let Some(rest) = line.strip_prefix("packet|") {
            let f = fields(rest);
            let hash = f["data_hash"].rsplit(':').next().unwrap();
            packets.push((
                f["stream_index"].clone(),
                f["pts"].parse().ok(),
                f["dts"].parse().ok(),
                f["size"].parse().unwrap(),
                u32::from_str_radix(hash, 16).unwrap(),
            ));
        }
    }
    Probed { pids, packets }
}

fn read_all(data: &[u8], chunk: usize, select: Selection) -> (Vec<DemuxEvent>, Demuxer) {
    let mut d = Demuxer::new();
    d.select(select);
    let mut events = Vec::new();
    for c in data.chunks(chunk) {
        d.push(c, &mut events);
    }
    d.finish(&mut events);
    (events, d)
}

fn pes_of(events: &[DemuxEvent], pid: u16) -> Vec<&PesPacket> {
    events.iter().filter_map(|e| if let DemuxEvent::Pes(p) = e { (p.pid == pid).then_some(p) } else { None }).collect()
}

/// The PES of `pid` against ffprobe's packets of the stream: the bytes cut as
/// ffprobe cuts them have its hash and size, and each PES's times are those
/// of the packet that starts with it.
/// The Opus packets of a PES: the control headers (the Opus project's
/// encapsulation in MPEG-2 TS: `0x7FE` and flags, the size in 255s, optional
/// trims and extension) taken off, as FFmpeg's demuxer does.
fn opus_packets(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let [b0, b1, rest @ ..] = data {
        assert!(*b0 == 0x7F && b1 & 0xE0 == 0xE0, "an Opus control header");
        let mut rest = rest;
        let mut size = 0usize;
        loop {
            let (&b, after) = rest.split_first().unwrap();
            rest = after;
            size += usize::from(b);
            if b != 0xFF {
                break;
            }
        }
        if b1 & 0x10 != 0 {
            rest = &rest[2..];
        }
        if b1 & 0x08 != 0 {
            rest = &rest[2..];
        }
        if b1 & 0x04 != 0 {
            let len = usize::from(rest[0]);
            rest = &rest[1 + len..];
        }
        out.extend_from_slice(&rest[..size]);
        data = &rest[size..];
    }
    out
}

fn check_stream(name: &str, events: &[DemuxEvent], probed: &Probed, pid: u16) {
    let opus = events.iter().any(|e| {
        matches!(e, DemuxEvent::Streams(i) if i.streams.iter().any(|s| s.pid == pid && s.kind == oxrtc_mpegts::StreamKind::Opus))
    });
    let index = probed
        .pids
        .iter()
        .find(|(_, p)| **p == pid)
        .map(|(i, _)| i.clone())
        .unwrap_or_else(|| panic!("{name}: no stream {pid:#x}"));
    let theirs: Vec<_> = probed.packets.iter().filter(|p| p.0 == index).collect();
    let ours = pes_of(events, pid);
    assert!(!ours.is_empty(), "{name}: no PES on {pid:#x}");
    let bodies: Vec<Vec<u8>> =
        ours.iter().map(|p| if opus { opus_packets(&p.data) } else { p.data.to_vec() }).collect();
    let all: Vec<u8> = bodies.concat();
    let total: usize = theirs.iter().map(|p| p.3).sum();
    assert_eq!(all.len(), total, "{name} {pid:#x}: bytes");
    let mut starts = Vec::new();
    let mut at = 0;
    for (p, body) in ours.iter().zip(&bodies) {
        starts.push((at, p.pts, p.dts));
        at += body.len();
    }
    let mut at = 0;
    let mut matched = 0;
    for (_, pts, dts, size, hash) in &theirs {
        assert_eq!(adler32(&all[at..at + size]), *hash, "{name} {pid:#x}: packet at byte {at}");
        if let Some((_, our_pts, our_dts)) = starts.iter().find(|s| s.0 == at) {
            matched += 1;
            assert_eq!(our_pts.map(|t| t as i64), *pts, "{name} {pid:#x}: pts at byte {at}");
            assert_eq!(our_dts.or(*our_pts).map(|t| t as i64), *dts, "{name} {pid:#x}: dts at byte {at}");
        }
        at += size;
    }
    if exact_packet_boundaries() {
        assert_eq!(matched, ours.len(), "{name} {pid:#x}: every PES starts an ffprobe packet");
    } else {
        assert!(matched >= 1, "{name} {pid:#x}: the first PES starts an ffprobe packet");
    }
}

/// FFmpeg 7 and 8 cut H.265 packets where the PES do; 6.1's parser (Ubuntu
/// 24.04's) cuts some elsewhere, with the same bytes in the same order: there
/// the bytes and the times of the packets that coincide are compared, not
/// that every PES does.
fn exact_packet_boundaries() -> bool {
    static EXACT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *EXACT.get_or_init(|| {
        let Some(path) = ffprobe() else { return true };
        let Ok(out) = std::process::Command::new(path).arg("-version").output() else { return true };
        let text = String::from_utf8_lossy(&out.stdout);
        let major = text
            .lines()
            .next()
            .and_then(|l| l.split("version ").nth(1))
            .map(|v| v.trim_start_matches(|c: char| !c.is_ascii_digit()))
            .and_then(|v| v.split(['.', '-', ' ']).next())
            .and_then(|v| v.parse::<u32>().ok());
        major.is_none_or(|m| m >= 7)
    })
}

/// Reads `data` whole, in single bytes and cut in two at many offsets, and
/// compares the first with ffprobe.
fn check(name: &str, data: &[u8], probed: &Probed, select: Selection, pids: &[u16]) -> Vec<DemuxEvent> {
    let (whole, d) = read_all(data, data.len(), select);
    for pid in pids {
        check_stream(name, &whole, probed, *pid);
    }
    let c = d.counters();
    assert_eq!(
        (c.crc_errors, c.discontinuities, c.sync_losses, c.truncated_pes, c.bad_pes),
        (0, 0, 0, 0, 0),
        "{name}: {c:?}"
    );
    let (bytes, _) = read_all(data, 1, select);
    assert_eq!(bytes, whole, "{name}: single bytes");
    let mut cuts: Vec<usize> = (1..data.len().min(1500)).collect();
    cuts.extend((0..data.len()).filter(|k| matches!(k % 188, 0 | 1 | 3 | 4 | 5 | 100 | 187)));
    cuts.extend(data.len().saturating_sub(1200)..data.len());
    cuts.dedup();
    for cut in cuts {
        let mut d = Demuxer::new();
        d.select(select);
        let mut events = Vec::new();
        d.push(data.get(..cut).unwrap(), &mut events);
        d.push(data.get(cut..).unwrap(), &mut events);
        d.finish(&mut events);
        assert_eq!(events, whole, "{name}: cut at {cut}");
    }
    whole
}

fn pids_of(probed: &Probed) -> Vec<u16> {
    let mut v: Vec<u16> = probed.pids.values().copied().collect();
    v.sort_unstable();
    v
}

async fn tools_or_skip() -> Option<(std::path::PathBuf, tempfile::TempDir)> {
    let ff = ffmpeg()?;
    ffprobe()?;
    Some((ff, tempfile::tempdir().unwrap()))
}

#[tokio::test(flavor = "multi_thread")]
async fn h264_with_b_frames_and_aac() {
    let Some((ff, dir)) = tools_or_skip().await else { return };
    let data = made(&ff, dir.path(), "a.ts", h264_aac(&[])).await;
    let probed = probe(&dir.path().join("a.ts")).await;
    let events = check("h264+aac", &data, &probed, Selection::First, &pids_of(&probed));
    let Some(DemuxEvent::Streams(info)) = events.first() else { panic!() };
    assert_eq!(info.streams.len(), 2);
    assert!(
        pes_of(&events, 0x100).iter().any(|p| p.dts.is_some_and(|d| Some(d) != p.pts)),
        "B-frames have a decode time of their own"
    );
    assert!(pes_of(&events, 0x100).iter().any(|p| p.random_access));
    assert!(events.iter().any(|e| matches!(e, DemuxEvent::Pcr { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn h265_with_opus() {
    let Some((ff, dir)) = tools_or_skip().await else { return };
    let data = made(&ff, dir.path(), "a.ts", hevc_opus(&[])).await;
    let probed = probe(&dir.path().join("a.ts")).await;
    let events = check("hevc+opus", &data, &probed, Selection::First, &pids_of(&probed));
    let Some(DemuxEvent::Streams(info)) = events.first() else { panic!() };
    let kinds: Vec<_> = info.streams.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [oxrtc_mpegts::StreamKind::H265, oxrtc_mpegts::StreamKind::Opus]);
    assert_eq!(info.streams[1].registration, Some(*b"Opus"));
}

#[tokio::test(flavor = "multi_thread")]
async fn m2ts_and_204_byte_layouts_read_as_plain_ones() {
    let Some((ff, dir)) = tools_or_skip().await else { return };
    let plain = made(&ff, dir.path(), "plain.ts", h264_aac(&[])).await;
    let m2ts = made(&ff, dir.path(), "m2ts.ts", h264_aac(&["-mpegts_m2ts_mode", "1"])).await;
    assert_eq!(m2ts.get(4), Some(&0x47));
    assert_eq!(m2ts.len() % 192, 0);
    let probed = probe(&dir.path().join("plain.ts")).await;
    let pids = pids_of(&probed);
    let want = check("plain", &plain, &probed, Selection::First, &pids);
    // FFmpeg's M2TS mode numbers the PIDs of its own (0x1011, 0x1100): read as
    // ffprobe reads that file, and the same elementary bytes as the plain one's.
    let mprobed = probe(&dir.path().join("m2ts.ts")).await;
    let mpids = pids_of(&mprobed);
    let events = check("m2ts", &m2ts, &mprobed, Selection::First, &mpids);
    assert_eq!(mpids.len(), pids.len());
    for (pid, mpid) in pids.iter().zip(&mpids) {
        let a: Vec<_> = pes_of(&events, *mpid).iter().map(|p| (p.pts, p.dts, p.data.clone())).collect();
        let b: Vec<_> = pes_of(&want, *pid).iter().map(|p| (p.pts, p.dts, p.data.clone())).collect();
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(x, y)| x.2 == y.2), "m2ts: same bytes on {mpid:#x}");
    }
    let (_, d) = read_all(&m2ts, m2ts.len(), Selection::First);
    assert_eq!(d.counters().sync_losses, 0);
    assert!(d.counters().skipped_bytes <= 4, "only the first extra header is skipped");
    // 204: the same packets, sixteen bytes of parity after each.
    let mut rs = Vec::new();
    for p in plain.chunks(188) {
        rs.extend_from_slice(p);
        rs.extend_from_slice(&[0x5A; 16]);
    }
    check("204", &rs, &probed, Selection::First, &pids);
}

#[tokio::test(flavor = "multi_thread")]
async fn null_packets_and_tables_at_every_frame() {
    let Some((ff, dir)) = tools_or_skip().await else { return };
    let padded = made(&ff, dir.path(), "padded.ts", h264_aac(&["-muxrate", "3000000"])).await;
    let probed = probe(&dir.path().join("padded.ts")).await;
    let pids = pids_of(&probed);
    let (events, d) = read_all(&padded, 4096, Selection::First);
    assert!(d.counters().null_packets > 50, "{:?}", d.counters());
    check("muxrate", &padded, &probed, Selection::First, &pids);
    drop(events);
    let frames = made(&ff, dir.path(), "frames.ts", h264_aac(&["-mpegts_flags", "+pat_pmt_at_frames"])).await;
    let probed = probe(&dir.path().join("frames.ts")).await;
    let events = check("pat_pmt_at_frames", &frames, &probed, Selection::First, &pids_of(&probed));
    assert_eq!(
        events.iter().filter(|e| matches!(e, DemuxEvent::Streams(_))).count(),
        1,
        "repeated tables say nothing more"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_programs_are_listed_and_each_can_be_followed() {
    let Some((ff, dir)) = tools_or_skip().await else { return };
    let args: Vec<String> = [
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=25",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-f",
        "lavfi",
        "-i",
        "smptebars=size=320x240:rate=25",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=880:sample_rate=48000",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:v",
        "-map",
        "3:a",
        "-c:v",
        "libx264",
        "-g",
        "10",
        "-bf",
        "2",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "64k",
        "-program",
        "title=One:program_num=1:st=0:st=1",
        "-program",
        "title=Two:program_num=2:st=2:st=3",
        "-f",
        "mpegts",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let data = made(&ff, dir.path(), "two.ts", args).await;
    let probed = probe(&dir.path().join("two.ts")).await;
    let (_, d) = read_all(&data, data.len(), Selection::First);
    let programs = d.programs();
    assert_eq!(programs.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
    assert!(programs.iter().all(|p| p.streams.len() == 2 && p.version.is_some()));
    for (select, program) in [(Selection::First, &programs[0]), (Selection::Number(2), &programs[1])] {
        let pids: Vec<u16> = program.streams.iter().map(|s| s.pid).collect();
        let events = check("two programs", &data, &probed, select, &pids);
        let other = &programs[if program.number == 1 { 1 } else { 0 }];
        for s in &other.streams {
            assert!(
                pes_of(&events, s.pid).is_empty(),
                "program {} gives nothing of the other's {:#x}",
                program.number,
                s.pid
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_encodes_with_other_tables_joined() {
    let Some((ff, dir)) = tools_or_skip().await else { return };
    let first = made(&ff, dir.path(), "first.ts", h264_aac(&[])).await;
    let second = made(&ff, dir.path(), "second.ts", hevc_opus(&[])).await;
    let p1 = probe(&dir.path().join("first.ts")).await;
    let p2 = probe(&dir.path().join("second.ts")).await;
    let joined = [first.clone(), second.clone()].concat();
    let (events, d) = read_all(&joined, 1000, Selection::First);
    let streams: Vec<_> =
        events.iter().filter_map(|e| if let DemuxEvent::Streams(i) = e { Some(i) } else { None }).collect();
    assert_eq!(streams.len(), 2, "the second encode's tables are told");
    assert_ne!(streams[0].streams[0].kind, streams[1].streams[0].kind);
    assert!(d.counters().discontinuities >= 1, "the counters start again");
    // The second encode is whole; the first loses at most the PES the join cut.
    let (alone, _) = read_all(&second, second.len(), Selection::First);
    for pid in [0x100u16, 0x101] {
        let tail: Vec<_> = pes_of(&events, pid).into_iter().rev().take(pes_of(&alone, pid).len()).rev().collect();
        let want = pes_of(&alone, pid);
        assert_eq!(tail.len(), want.len());
        assert!(tail.iter().zip(&want).all(|(a, b)| a.data == b.data && a.pts == b.pts), "{pid:#x}");
        let (first_events, _) = read_all(&first, first.len(), Selection::First);
        let head = pes_of(&first_events, pid).len();
        let total = pes_of(&events, pid).len();
        assert!(
            total >= head - 1 + want.len() && total <= head + want.len(),
            "{pid:#x}: {total} PES of {head} and {}",
            want.len()
        );
    }
    check("first alone", &first, &p1, Selection::First, &pids_of(&p1));
    check("second alone", &second, &p2, Selection::First, &pids_of(&p2));
}
