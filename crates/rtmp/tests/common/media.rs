//! A clip made by FFmpeg as an FLV file, whose tags are the payloads RTMP
//! carries as messages of the same types.

use std::path::Path;
use std::time::Duration;

use bytes::Bytes;

use super::peers::tools;

/// One tag of an FLV file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub type_id: u8,
    pub timestamp: u32,
    pub data: Bytes,
}

/// The tags of an FLV file.
pub fn tags(file: &[u8]) -> Vec<Tag> {
    assert_eq!(&file[..3], b"FLV");
    // The header and the first previous-tag size.
    let mut at = 9 + 4;
    let mut out = Vec::new();
    while at + 11 <= file.len() {
        let head = &file[at..at + 11];
        let size = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        let timestamp = u32::from_be_bytes([head[7], head[4], head[5], head[6]]);
        let data = Bytes::copy_from_slice(&file[at + 11..at + 11 + size]);
        out.push(Tag { type_id: head[0], timestamp, data });
        at += 11 + size + 4;
    }
    out
}

/// Two seconds of H.264 at 25 pictures a second and AAC, in an FLV file at
/// `path`.
pub async fn clip(ffmpeg: &Path, path: &Path) {
    let args = [
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x120:rate=25",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100",
        "-t",
        "2",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "25",
        "-bf",
        "0",
        "-c:a",
        "aac",
        "-ac",
        "1",
        "-f",
        "flv",
        "-y",
    ];
    let mut args = args.to_vec();
    args.push(path.to_str().unwrap());
    let (ok, _, err) = tools::run(ffmpeg, &args, Duration::from_secs(60)).await;
    assert!(ok, "ffmpeg could not make the clip: {err}");
}

/// One packet as `framecrc` saw it.
#[derive(Clone, Debug, PartialEq, PartialOrd, Eq, Ord)]
pub struct Packet {
    /// The stream, the size and the checksum.
    pub what: (u32, u64, String),
    /// Decode and presentation times in milliseconds, as they came.
    pub dts: i64,
    pub pts: i64,
}

/// The packets `framecrc` writes for `input`, sorted.
pub async fn framecrc(ffmpeg: &Path, input: &str) -> Vec<Packet> {
    let args =
        ["-v", "error", "-copyts", "-i", input, "-map", "0:v", "-map", "0:a", "-c", "copy", "-f", "framecrc", "-"];
    let (ok, out, err) = tools::run(ffmpeg, &args, Duration::from_secs(60)).await;
    assert!(ok, "ffmpeg failed on {input}: {err}");
    // `#tb 1: 1/44100`: the time base of each stream's lines.
    let bases: Vec<i64> = out
        .lines()
        .filter_map(|l| l.strip_prefix("#tb "))
        .map(|l| l.rsplit('/').next().unwrap().parse().unwrap())
        .collect();
    let mut packets: Vec<Packet> = out
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|line| {
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            let stream: u32 = fields[0].parse().unwrap();
            let millis = |v: &str| v.parse::<i64>().unwrap() * 1000 / bases[stream as usize];
            Packet {
                what: (stream, fields[4].parse().unwrap(), fields[5].to_owned()),
                dts: millis(fields[1]),
                pts: millis(fields[2]),
            }
        })
        .collect();
    packets.sort();
    packets
}
