use super::*;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

/// x264 (FFmpeg 8.0.1, libx264 165): `testsrc2=size=320x240:rate=25`, High profile.
const X264_25: &str = "6764000dacb20283f60220000003002000000641e28549";
/// The same with `-flags +ilme+ildct`: MBAFF, so not frame-only.
const X264_MBAFF: &str = "67640015ace405043f2e0220000003002000000643e28549";
/// x265 at 30000/1001: the SPS NAL unit with its two header bytes.
const X265_2997: &str = "42010101600000030090000003000003003ca00a080f165959a4932bc05a02000007d20000ea6010";

#[test]
fn x264_says_25_pictures_a_second_in_its_vui() {
    let info = h264_sps(&hex(X264_25)).unwrap();
    assert_eq!(info.rate, Some(Rate { num: 25, den: 1 }));
    assert!(info.frame_mbs_only);
    assert!(info.frame_num_bits >= 4);
}

#[test]
fn an_interlaced_sps_is_told_from_a_progressive_one() {
    let info = h264_sps(&hex(X264_MBAFF)).unwrap();
    assert!(!info.frame_mbs_only);
    assert_eq!(info.rate, Some(Rate { num: 25, den: 1 }));
}

#[test]
fn x265_says_30000_over_1001() {
    let info = h265_sps(&hex(X265_2997)).unwrap();
    assert_eq!(info.rate, Some(Rate { num: 30000, den: 1001 }));
}

#[test]
fn a_nal_that_is_not_an_sps_or_is_cut_short_says_nothing() {
    let sps = hex(X264_25);
    assert_eq!(h264_sps(&[0x68, 0xeb, 0xc3]), None);
    for cut in 0..sps.len() {
        // Cut anywhere: the walk ends early or reaches no timing, never panics.
        if let Some(info) = h264_sps(&sps[..cut]) {
            assert!(info.rate.is_none() || cut >= 20, "a rate from {cut} bytes");
        }
    }
    let hevc = hex(X265_2997);
    for cut in 0..hevc.len() {
        let _ = h265_sps(&hevc[..cut]);
    }
    assert_eq!(h265_sps(&[0x40, 0x01, 0x0c]), None);
}

#[test]
fn a_rate_is_believed_only_between_a_tenth_and_a_thousand_pictures_a_second() {
    assert_eq!(Rate::new(60000, 2002), Some(Rate { num: 30000, den: 1001 }));
    assert_eq!(Rate::new(0, 1), None);
    assert_eq!(Rate::new(1, 0), None);
    assert_eq!(Rate::new(1, 11), None);
    assert_eq!(Rate::new(1, 10), Some(Rate { num: 1, den: 10 }));
    assert_eq!(Rate::new(1000, 1), Some(Rate { num: 1000, den: 1 }));
    assert_eq!(Rate::new(1001, 1), None);
    assert_eq!(Rate::new(u64::MAX, 1), None);
}

#[test]
fn ticks_are_counted_from_the_start_and_never_drift() {
    let ntsc = Rate { num: 30000, den: 1001 };
    assert_eq!(ntsc.ticks(0, 90_000), 0);
    assert_eq!(ntsc.ticks(1, 90_000), 3003);
    // A step rounded once (3003 ticks) and added is the same here, and over an
    // hour is not: the count gives the time of picture 107892, to the tick.
    assert_eq!(ntsc.ticks(30_000, 90_000), 90_000 * 1001);
    let pal = Rate { num: 25, den: 1 };
    assert_eq!(pal.ticks(25, 90_000), 90_000);
    assert_eq!(Rate { num: 7, den: 1 }.ticks(7, 90_000), 90_000);
    assert_eq!(Rate { num: 7, den: 1 }.ticks(1, 90_000), 12_857);
}

#[test]
fn a_slice_head_reads_first_mb_and_the_field_flags() {
    // first_mb_in_slice 0, slice_type 7, pps 0, frame_num 4 bits, then a field flag.
    let progressive = SpsInfo { frame_mbs_only: true, frame_num_bits: 4, ..SpsInfo::default() };
    let interlaced = SpsInfo { frame_mbs_only: false, frame_num_bits: 4, ..SpsInfo::default() };
    // bits: 1 (mb 0) 0001000 (type 7) 1 (pps 0) 0001 (frame_num 1) 1 (field) 1 (bottom)
    let nal = [0x65, 0x88, 0x8f];
    let head = h264_slice_head(&nal, &progressive).unwrap();
    assert_eq!(head.first_mb, 0);
    assert_eq!(head.field, None);
    let head = h264_slice_head(&nal, &interlaced).unwrap();
    assert_eq!(head.field, Some(true));
}
