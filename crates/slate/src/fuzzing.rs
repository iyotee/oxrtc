//! The harness of the `slate_text` fuzz target and its stable property tests.

use std::time::{Duration, UNIX_EPOCH};

use oxrtc_core::bits::{BitReader, rbsp};

use crate::canvas::{Canvas, MAX_LINES, Rgb, layout};
use crate::h264::picture::{encode_idr, encode_skip};
use crate::h264::{Params, SpsInfo};
use crate::template::{MAX_TEXT, Values, expand};

/// A template and a stream name, any bytes, through the expansion, the layout
/// and the raster: the text is at most 256 bytes of printable characters and
/// at most 4 lines, and nothing is drawn outside the visible picture.
///
/// The input is `[width, height, offset, name length, name..., template...]`.
pub fn slate_text(data: &[u8]) -> Result<(), String> {
    let (head, rest) = data.split_at_checked(4).unwrap_or((&[0, 0, 0, 0], &[]));
    let (width, height) =
        (16 + usize::from(*head.first().unwrap_or(&0)) * 3, 16 + usize::from(*head.get(1).unwrap_or(&0)) * 2);
    let offset = i32::from(*head.get(2).unwrap_or(&0)) * 8 - 600;
    let name_len = usize::from(*head.get(3).unwrap_or(&0)).min(rest.len());
    let (name, template) = rest.split_at(name_len);
    let name = String::from_utf8_lossy(name);
    let template = String::from_utf8_lossy(template);
    let values = Values {
        name: &name,
        cause: "away",
        since: UNIX_EPOCH + Duration::from_secs(u64::from(u32::MAX) / 2),
        now: UNIX_EPOCH
            + Duration::from_secs(u64::from(u32::MAX) / 2 + u64::from(u32::from(*head.get(3).unwrap_or(&0)) * 977)),
        utc_offset_minutes: offset,
    };
    let text = expand(&template, &values);
    if text.len() > MAX_TEXT {
        return Err(format!("{} bytes of text", text.len()));
    }
    if let Some(c) = text.chars().find(|c| c.is_control() && *c != '\n') {
        return Err(format!("control character {c:?} in the text"));
    }
    let laid = layout(&text, width, height);
    if laid.lines.len() > MAX_LINES || laid.lines.is_empty() || !(1..=16).contains(&laid.scale) {
        return Err(format!("{} lines at scale {}", laid.lines.len(), laid.scale));
    }
    let mut canvas = Canvas::new(width, height, Rgb::BACKGROUND).map_err(|e| e.to_string())?;
    let background = canvas.background();
    canvas.draw_layout(&laid, Rgb::TEXT);
    let (stride, coded_height) = (canvas.coded_width(), canvas.coded_height());
    for y in 0..coded_height {
        for x in 0..stride {
            if (x >= width || y >= height) && canvas.luma().get(y * stride + x) != Some(&background.y) {
                return Err(format!("pixel {x},{y} drawn outside the {width}x{height} picture"));
            }
        }
    }
    Ok(())
}

/// Largest picture, in macroblocks, the harness draws an IDR picture of
/// (bigger ones are still written as parameter sets and a skipped picture).
const IDR_MACROBLOCKS: u64 = 1200;

/// A camera's SPS, any bytes after the NAL header (`0x67` is put before them),
/// through the reader and the writer: it is read or refused, never a panic;
/// the slate made after it is within the picture bounds, writes an SPS that
/// reads back to the profile, level and size the slate announces, a PPS for it,
/// and a skipped picture whose slice header reads back (`mb_skip_run` is every
/// macroblock); where the picture is small, an IDR picture too, with its own
/// header.
pub fn slate_h264_sps(data: &[u8]) -> Result<(), String> {
    let mut nal = vec![0x67];
    nal.extend_from_slice(data.get(..data.len().min(512)).unwrap_or_default());
    let read = SpsInfo::parse(&nal);
    let usable = read.as_ref().is_ok_and(SpsInfo::usable);
    let params = Params::after_camera(Some(&nal), (320, 240));
    if !(16..=8192).contains(&params.width) || !(16..=4320).contains(&params.height) {
        return Err(format!("a slate of {}x{}", params.width, params.height));
    }
    if let (true, Ok(info)) = (usable, &read) {
        if (params.width, params.height, params.profile) != (info.width, info.height, info.profile) {
            return Err(format!(
                "a usable SPS of {}x{} became {}x{}",
                info.width, info.height, params.width, params.height
            ));
        }
        if info.profile >= 100 && params.constraints & 0x10 != 0 {
            return Err("an intra-only constraint on a stream with P pictures".to_owned());
        }
    }
    let ours = SpsInfo::parse(&params.sps_nal()).map_err(|e| format!("the slate's own SPS: {e}"))?;
    let expected = (params.profile, params.level, params.width, params.height, params.sps_id);
    if (ours.profile, ours.level, ours.width, ours.height, ours.id) != expected || !ours.usable() {
        return Err(format!("the slate's SPS reads back as {ours:?}, not {expected:?}"));
    }
    let pps = params.pps_nal();
    if pps.first() != Some(&0x68) {
        return Err("the PPS has no header".to_owned());
    }
    let frame_num = u32::from(data.first().copied().unwrap_or(0));
    slice_header(&encode_skip(&params, frame_num), 1, &params, frame_num)?;
    if u64::from(params.width_mbs) * u64::from(params.height_mbs) <= IDR_MACROBLOCKS {
        let width = usize::try_from(params.width).map_err(|e| e.to_string())?;
        let height = usize::try_from(params.height).map_err(|e| e.to_string())?;
        let mut canvas = Canvas::new(width, height, Rgb::BACKGROUND).map_err(|e| e.to_string())?;
        canvas.draw_text("OFFLINE", Rgb::TEXT);
        let idr = encode_idr(&params, &canvas, 3, usize::MAX).ok_or("no IDR picture")?;
        slice_header(&idr, 5, &params, 0)?;
    }
    Ok(())
}

/// Reads the first fields of a slice NAL unit back and checks them.
fn slice_header(nal: &[u8], nal_type: u8, params: &Params, frame_num: u32) -> Result<(), String> {
    if nal.first().map(|b| b & 0x1f) != Some(nal_type) {
        return Err(format!("a NAL unit of type {:?}, not {nal_type}", nal.first()));
    }
    let data = rbsp(nal.get(1..).unwrap_or_default());
    let mut r = BitReader::new(&data);
    let bad = |_| "a slice header that does not read".to_owned();
    let (first_mb, slice_type, pps) = (r.ue().map_err(bad)?, r.ue().map_err(bad)?, r.ue().map_err(bad)?);
    let number = r.bits(8).map_err(bad)?;
    if first_mb != 0 || pps != u32::from(params.pps_id) || number != u64::from(frame_num % 256) {
        return Err(format!("slice header {first_mb} {slice_type} {pps} {number}"));
    }
    if nal_type == 1 {
        r.skip(3).map_err(bad)?;
        r.se().map_err(bad)?;
        r.ue().map_err(bad)?;
        let run = r.ue().map_err(bad)?;
        if slice_type != 0 || u64::from(run) != u64::from(params.width_mbs) * u64::from(params.height_mbs) {
            return Err(format!("a skipped picture of type {slice_type} skipping {run}"));
        }
    } else if slice_type != 7 || r.ue().map_err(bad)? != 3 {
        return Err(format!("an IDR picture of type {slice_type}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn cases() -> u32 {
        std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn any_bytes_keep_the_text_and_the_picture_bounded(data in prop::collection::vec(any::<u8>(), 0..1500)) {
            prop_assert_eq!(slate_text(&data), Ok(()));
        }

        #[test]
        fn a_template_of_placeholders_and_words_does_too(
            sizes in (any::<u8>(), any::<u8>(), any::<u8>()),
            name in "[ -~é\n\u{1b}]{0,60}",
            template in "(%name|%since|%elapsed|%time|%cause|%%|%|[ a-zA-Zéü\n]){0,200}",
        ) {
            let mut data = vec![sizes.0, sizes.1, sizes.2, u8::try_from(name.len()).unwrap_or(255)];
            data.extend(name.bytes());
            data.extend(template.bytes());
            prop_assert_eq!(slate_text(&data), Ok(()));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn any_sps_bytes_are_read_or_refused_and_the_slate_after_them_is_sound(
            data in prop::collection::vec(any::<u8>(), 0..80),
        ) {
            prop_assert_eq!(slate_h264_sps(&data), Ok(()));
        }

        #[test]
        fn a_usable_sps_with_its_size_fields_changed_makes_a_slate_of_that_size(
            width_mbs in 0u32..600, height_mbs in 0u32..300, profile in prop::sample::select(vec![66u8, 77, 100]),
            level in 10u8..62, crop in 0u32..8,
        ) {
            let mut w = crate::h264::bitwriter::BitWriter::new();
            w.bits(u32::from(profile), 8);
            w.bits(0, 8);
            w.bits(u32::from(level), 8);
            w.ue(0);
            if profile == 100 { w.ue(1); w.ue(0); w.ue(0); w.bit(false); w.bit(false); }
            w.ue(0); w.ue(0); w.ue(0); w.ue(2); w.bit(false);
            w.ue(width_mbs); w.ue(height_mbs); w.bit(true); w.bit(true);
            w.bit(crop > 0);
            if crop > 0 { w.ue(0); w.ue(crop); w.ue(0); w.ue(crop); }
            let bytes = w.finish();
            prop_assert_eq!(slate_h264_sps(&bytes), Ok(()));
        }
    }

    #[test]
    fn the_committed_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/slate_text");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(slate_text(&bytes), Ok(()));
            seen += 1;
        }
        assert!(seen >= 4, "{seen} seeds");
    }

    #[test]
    fn the_committed_sps_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/slate_h264_sps");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(slate_h264_sps(&bytes), Ok(()));
            seen += 1;
        }
        assert!(seen >= 8, "{seen} seeds");
    }
}
