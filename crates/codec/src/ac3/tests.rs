use super::*;

#[test]
fn every_frame_size_matches_its_bit_rate() {
    for fscod in 0..3u8 {
        for frmsizecod in 0..38u8 {
            let frame = Ac3Frame { fscod, frmsizecod, bsid: 8, bsmod: 0, acmod: 2, lfeon: false };
            let rate = u64::from(frame.sample_rate());
            let bits = frame.frame_len() as u64 * 8 * rate / u64::from(AC3_SAMPLES);
            let want = u64::from(frame.bit_rate());
            // The 44.1 kHz sizes round up by a word, and the padded ones by one more.
            assert!(bits.abs_diff(want) * 100 <= want * 2, "fscod {fscod} code {frmsizecod}: {bits} vs {want}");
        }
    }
}

/// A syncframe header: 5.1 at 48 kHz, 384 kbit/s.
fn header_51() -> Vec<u8> {
    // crc1 = 0, fscod 0, frmsizecod 28, bsid 8, bsmod 0, acmod 7 (cmixlev, surmixlev), lfeon 1.
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |v: u32, n: u32| bits.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
    put(0, 2);
    put(28, 6);
    put(8, 5);
    put(0, 3);
    put(7, 3);
    put(0, 2);
    put(0, 2);
    put(1, 1);
    let mut out = vec![0x0B, 0x77, 0, 0];
    out.extend(bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (u8::from(*b) << (7 - i)))));
    out.resize(1536, 0);
    out
}

#[test]
fn reads_an_ac3_frame_and_builds_its_dac3() {
    let data = header_51();
    let frame = parse_ac3(&data).expect("frame");
    assert_eq!(
        (frame.sample_rate(), frame.frame_len(), frame.bit_rate(), frame.channels()),
        (48_000, 1536, 384_000, 6)
    );
    let params = frame.params().expect("params");
    // fscod 00, bsid 01000, bsmod 000, acmod 111, lfeon 1, bit_rate_code 01110, 5 reserved bits.
    assert_eq!(dac3(&params), Some([0b0001_0000, 0b0011_1101, 0b1100_0000]));
    assert_eq!(parse(&data), Some(Syncframe::Ac3(frame)));
    assert_eq!(split(&[&[9u8, 9][..], &data[..], &data[..]].concat()).len(), 2);
    assert_eq!(dac3(&CodecParams::None), None);
}

#[test]
fn refuses_what_is_not_a_frame() {
    let mut data = header_51();
    for (at, byte) in [(0usize, 0x0Cu8), (4, 0xC0), (4, 0x26)] {
        let saved = data[at];
        data[at] = byte;
        assert!(parse_ac3(&data).is_none(), "{at} {byte:#x}");
        data[at] = saved;
    }
    for cut in 0..7 {
        assert!(parse_ac3(&data[..cut]).is_none());
    }
    assert!(!crc_ok(&data), "a zeroed frame with a header has no valid CRC");
}

/// An E-AC-3 independent substream header: 48 kHz, 6 blocks, 5.1, 1792 bytes.
fn eac3_header(strmtyp: u32, substream: u32, chanmap: Option<u32>) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |v: u32, n: u32| bits.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
    put(strmtyp, 2);
    put(substream, 3);
    put(895, 11);
    put(0, 2); // fscod 48 kHz
    put(3, 2); // six blocks
    put(7, 3);
    put(1, 1);
    put(16, 5);
    put(27, 5); // dialnorm
    put(0, 1); // compre
    if let Some(map) = chanmap {
        put(1, 1);
        put(map, 16);
    } else if strmtyp == 1 {
        put(0, 1);
    }
    put(0, 1); // mixmdate
    put(1, 1); // infomdate
    put(2, 3); // bsmod
    let mut out = vec![0x0B, 0x77];
    out.extend(bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (u8::from(*b) << (7 - i)))));
    out.resize(1792, 0);
    out
}

#[test]
fn reads_eac3_frames_and_builds_dec3() {
    let independent = parse_eac3(&eac3_header(0, 0, None)).expect("frame");
    assert_eq!((independent.frame_len, independent.sample_rate, independent.blocks), (1792, 48_000, 6));
    assert_eq!((independent.acmod, independent.lfeon, independent.bsid, independent.bsmod), (7, true, 16, Some(2)));
    assert_eq!((independent.samples(), independent.channels()), (1536, 6));
    // 1792 bytes in 32 ms is 448 kbit/s.
    let one = dec3(&[independent]).expect("dec3");
    assert_eq!(one.len(), 5);
    assert_eq!(u16::from_be_bytes([one[0], one[1]]) >> 3, 448);
    assert_eq!(one[1] & 7, 0, "one substream");
    assert!(CodecParams::eac3(one).is_ok());
    // A dependent substream adds a byte and its channel locations.
    let dependent = parse_eac3(&eac3_header(1, 0, Some(0x0400))).expect("dependent");
    assert_eq!((dependent.stream_type, dependent.chanmap), (1, Some(0x0400)));
    let two = dec3(&[independent, dependent]).expect("dec3");
    assert_eq!(two.len(), 6);
    assert!(CodecParams::eac3(two).is_ok());
    assert!(dec3(&[dependent]).is_none() && dec3(&[]).is_none());
    assert_eq!(parse(&eac3_header(0, 0, None)), Some(Syncframe::Eac3(independent)));
    assert!(parse_eac3(&eac3_header(3, 0, None)).is_none(), "a reserved stream type");
}
