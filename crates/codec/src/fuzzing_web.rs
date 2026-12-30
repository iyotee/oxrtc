//! The harness of the `codec_web_video` fuzz target and its property twin:
//! every VP8, VP9 and AV1 parser of this crate on arbitrary bytes.
//!
//! Whatever the bytes: nothing panics; what a parser reports lies within the
//! input (a size, a piece, an OBU); the pieces a splitter returns add up to the
//! input (the VP9 superframe's with its index, AV1's OBUs and temporal units);
//! every parameter set built from a parsed header passes the core's
//! constructor; and a `vpcC`, an `av1C`, a superframe or a `leb128` that is
//! built reads back to the facts it was built from.

use crate::av1::{self, Av1c};
use crate::vpcc::VpcC;
use crate::webvideo::VideoError;
use crate::{vp8, vp9};

fn check(ok: bool, what: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what.to_owned()) }
}

fn vp8_frame(data: &[u8]) -> Result<(), String> {
    let Ok(frame) = vp8::parse_frame(data) else {
        return Ok(());
    };
    check(frame.header_len() + frame.tag.first_part_size as usize <= data.len(), "vp8: a partition past the frame")?;
    check(frame.tag.version <= 3, "vp8: a reserved version")?;
    if let Some(key) = frame.key {
        check(key.width > 0 && key.height > 0, "vp8: an empty picture")?;
        check(key.params().is_ok(), "vp8: a size the core refuses")?;
        let boxed = key.vpcc(frame.tag.version).payload().map_err(|e| format!("vp8: {e}"))?;
        check(VpcC::parse_payload(&boxed) == Ok(key.vpcc(frame.tag.version)), "vp8: the vpcC does not read back")?;
    }
    Ok(())
}

fn vp9_frame(data: &[u8], tracker: &mut vp9::Tracker) -> Result<(), String> {
    let Ok(header) = vp9::parse_header(data) else {
        return Ok(());
    };
    check(header.profile <= 3, "vp9: a profile above 3")?;
    check(
        !header.key_frame || header.refresh_frame_flags == 0xFF,
        "vp9: a key frame that does not refresh every slot",
    )?;
    if let Some(config) = header.config() {
        check(config.params().is_ok(), "vp9: parameters the core refuses")?;
        check(config.width >= 1 && config.height >= 1, "vp9: an empty picture")?;
        for fps in [0, 1, 30, 240] {
            let level = config.level(fps);
            check((10..=62).contains(&level), "vp9: a level out of range")?;
            match config.vpcc(fps) {
                Ok(vpcc) => {
                    let payload = vpcc.payload().map_err(|e| format!("vp9: {e}"))?;
                    check(VpcC::parse_payload(&payload) == Ok(vpcc), "vp9: the vpcC does not read back")?;
                    check(vpcc.codec_string() == config.codec_string(fps), "vp9: two codec strings")?;
                }
                Err(VideoError::Unsupported(_)) => {}
                Err(other) => return Err(format!("vp9: {other}")),
            }
        }
    }
    let _ = tracker.push_frame(data);
    Ok(())
}

fn vp9_packet(data: &[u8]) -> Result<(), String> {
    let Ok(split) = vp9::superframe::split(data) else {
        return Ok(());
    };
    let total: usize = split.frames.iter().map(|f| f.len()).sum();
    check(total + split.index_len <= data.len(), "vp9: frames and index longer than the packet")?;
    check(split.frames.len() <= vp9::superframe::MAX_FRAMES, "vp9: more frames than a marker can say")?;
    check(split.frames.iter().all(|f| !f.is_empty()), "vp9: an empty frame")?;
    if split.is_superframe() {
        check(total + split.index_len <= data.len() && split.index_len >= 3, "vp9: an index too short")?;
        let rebuilt = vp9::superframe::build(&split.frames).map_err(|e| format!("vp9: {e}"))?;
        let again = vp9::superframe::split(&rebuilt).map_err(|e| format!("vp9: {e}"))?;
        check(again.frames == split.frames, "vp9: a rebuilt superframe splits differently")?;
    } else {
        check(split.frames.len() <= 1 && total == data.len(), "vp9: a packet without an index is one frame")?;
    }
    let mut tracker = vp9::Tracker::new();
    for frame in &split.frames {
        vp9_frame(frame, &mut tracker)?;
    }
    let mut tracker = vp9::Tracker::new();
    if let Ok(packet) = tracker.push_packet(data) {
        check(packet.frames.len() == split.frames.len(), "vp9: the tracker and the splitter disagree")?;
        check(packet.shown() <= packet.frames.len(), "vp9: more pictures than frames")?;
    }
    Ok(())
}

fn av1_obus(data: &[u8]) -> Result<(), String> {
    // The core reads the profile alone from a camera's sequence header (D253).
    let _ = oxrtc_core::video_receiver::av1_profile(data);
    if let Ok(obus) = av1::parse_obus(data) {
        check(obus.len() <= av1::MAX_OBUS, "av1: more OBUs than the bound")?;
        check(
            obus.iter().map(|o| o.raw.len()).sum::<usize>() == data.len(),
            "av1: the OBUs do not add up to the input",
        )?;
        let mut at = 0;
        for obu in &obus {
            check(obu.offset == at && obu.raw.len() > usize::from(obu.extension), "av1: an OBU out of place")?;
            check(obu.payload.len() <= obu.raw.len(), "av1: a payload longer than its OBU")?;
            if obu.kind == av1::obu::SEQUENCE_HEADER
                && let Ok(header) = av1::parse_sequence_header(obu.payload)
            {
                check(
                    oxrtc_core::video_receiver::av1_profile(obu.raw) == Some(header.profile),
                    "av1: the core reads another profile",
                )?;
            }
            at += obu.raw.len();
            let sized = obu.sized();
            let again = av1::obu::read_obu(&sized, 0).map_err(|e| format!("av1: {e}"))?;
            check(
                again.has_size_field && again.payload == obu.payload && again.kind == obu.kind,
                "av1: sized OBU reads differently",
            )?;
            check(
                again.temporal_id == obu.temporal_id && again.spatial_id == obu.spatial_id,
                "av1: the extension is lost",
            )?;
        }
    }
    if let Ok(units) = av1::split_temporal_units(data) {
        check(units.iter().map(|u| u.len()).sum::<usize>() == data.len(), "av1: the units do not add up to the input")?;
        check(units.iter().all(|u| !u.is_empty()), "av1: an empty unit")?;
    }
    Ok(())
}

fn av1_unit(data: &[u8]) -> Result<(), String> {
    let Ok(info) = av1::analyze(data, None) else {
        return Ok(());
    };
    check(info.obus <= av1::MAX_OBUS && info.shown() <= info.frames.len(), "av1: counts out of bounds")?;
    if let Some((seq, obu)) = &info.sequence {
        check(seq.max_width >= 1 && seq.max_height >= 1, "av1: an empty picture")?;
        check(seq.color.bit_depth == 8 || seq.color.bit_depth == 10 || seq.color.bit_depth == 12, "av1: a bit depth")?;
        let boxed = seq.av1c(obu);
        check(Av1c::parse_payload(&boxed.payload()).ok().as_ref() == Some(&boxed), "av1: the av1C does not read back")?;
        check(seq.codec_string().starts_with("av01."), "av1: a codec string")?;
        if obu.len() <= 1024 {
            check(av1::params(obu).is_ok(), "av1: a sequence header OBU the core refuses")?;
        }
    }
    Ok(())
}

fn numbers(data: &[u8]) -> Result<(), String> {
    if let Ok((value, used)) = av1::read_leb128(data) {
        check(used <= 8 && used <= data.len(), "leb128: longer than eight bytes or than the input")?;
        let mut out = Vec::new();
        av1::write_leb128(value, &mut out);
        check(out.len() <= used && av1::read_leb128(&out) == Ok((value, out.len())), "leb128: written differently")?;
    }
    if let Ok(vpcc) = VpcC::parse_payload(data) {
        let payload = vpcc.payload().map_err(|e| format!("vpcC: {e}"))?;
        check(payload.as_slice() == data, "vpcC: the payload does not write back to itself")?;
    }
    if let Ok(av1c) = Av1c::parse_payload(data) {
        check(
            Av1c::parse_payload(&av1c.payload()).ok().as_ref() == Some(&av1c),
            "av1C: the payload does not read back",
        )?;
    }
    Ok(())
}

/// Runs every web video parser of this crate on `data`, and checks what each
/// reports. `Err` names the property that broke.
pub fn web_video(data: &[u8]) -> Result<(), String> {
    vp8_frame(data)?;
    vp9_packet(data)?;
    av1_obus(data)?;
    av1_unit(data)?;
    numbers(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn any_bytes_keep_the_parsers_in_bounds(data in proptest::collection::vec(any::<u8>(), 0..512)) {
            prop_assert_eq!(web_video(&data), Ok(()));
        }

        #[test]
        fn a_vp8_key_frame_followed_by_noise_stays_in_bounds(
            tag in any::<[u8; 3]>(),
            size in any::<[u8; 4]>(),
            tail in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let mut data = vec![tag[0] & !1, tag[1], tag[2], 0x9d, 0x01, 0x2a];
            data.extend_from_slice(&size);
            data.extend_from_slice(&tail);
            prop_assert_eq!(web_video(&data), Ok(()));
        }

        #[test]
        fn a_vp9_header_start_followed_by_noise_stays_in_bounds(
            second in any::<u8>(),
            tail in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let mut data = vec![0x80 | (second & 0x3F), 0x49, 0x83, 0x42];
            data.extend_from_slice(&tail);
            prop_assert_eq!(web_video(&data), Ok(()));
        }

        #[test]
        fn an_av1_unit_of_random_obus_stays_in_bounds(
            obus in proptest::collection::vec((0u8..16, proptest::collection::vec(any::<u8>(), 0..24)), 0..12),
        ) {
            let mut data = Vec::new();
            for (kind, payload) in &obus {
                data.push((kind << 3) | 0x02);
                av1::write_leb128(payload.len() as u32, &mut data);
                data.extend_from_slice(payload);
            }
            prop_assert_eq!(web_video(&data), Ok(()));
        }

        #[test]
        fn a_built_superframe_splits_back(
            frames in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 1..60), 1..9),
        ) {
            let slices: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
            let built = vp9::superframe::build(&slices).expect("build");
            let split = vp9::superframe::split(&built).expect("split");
            prop_assert_eq!(split.frames, slices);
            prop_assert_eq!(web_video(&built), Ok(()));
        }
    }

    #[test]
    fn the_committed_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/codec_web_video");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).expect("seeds") {
            let path = entry.expect("entry").path();
            let bytes = std::fs::read(&path).expect("seed");
            assert_eq!(web_video(&bytes), Ok(()), "{}", path.display());
            seen += 1;
        }
        assert!(seen >= 16, "{seen} seeds");
    }
}
