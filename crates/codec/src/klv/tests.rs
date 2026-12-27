use super::*;

fn uas_key() -> Vec<u8> {
    vec![0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00]
}

/// A local set with a timestamp item and a checksum item.
fn uas_packet(good: bool) -> Vec<u8> {
    let mut value = vec![0x02, 0x08, 0, 1, 2, 3, 4, 5, 6, 7];
    value.extend_from_slice(&[0x01, 0x02]);
    let mut out = uas_key();
    out.push(u8::try_from(value.len() + 2).unwrap_or(0));
    out.extend(value);
    let crc = running_sum(&out);
    out.extend((if good { crc } else { crc ^ 1 }).to_be_bytes());
    out
}

#[test]
fn reads_short_and_long_lengths() {
    let mut short = uas_key();
    short.extend([3, 1, 2, 3, 9]);
    let p = parse_packet(&short).expect("packet");
    assert_eq!((p.value, p.raw.len()), (&[1u8, 2, 3][..], 20));
    let mut long = uas_key();
    long.extend([0x82, 0x01, 0x00]);
    long.extend(vec![7u8; 256]);
    assert_eq!(parse_packet(&long).map(|p| p.value.len()), Ok(256));
    let mut four = uas_key();
    four.extend([0x84, 0, 0, 0, 1, 5]);
    assert_eq!(parse_packet(&four).map(|p| p.value.len()), Ok(1));
}

#[test]
fn refuses_what_it_does_not_take() {
    let with = |tail: &[u8]| [&uas_key()[..], tail].concat();
    assert_eq!(parse_packet(&with(&[0x80])), Err(KlvError::BadLength), "indefinite");
    assert_eq!(parse_packet(&with(&[0x85, 0, 0, 0, 0, 1])), Err(KlvError::BadLength), "five length bytes");
    assert_eq!(parse_packet(&with(&[0x83, 0x01, 0x00, 0x01])), Err(KlvError::TooLong));
    assert_eq!(parse_packet(&with(&[5, 1, 2])), Err(KlvError::Truncated));
    assert_eq!(parse_packet(&[0x07; 20]), Err(KlvError::BadKey));
    assert_eq!(parse_packet(&uas_key()[..10]), Err(KlvError::Truncated));
    assert_eq!(parse_packet(&[]), Err(KlvError::Truncated));
}

#[test]
fn counts_checksums_and_skips_noise() {
    let mut data = uas_packet(true);
    data.extend([0xAA; 5]); // noise
    data.extend(uas_packet(false));
    data.extend(uas_packet(true));
    let cut = uas_packet(true);
    data.extend(cut.get(..30).unwrap_or(&[])); // a cut last packet
    let scan = scan(&data);
    assert_eq!(scan.packets.len(), 3);
    assert_eq!(scan.counters, Counters { packets: 3, bad_key: 1, bad_length: 0, checksum_ok: 2, checksum_bad: 1 });
    assert_eq!(scan.consumed, data.len() - 30);
    assert_eq!(scan.packets[0].name(), Some("UAS Datalink Local Set (MISB ST 0601)"));
}

#[test]
fn is_total() {
    let data = uas_packet(true);
    for cut in 0..=data.len() {
        let _ = scan(data.get(..cut).unwrap_or(&[]));
    }
    let noise = [0x06u8, 0x0E, 0x2B, 0x34].repeat(2000);
    let found = scan(&noise);
    assert!(found.packets.len() <= MAX_PACKETS);
}
