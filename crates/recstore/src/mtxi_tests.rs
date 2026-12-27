use proptest::prelude::*;

use super::*;

fn sample() -> Mtxi {
    Mtxi { stream_id: [0xAB; 16], segment_number: 2, dts_ns: 8_000_000_000, wall_ns: 1_796_000_000_123_456_000 }
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(body.len() + 8).unwrap().to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

#[test]
fn the_box_byte_for_byte() {
    let mut want = vec![0, 0, 0, 52, b'm', b't', b'x', b'i', 0, 0, 0, 0];
    want.extend([0xAB; 16]);
    want.extend([0, 0, 0, 0, 0, 0, 0, 2]);
    want.extend(8_000_000_000_i64.to_be_bytes());
    want.extend(1_796_000_000_123_456_000_i64.to_be_bytes());
    assert_eq!(sample().to_box().to_vec(), want);
    assert_eq!(Mtxi::parse(&want), Some(sample()));
}

#[test]
fn another_box_size_or_version_is_refused() {
    let good = sample().to_box();
    for (at, value) in [(3usize, 51u8), (4, b'x'), (8, 1), (11, 1)] {
        let mut bad = good;
        bad[at] = value;
        assert_eq!(Mtxi::parse(&bad), None, "byte {at}");
    }
    assert_eq!(Mtxi::parse(&good[..51]), None);
    assert_eq!(Mtxi::parse(&[good.as_slice(), &[0]].concat()), None);
}

#[test]
fn found_in_moov_udta_after_other_boxes() {
    let udta = boxed(b"udta", &[boxed(b"free", &[1, 2, 3]), sample().to_box().to_vec()].concat());
    let moov = boxed(b"moov", &[boxed(b"mvhd", &[0; 100]), udta].concat());
    let file = [boxed(b"ftyp", b"mp42"), moov.clone(), boxed(b"moof", &[0; 9])].concat();
    assert_eq!(Mtxi::find(&file), Some(sample()));
    // A box with a 64-bit size on the way.
    let mut large = 1u32.to_be_bytes().to_vec();
    large.extend_from_slice(b"free");
    large.extend(20u64.to_be_bytes());
    large.extend([0; 4]);
    assert_eq!(Mtxi::find(&[large, moov].concat()), Some(sample()));
    // None: another program's file, an udta without it, a cut file.
    assert_eq!(Mtxi::find(&boxed(b"moov", &boxed(b"mvhd", &[0; 100]))), None);
    assert_eq!(Mtxi::find(&boxed(b"moov", &boxed(b"udta", &[]))), None);
    assert_eq!(Mtxi::find(&file[..40]), None);
}

#[test]
fn malformed_sizes_end_the_search() {
    for size in [2u32, 7, u32::MAX] {
        let mut file = size.to_be_bytes().to_vec();
        file.extend_from_slice(b"moov");
        file.extend([0; 64]);
        assert_eq!(Mtxi::find(&file), None, "size {size}");
    }
    // More empty boxes than are looked at, before a moov that is there.
    let udta = boxed(b"udta", &sample().to_box());
    let mut file = boxed(b"free", &[]).repeat(MAX_BOXES);
    file.extend(boxed(b"moov", &udta));
    assert_eq!(Mtxi::find(&file), None);
    assert_eq!(Mtxi::find(file.get(8..).unwrap()), Some(sample()));
}

proptest! {
    #[test]
    fn what_is_written_is_read(stream_id in any::<[u8; 16]>(), segment_number in any::<u64>(),
        dts_ns in any::<i64>(), wall_ns in any::<i64>()) {
        let mtxi = Mtxi { stream_id, segment_number, dts_ns, wall_ns };
        prop_assert_eq!(Mtxi::parse(&mtxi.to_box()), Some(mtxi));
    }
}
