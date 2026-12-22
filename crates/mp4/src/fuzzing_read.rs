//! The harness of the fuzz target `mp4_scan` and of its property tests: any
//! bytes into the production reader ([`crate::read`]), as an init segment and
//! as the parts after one. It returns an error naming the invariant that
//! broke; a panic is a defect by itself.

use std::sync::OnceLock;

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use crate::fuzzing::{H264_PPS, H264_SPS, hex};
use crate::read::{
    Init, MAX_INIT_BYTES, MAX_PART_SAMPLES, MAX_PARTS, SampleRef, ScanEnd, Scanner, patch_mvhd_duration, summarize,
};
use crate::{Fragmenting, MAX_TRACKS, Options, Writer};

/// A small valid file of the writer: H.264 with B-frame offsets and A-law, one
/// fragment per group of pictures. Kept: what the harness grafts input onto.
pub fn base_file() -> &'static [u8] {
    static FILE: OnceLock<Vec<u8>> = OnceLock::new();
    FILE.get_or_init(|| {
        let tracks = [
            TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) }),
            TrackInfo::audio(Codec::Pcma, 8000, 1),
        ];
        let options = Options { fragmenting: Fragmenting::GroupOfPictures, ..Options::default() };
        let Ok(mut writer) = Writer::new(&tracks, options) else { return Vec::new() };
        let mut out = writer.init_segment().to_vec();
        for i in 0..24i64 {
            let nal = Bytes::from(vec![0, 0, 0, 3, if i % 8 == 0 { 0x65 } else { 0x41 }, i as u8, 1]);
            let video = Frame::new(0, i * 3600 + 7200 * (i % 2), i % 8 == 0, nal);
            let sound = Frame::new(1, i * 320, true, Bytes::from(vec![0xd5; 320]));
            for (track, frame, dts) in [(0, video, i * 3600), (1, sound, i * 320)] {
                if let Ok(Some(fragment)) = writer.push_decoded(track, &frame, dts) {
                    out.extend_from_slice(&fragment.bytes);
                }
            }
        }
        if let Ok(Some(fragment)) = writer.flush() {
            out.extend_from_slice(&fragment.bytes);
        }
        out
    })
}

/// Everything one scan of `file` must keep to, with `init` as its header.
fn scan(file: &[u8], init: &Init) -> Result<(), String> {
    let len = file.len() as u64;
    let mut scanner = Scanner::new(file, init).map_err(|e| format!("new: {e}"))?;
    let mut samples: Vec<SampleRef> = Vec::new();
    for sample in scanner.by_ref() {
        let sample = sample.map_err(|e| format!("a slice failed to read: {e}"))?;
        if sample.offset < init.header_len || sample.offset.saturating_add(u64::from(sample.size)) > len {
            return Err(format!("a sample at {} of {} bytes in a file of {len}", sample.offset, sample.size));
        }
        if init.track(sample.track).is_none() {
            return Err(format!("a sample of track {}, which the init does not have", sample.track));
        }
        samples.push(sample);
    }
    let (valid, end) = (scanner.valid_len(), scanner.end());
    if valid > len.max(init.header_len) || valid < init.header_len.min(len) {
        return Err(format!("valid_len {valid} of a file of {len} with a header of {}", init.header_len));
    }
    if end.is_none() {
        return Err("the scan was over and said no reason".into());
    }
    if scanner.parts() > MAX_PARTS || samples.len() as u64 > scanner.parts().saturating_mul(MAX_PART_SAMPLES as u64) {
        return Err(format!("{} samples from {} parts", samples.len(), scanner.parts()));
    }
    // The file cut to valid_len holds the same samples and nothing else.
    let cut = file.get(..usize::try_from(valid).map_err(|_| "valid_len")?).ok_or("a valid_len past the file")?;
    if valid >= init.header_len {
        let mut again = Scanner::new(cut, init).map_err(|e| format!("new on the cut: {e}"))?;
        let rescanned: Vec<SampleRef> = again.by_ref().filter_map(Result::ok).collect();
        if rescanned != samples || again.end() != Some(ScanEnd::Clean) || again.valid_len() != valid {
            return Err(format!("the file cut to its valid_len {valid} does not scan to the same samples cleanly"));
        }
    }
    let summary = summarize(file, init).map_err(|e| format!("summarize: {e}"))?;
    if summary.samples != samples.len() as u64 || summary.valid_len != valid {
        return Err("summarize and the scanner disagree".into());
    }
    Ok(())
}

/// Checks what an init segment read from `data` says about itself.
fn header(data: &[u8]) -> Result<Option<Init>, String> {
    let Ok(init) = Init::parse(data) else {
        if Init::read(data).is_ok() {
            return Err("Init::read read a file Init::parse refused".into());
        }
        return Ok(None);
    };
    if init.header_len > data.len() as u64 || init.header_len > MAX_INIT_BYTES as u64 || init.tracks.len() > MAX_TRACKS
    {
        return Err(format!(
            "a header of {} bytes, {} tracks, in {} bytes",
            init.header_len,
            init.tracks.len(),
            data.len()
        ));
    }
    if Init::read(data).as_ref() != Ok(&init) {
        return Err("Init::read and Init::parse disagree".into());
    }
    for track in &init.tracks {
        // Converting an entry never panics; what it says is checked by the unit tests.
        let _ = track.track_info();
    }
    Ok(Some(init))
}

/// Any bytes as a file, and as what follows a valid init segment; the same
/// file with its `mvhd` patched.
pub fn scan_bytes(data: &[u8]) -> Result<(), String> {
    if let Some(init) = header(data)? {
        scan(data, &init)?;
        let mut patched = data.to_vec();
        if patch_mvhd_duration(&mut patched, 12_345) {
            let again = Init::parse(&patched).map_err(|e| format!("a patched header does not read: {e}"))?;
            if patched.len() != data.len()
                || again.tracks.len() != init.tracks.len()
                || again.header_len != init.header_len
            {
                return Err("patching mvhd changed the header's shape".into());
            }
        }
    }
    let base = base_file();
    let init = Init::parse(base).map_err(|e| format!("the base file does not read: {e}"))?;
    let head = base.get(..usize::try_from(init.header_len).unwrap_or(0)).ok_or("the base header")?;
    let grafted = [head, data].concat();
    scan(&grafted, &init)
}

/// The base file cut at `cut` and with the byte at `at` replaced by `value`
/// (counted from the first part), read as `data` would be.
pub fn damaged_bytes(cut: usize, at: usize, value: u8) -> Result<(), String> {
    let mut file = base_file().to_vec();
    let from = Init::parse(&file).map_or(0, |i| i.header_len as usize);
    let span = file.len().saturating_sub(from).max(1);
    if let Some(byte) = file.get_mut(from + at % span) {
        *byte = value;
    }
    file.truncate(from + cut % (span + 1));
    scan_bytes(&file)
}

#[cfg(test)]
#[path = "fuzzing_read_tests.rs"]
mod tests;
