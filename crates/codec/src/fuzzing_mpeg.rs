//! The harness of the `codec_mpeg_headers` fuzz target and its property twin:
//! every MPEG parser of this crate on arbitrary bytes. Nothing panics; what a
//! parser reports lies within the input (offsets, lengths, counts); every
//! parameter set it builds passes the core's constructor; a scan stays under
//! its bound; and the AC-3 `dac3` builder reads back to the fields it was given.

use oxrtc_core::CodecParams;

use crate::{ac3, klv, latm, mpa, mpeg4v, mpeg12v};

fn check(ok: bool, what: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what.to_owned()) }
}

fn mpeg4(data: &[u8]) -> Result<(), String> {
    if let Some(config) = mpeg4v::parse_config(data) {
        check(config.bytes.len() <= data.len(), "mpeg4v: the config is longer than the input")?;
        check(config.params().is_ok(), "mpeg4v: a config the core refuses")?;
        check(config.vol.time_resolution > 0 && config.vol.width > 0 && config.vol.height > 0, "mpeg4v: empty layer")?;
        let vops = mpeg4v::scan_vops(data, &config.vol);
        check(vops.len() <= mpeg4v::MAX_VOPS, "mpeg4v: more VOPs than the bound")?;
        let mut timeline = mpeg4v::Timeline::default();
        for at in &vops {
            check(at.offset < data.len(), "mpeg4v: a VOP outside the input")?;
            let _ = timeline.date_at(&config.vol, at);
        }
    }
    Ok(())
}

fn mpeg12(data: &[u8]) -> Result<(), String> {
    if let Some(sequence) = mpeg12v::parse_sequence(data) {
        check(sequence.bytes.len() <= data.len(), "mpeg12v: the header is longer than the input")?;
        check(sequence.params().is_ok(), "mpeg12v: a header the core refuses")?;
        check(sequence.width > 0 && sequence.height > 0 && sequence.frame_rate.0 > 0, "mpeg12v: empty sequence")?;
    }
    let pictures = mpeg12v::scan_pictures(data);
    check(pictures.len() <= mpeg12v::MAX_PICTURES, "mpeg12v: more pictures than the bound")?;
    check(pictures.iter().all(|p| p.offset < data.len()), "mpeg12v: a picture outside the input")
}

fn audio(data: &[u8]) -> Result<(), String> {
    if let Some(header) = mpa::parse_header(data) {
        let len = header.frame_len();
        // The longest the tables allow: MPEG-2.5 Layer II (144 * 160 kbit/s / 8 kHz = 2880 bytes).
        check((4..=4096).contains(&len), "mpa: a frame length out of range")?;
        check(header.params().is_ok(), "mpa: parameters the core refuses")?;
    }
    if let Some(at) = mpa::find_sync(data) {
        check(at < data.len(), "mpa: a sync outside the input")?;
    }
    let frames = mpa::split_frames(data);
    check(frames.len() <= mpa::MAX_FRAMES, "mpa: more frames than the bound")?;
    let mut end = 0;
    for frame in &frames {
        check(frame.offset >= end && frame.offset + frame.len <= data.len(), "mpa: frames overlap or leave the input")?;
        end = frame.offset + frame.len;
    }
    Ok(())
}

fn dolby(data: &[u8]) -> Result<(), String> {
    if let Some(frame) = ac3::parse_ac3(data) {
        check(frame.frame_len() >= 128 && frame.channels() > 0, "ac3: an empty frame")?;
        let params = frame.params().map_err(|e| format!("ac3: {e}"))?;
        let bytes = ac3::dac3(&params).ok_or("ac3: no dac3")?;
        let bits = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
        let again = CodecParams::ac3(
            u8::try_from(bits >> 22 & 3).unwrap_or(9),
            u8::try_from(bits >> 17 & 31).unwrap_or(9),
            u8::try_from(bits >> 14 & 7).unwrap_or(9),
            u8::try_from(bits >> 11 & 7).unwrap_or(9),
            bits >> 10 & 1 == 1,
            u8::try_from(bits >> 5 & 31).unwrap_or(99),
        );
        check(again.as_ref() == Ok(&params), "ac3: dac3 does not read back to its fields")?;
    }
    if let Some(frame) = ac3::parse_eac3(data) {
        check(frame.frame_len >= 2 && frame.frame_len <= 4096, "eac3: a frame length out of range")?;
        if frame.stream_type != 1 {
            let params = ac3::eac3_params(&[frame]).ok_or("eac3: no dec3")?;
            check(params.is_ok(), "eac3: a dec3 the core refuses")?;
        }
    }
    let found = ac3::split(data);
    check(found.len() <= ac3::MAX_FRAMES, "ac3: more frames than the bound")?;
    for f in &found {
        check(f.offset + f.frame.len() <= data.len(), "ac3: a frame leaves the input")?;
        let _ = ac3::crc_ok(data.get(f.offset..f.offset + f.frame.len()).unwrap_or(&[]));
    }
    Ok(())
}

fn aac(data: &[u8]) -> Result<(), String> {
    let split = data.len() / 2;
    let config = latm::parse_stream_mux_config(data.get(..split).unwrap_or(&[]));
    if let Ok(config) = &config {
        check(!config.asc.is_empty() && config.asc.len() <= oxrtc_core::aac::MAX_CONFIG, "latm: an ASC out of range")?;
    }
    for present in [false, true] {
        if let Ok(element) = latm::parse_audio_mux_element(data, config.as_ref().ok(), present) {
            let total: usize = element.frames.iter().map(bytes::Bytes::len).sum();
            check(total <= data.len(), "latm: more payload than input")?;
            check(element.frames.len() <= 64, "latm: more sub frames than the field allows")?;
        }
    }
    Ok(())
}

fn metadata(data: &[u8]) -> Result<(), String> {
    let scan = klv::scan(data);
    check(scan.packets.len() <= klv::MAX_PACKETS && scan.consumed <= data.len(), "klv: a scan out of bounds")?;
    check(scan.counters.packets == scan.packets.len() as u64, "klv: the count does not match")?;
    for packet in &scan.packets {
        check(packet.key.starts_with(&klv::UL_PREFIX), "klv: a key without the label prefix")?;
        check(packet.value.len() <= klv::MAX_VALUE && packet.raw.len() <= data.len(), "klv: a value out of bounds")?;
        let _ = packet.checksum();
    }
    Ok(())
}

/// Every MPEG parser of the crate on `data`.
pub fn mpeg_headers(data: &[u8]) -> Result<(), String> {
    mpeg4(data)?;
    mpeg12(data)?;
    audio(data)?;
    dolby(data)?;
    aac(data)?;
    metadata(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Found by `PROPTEST_CASES=30000`: an MPEG-2.5 Layer II header at 8 kHz is 2880
        /// bytes long, which the bound of 2048 refused (a flake of the 256-case default).
        #[test]
        fn the_longest_header_the_tables_allow_is_in_bounds(_x in 0u8..1) {
            prop_assert_eq!(mpeg_headers(&[0xFF, 0xE4, 0xD8, 0x00]), Ok(()));
        }

        #[test]
        fn any_bytes_keep_the_parsers_in_bounds(data in proptest::collection::vec(any::<u8>(), 0..512)) {
            prop_assert_eq!(mpeg_headers(&data), Ok(()));
        }

        /// Bytes that start like a real header get past the first check of each parser.
        #[test]
        fn headers_followed_by_noise_stay_in_bounds(
            kind in 0usize..6,
            tail in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let head: &[u8] = [
                &[0u8, 0, 1, 0xB0, 0x01, 0, 0, 1, 0xB5, 0x09, 0, 0, 1, 0x20][..],
                &[0, 0, 1, 0xB3, 0x2D, 0x02, 0x40, 0x23, 0xFF, 0xFF, 0xFF, 0xA0][..],
                &[0xFF, 0xFB, 0x90, 0x00][..],
                &[0x0B, 0x77, 0, 0, 0x1C, 0x40, 0xE1][..],
                &[0x0B, 0x77, 0x03, 0x7F, 0x30, 0xA0, 0x80][..],
                &[0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x01, 0x01, 0, 0, 0][..],
            ][kind];
            let mut data = head.to_vec();
            data.extend(tail);
            prop_assert_eq!(mpeg_headers(&data), Ok(()));
        }
    }

    #[test]
    fn the_committed_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/codec_mpeg_headers");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).expect("seeds") {
            let path = entry.expect("entry").path();
            let bytes = std::fs::read(&path).expect("seed");
            assert_eq!(mpeg_headers(&bytes), Ok(()), "{}", path.display());
            seen += 1;
        }
        assert!(seen >= 8, "{seen} seeds");
    }
}
