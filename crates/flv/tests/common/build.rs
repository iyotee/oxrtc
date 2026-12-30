//! FLV tags built by hand, for what no tool writes on demand: the streams of
//! cameras that leave things out or send them late, and broken ones. The
//! camera behaviours are those go2rtc 1.9.15 records in
//! `pkg/flv/producer.go` (`probe`).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::indexing_slicing)]

use oxrtc_flv::amf::{AmfValue, write_items};

pub const AUDIO: u8 = 8;
pub const VIDEO: u8 = 9;
pub const SCRIPT: u8 = 18;

/// An `avcC` with four-byte NAL prefixes; `level` tells two apart.
pub fn avc_header(level: u8) -> Vec<u8> {
    vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, level, 0xFF, 0xE1, 0, 4, 0x67, 0x64, 0, level, 1, 0, 2, 0x68, 0xEE]
}

/// One access unit of one NAL of two bytes, `mark` telling them apart.
pub fn avc_frame(keyframe: bool, mark: u8) -> Vec<u8> {
    let (first, nal) = if keyframe { (0x17, 0x65) } else { (0x27, 0x41) };
    vec![first, 1, 0, 0, 0, 0, 0, 0, 2, nal, mark]
}

pub fn aac_header() -> Vec<u8> {
    // AAC-LC, 16 kHz, mono.
    vec![0xAF, 0, 0x14, 0x08]
}

pub fn aac_frame(mark: u8) -> Vec<u8> {
    vec![0xAF, 1, mark, mark]
}

pub fn metadata(members: &[(&str, f64)]) -> Vec<u8> {
    let members = members.iter().map(|(k, v)| ((*k).to_owned(), AmfValue::from(*v))).collect();
    write_items(&["onMetaData".into(), AmfValue::EcmaArray(members)]).unwrap()
}

pub fn tag(kind: u8, timestamp: u32, body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32).to_be_bytes();
    let time = timestamp.to_be_bytes();
    let mut out = vec![kind, size[1], size[2], size[3], time[1], time[2], time[3], time[0], 0, 0, 0];
    out.extend_from_slice(body);
    out.extend((body.len() as u32 + 11).to_be_bytes());
    out
}

/// A file: the header with these flags, then the tags.
pub fn file(flags: u8, tags: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![b'F', b'L', b'V', 1, flags, 0, 0, 0, 9, 0, 0, 0, 0];
    for tag in tags {
        out.extend_from_slice(tag);
    }
    out
}
