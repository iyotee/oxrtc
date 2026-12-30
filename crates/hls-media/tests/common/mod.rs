//! What the real-path tests of the fragment reader share: what FFmpeg itself
//! demuxes from a file, and the packet for packet comparison with what
//! [`FragmentReader`] read from the same bytes.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use oxrtc_core::MediaKind;
use oxrtc_hls_media::{FragmentReader, Init, ReadFrame};

#[path = "../../../rtsp-server/tests/common/tools.rs"]
pub mod tools;

pub fn run(program: &Path, args: &[&str], cwd: &Path) -> String {
    let out = Command::new(program).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// An empty directory of one test case, under the target folder.
pub fn dir(name: &str) -> PathBuf {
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
pub struct Packet {
    dts: i64,
    pts: i64,
    size: usize,
    adler: u32,
    key: bool,
}

/// The packets of every stream of `file`, as `-c copy` hands them on.
pub fn demux(ffmpeg: &Path, ffprobe: &Path, file: &Path, cwd: &Path) -> Vec<Vec<Packet>> {
    let name = file.to_str().unwrap();
    let crc = run(ffmpeg, &["-v", "error", "-i", name, "-map", "0", "-c", "copy", "-f", "framecrc", "-"], cwd);
    let flags =
        run(ffprobe, &["-v", "error", "-show_entries", "packet=stream_index,flags", "-of", "csv=p=0", name], cwd);
    let mut keys: Vec<Vec<bool>> = Vec::new();
    for line in flags.lines().filter(|l| !l.trim().is_empty()) {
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

fn floor_div(value: i128, to: i128, from: i128) -> i64 {
    i64::try_from((value * to).div_euclid(from)).unwrap()
}

/// Every frame read (`got`, per track of `init`) is FFmpeg's packet: same
/// size and bytes, same decode and presentation time, same keyframe flag.
pub fn compare(case: &str, truth: &[Vec<Packet>], got: &[Vec<ReadFrame>], init: &Init, reader: &FragmentReader) {
    assert_eq!(truth.len(), init.tracks.len(), "{case}");
    for (n, (theirs, ours)) in truth.iter().zip(got).enumerate() {
        let name = format!("{case} track {n}");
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
