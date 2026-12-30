use super::*;

/// An H.264 slice NAL unit: first_mb 0 (bit 1) or not.
fn slice264(idr: bool, first: bool) -> Vec<u8> {
    vec![if idr { 0x65 } else { 0x41 }, if first { 0x88 } else { 0x44 }, 1, 2, 3]
}

fn slice265(kind: u8, first: bool) -> Vec<u8> {
    vec![kind << 1, 0x01, if first { 0x80 } else { 0x00 }, 9, 9]
}

fn run(codec: Codec, nals: &[Vec<u8>]) -> Vec<Finished> {
    let mut asm = Assembler::new(1 << 20);
    let mut done = Vec::new();
    for nal in nals {
        let class = classify(codec, nal);
        if asm.begins(class) {
            done.extend(asm.finish());
        }
        asm.push(nal, class, false);
    }
    done.extend(asm.finish());
    done
}

fn unit(finished: &Finished) -> (&[u8], bool) {
    match finished {
        Finished::Unit { data, key, .. } => (data, *key),
        Finished::Over(_) => panic!("over"),
    }
}

fn nal_types(data: &[u8]) -> Vec<u8> {
    oxrtc_core::frame::NalUnits::new(data).map(|n| n[0] & 0x1f).collect()
}

#[test]
fn h264_pictures_end_where_the_next_first_slice_begins() {
    let sps = vec![0x67, 1, 2, 3];
    let pps = vec![0x68, 4];
    let done = run(
        Codec::H264,
        &[
            sps.clone(),
            pps.clone(),
            slice264(true, true),
            slice264(true, false),
            slice264(false, true),
            slice264(false, true),
        ],
    );
    assert_eq!(done.len(), 3);
    let (first, key) = unit(&done[0]);
    assert!(key);
    assert_eq!(nal_types(first), [7, 8, 5, 5]);
    let (second, key) = unit(&done[1]);
    assert!(!key);
    assert_eq!(nal_types(second), [1]);
}

#[test]
fn an_access_unit_delimiter_begins_a_unit_and_is_not_kept() {
    let aud = vec![0x09, 0xf0];
    let done = run(Codec::H264, &[aud.clone(), slice264(true, true), aud.clone(), slice264(false, true)]);
    assert_eq!(done.len(), 2);
    assert_eq!(nal_types(unit(&done[0]).0), [5]);
    assert_eq!(nal_types(unit(&done[1]).0), [1]);
}

#[test]
fn a_sei_or_parameter_set_after_the_slices_begins_the_next_unit() {
    let sei = vec![0x06, 5, 1, 0xaa, 0x80];
    let done = run(
        Codec::H264,
        &[slice264(true, true), sei.clone(), slice264(false, true), vec![0x68, 9], slice264(false, true)],
    );
    assert_eq!(done.len(), 3);
    assert_eq!(nal_types(unit(&done[1]).0), [6, 1]);
    assert_eq!(nal_types(unit(&done[2]).0), [8, 1]);
}

#[test]
fn what_a_decoder_ignores_is_not_kept_but_still_marks_a_boundary() {
    let prefix = vec![0x0e, 0x00, 0x00];
    let filler = vec![0x0c, 0xff, 0xff];
    let ext = vec![0x14, 0x80, 0x00];
    let done = run(
        Codec::H264,
        &[slice264(true, true), prefix.clone(), slice264(false, true), filler, ext, vec![0x0a], vec![0x0b]],
    );
    assert_eq!(done.len(), 2);
    assert_eq!(nal_types(unit(&done[1]).0), [1]);
}

#[test]
fn a_forbidden_bit_is_dropped_and_a_missing_byte_reads_as_zero() {
    let done = run(Codec::H264, &[vec![0xe5, 0x88], slice264(true, true)]);
    assert_eq!(done.len(), 1);
    assert_eq!(nal_types(unit(&done[0]).0), [5]);
    // The first bytes of a unit tell what the whole one tells, with zeros after it.
    for nal in [vec![0x0e], vec![0x65], vec![0x65, 0x88], vec![0x26, 0x01], vec![0x46], vec![0x06, 0x05]] {
        for codec in [Codec::H264, Codec::H265] {
            let padded = [nal.clone(), vec![0, 0]].concat();
            let (a, b) = (classify(codec, &nal), classify(codec, &padded[..3.min(padded.len())]));
            let strip = |c: Class| match c {
                Class::Sei { boundary, .. } => Class::Sei { boundary, recovery: false },
                other => other,
            };
            assert_eq!(strip(a), strip(b), "{nal:02x?} as {codec:?}");
        }
    }
}

#[test]
fn a_recovery_point_makes_a_keyframe_of_a_stream_with_no_idr() {
    // SEI: payload type 6 (recovery point), size 3.
    let sei = vec![0x06, 6, 3, 0x80, 0x00, 0x00, 0x80];
    let other = vec![0x06, 5, 1, 0xaa, 0x80];
    let done = run(Codec::H264, &[sei, slice264(false, true), other, slice264(false, true)]);
    assert!(unit(&done[0]).1);
    assert!(!unit(&done[1]).1);
}

#[test]
fn recovery_point_is_found_after_other_messages_and_long_sizes() {
    // user data unregistered of 300 bytes (size 0xff + 0x2d), then the recovery point.
    let mut payload = vec![0x06, 5, 0xff, 0x2d];
    payload.extend(std::iter::repeat_n(7u8, 300));
    payload.extend([6, 1, 0x80, 0x80]);
    assert_eq!(classify(Codec::H264, &payload), Class::Sei { boundary: true, recovery: true });
    assert_eq!(classify(Codec::H264, &[0x06, 5, 0xff]), Class::Sei { boundary: true, recovery: false });
}

#[test]
fn h265_irap_pictures_are_keyframes_and_only_the_base_layer_is_read() {
    let vps = vec![0x40, 0x01, 1];
    let sps = vec![0x42, 0x01, 1];
    let pps = vec![0x44, 0x01, 1];
    let done = run(
        Codec::H265,
        &[
            vps,
            sps,
            pps,
            slice265(19, true),
            slice265(19, false),
            slice265(1, true),
            slice265(21, true),
            slice265(0, true),
        ],
    );
    assert_eq!(done.len(), 4);
    assert!(unit(&done[0]).1);
    assert!(!unit(&done[1]).1);
    assert!(unit(&done[2]).1, "CRA");
    assert!(!unit(&done[3]).1);
    // The same slice on layer 1 is not a picture of the base layer.
    let layered = vec![0x03, 0x09, 0x80, 1];
    assert_eq!(classify(Codec::H265, &layered), Class::Skip { boundary: false });
    // The delimiter (35) and suffix SEI (40).
    assert_eq!(classify(Codec::H265, &[35 << 1, 0x01, 0x50]), Class::Aud);
    assert_eq!(classify(Codec::H265, &[40 << 1, 0x01, 0x80]), Class::Sei { boundary: false, recovery: false });
    assert_eq!(classify(Codec::H265, &[36 << 1, 0x01, 0x80]), Class::Skip { boundary: false });
}

#[test]
fn an_access_unit_over_a_bound_is_dropped_whole_and_the_next_is_whole() {
    let mut asm = Assembler::new(100);
    let mut big = vec![0x65, 0x88];
    big.extend([0u8; 150]);
    let class = classify(Codec::H264, &big);
    asm.push(&big, class, false);
    assert_eq!(asm.held(), 0);
    let small = slice264(false, true);
    let class = classify(Codec::H264, &small);
    assert!(asm.begins(class));
    assert!(matches!(asm.finish(), Some(Finished::Over(_))));
    asm.push(&small, class, false);
    assert!(matches!(asm.finish(), Some(Finished::Unit { .. })));
}

#[test]
fn more_than_the_most_units_is_too_many() {
    let mut asm = Assembler::new(1 << 24);
    let sei = vec![0x06, 5, 1, 0xaa, 0x80];
    let class = classify(Codec::H264, &slice264(true, true));
    asm.push(&slice264(true, true), class, false);
    for _ in 0..MAX_NALS {
        asm.push(&sei, classify(Codec::H264, &sei), false);
    }
    assert!(matches!(asm.finish(), Some(Finished::Over(_))));
}

#[test]
fn a_poisoned_unit_is_dropped_at_its_end() {
    let mut asm = Assembler::new(1 << 20);
    asm.poison();
    assert!(matches!(asm.finish(), Some(Finished::Over(_))));
    assert!(asm.finish().is_none());
}

#[test]
fn emulation_prevention_bytes_do_not_hide_a_recovery_point() {
    // A message of four bytes, `00 00 00 11`, written `00 00 03 00 11` on the
    // wire, then the recovery point: sizes count the bytes of the payload, not
    // of the escaped NAL unit.
    let sei = [0x06, 0x05, 0x04, 0x00, 0x00, 0x03, 0x00, 0x11, 0x06, 0x01, 0xC4, 0x80];
    assert_eq!(classify(Codec::H264, &sei), Class::Sei { boundary: true, recovery: true });
}
