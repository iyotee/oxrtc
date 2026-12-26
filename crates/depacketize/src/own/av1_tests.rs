//! The AV1 depacketizer: aggregation, fragments, the unit's form, key frames,
//! gaps. The temporal units are the ones libaom wrote (`tests/data/web_video/es`).

use oxrtc_codec::av1::{self, obu};
use oxrtc_core::{Codec, CodecParams};

use super::super::testing::{CAP, feed, ivf, rtp, track};
use super::{aggregation, elements};

fn leb(value: usize) -> Vec<u8> {
    let mut out = Vec::new();
    obu::write_leb128(u32::try_from(value).unwrap(), &mut out);
    out
}

/// What an RTP sender makes of an OBU: the header without its size field.
fn bare(o: &obu::Obu<'_>) -> Vec<u8> {
    let header = 1 + usize::from(o.extension);
    let mut out = o.raw.get(..header).unwrap().to_vec();
    out[0] &= !0x02;
    out.extend_from_slice(o.payload);
    out
}

/// The packets of one temporal unit: the OBUs without the temporal delimiter
/// (and, unless `keep_sizes`, without their size fields), every element with a
/// length (`W=0`), cut at `mtu` bytes with `Z` and `Y` marking the fragments.
fn units(first_seq: u16, ts: u32, tu: &[u8], mtu: usize, keep_sizes: bool) -> Vec<Vec<u8>> {
    let elements: Vec<Vec<u8>> = obu::parse_obus(tu)
        .unwrap()
        .iter()
        .filter(|o| o.kind != obu::TEMPORAL_DELIMITER)
        .map(|o| if keep_sizes { o.raw.to_vec() } else { bare(o) })
        .collect();
    let new_sequence = obu::parse_obus(tu).unwrap().iter().any(|o| o.kind == obu::SEQUENCE_HEADER);
    let mut payloads: Vec<(bool, bool, Vec<u8>)> = Vec::new();
    let (mut z, mut body) = (false, Vec::new());
    for element in &elements {
        let mut rest = &element[..];
        loop {
            let room = mtu.saturating_sub(1 + body.len() + 4);
            if room < 2 && !body.is_empty() {
                payloads.push((z, false, std::mem::take(&mut body)));
                z = false;
                continue;
            }
            if rest.len() <= room {
                body.extend(leb(rest.len()));
                body.extend_from_slice(rest);
                break;
            }
            let (head, tail) = rest.split_at(room);
            body.extend(leb(head.len()));
            body.extend_from_slice(head);
            payloads.push((z, true, std::mem::take(&mut body)));
            z = true;
            rest = tail;
        }
    }
    payloads.push((z, false, body));
    let count = payloads.len();
    payloads
        .into_iter()
        .enumerate()
        .map(|(i, (z, y, body))| {
            let mut payload =
                vec![(u8::from(z) << 7) | (u8::from(y) << 6) | if i == 0 && new_sequence { 0x08 } else { 0 }];
            payload.extend(body);
            rtp(first_seq.wrapping_add(i as u16), ts, i + 1 == count, &payload)
        })
        .collect()
}

/// A unit as the depacketizer hands it on: the delimiter removed.
fn without_delimiter(tu: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for o in obu::parse_obus(tu).unwrap() {
        if o.kind != obu::TEMPORAL_DELIMITER {
            out.extend_from_slice(o.raw);
        }
    }
    out
}

fn clip(name: &str) -> Vec<Vec<u8>> {
    ivf(name)
}

#[test]
fn the_aggregation_header_is_read_and_its_reserved_bits_refused() {
    let h = aggregation(0b1101_1000).unwrap();
    assert_eq!((h.continues, h.continued, h.elements), (true, true, 1));
    assert_eq!(aggregation(0x30).unwrap().elements, 3);
    assert!(aggregation(0x01).is_err());
}

#[test]
fn the_elements_of_a_packet_in_every_form() {
    // W=0: every element has its length.
    assert_eq!(elements(&[1, 0xaa, 2, 0xbb, 0xcc], 0).unwrap(), [&[0xaa][..], &[0xbb, 0xcc][..]]);
    // W=1: the one element is the rest.
    assert_eq!(elements(&[0xaa, 0xbb, 0xcc], 1).unwrap(), [&[0xaa, 0xbb, 0xcc][..]]);
    // W=2: the first has its length, the last is the rest.
    assert_eq!(elements(&[1, 0xaa, 0xbb, 0xcc], 2).unwrap(), [&[0xaa][..], &[0xbb, 0xcc][..]]);
    // W=3.
    assert_eq!(elements(&[1, 0xaa, 1, 0xbb, 0xcc], 3).unwrap(), [&[0xaa][..], &[0xbb][..], &[0xcc][..]]);
    // A length that runs past the packet, and fewer elements than W says.
    assert!(elements(&[9, 0xaa], 0).is_err());
    assert!(elements(&[1, 0xaa], 2).is_err());
    assert!(elements(&[], 2).is_err());
    assert!(elements(&[], 0).unwrap().is_empty());
}

#[test]
fn a_key_unit_is_one_unit_without_its_delimiter_with_its_sequence_header() {
    let tus = clip("av1_640x360");
    let mut d = track("av1", Codec::Av1, CAP);
    let (out, failures) = feed(&mut d, &units(0, 0, &tus[0], 1000, false));
    assert_eq!(failures, 0);
    assert_eq!(out.len(), 1);
    assert_eq!(&out[0].data[..], &without_delimiter(&tus[0])[..]);
    assert!(out[0].keyframe && out[0].new_parameters);
    let info = av1::analyze(&out[0].data, None).unwrap();
    let (_, sequence) = info.sequence.unwrap();
    assert_eq!(d.params(), av1::params(&sequence).unwrap());
    assert!(matches!(d.params(), CodecParams::Av1 { .. }));
}

#[test]
fn every_unit_of_a_clip_comes_out_as_it_went_in_whatever_the_packet_size() {
    for name in ["av1_640x360", "av1_lag_640x360", "av1_1280x720"] {
        let tus = clip(name);
        for mtu in [200usize, 700, 1200, 1500] {
            for keep_sizes in [false, true] {
                let mut d = track("av1", Codec::Av1, CAP);
                let mut seq = 0u16;
                let mut all = Vec::new();
                for (i, tu) in tus.iter().enumerate() {
                    let packets = units(seq, 3000 * i as u32, tu, mtu, keep_sizes);
                    seq = seq.wrapping_add(packets.len() as u16);
                    all.extend(packets);
                }
                let (out, failures) = feed(&mut d, &all);
                assert_eq!(failures, 0, "{name} mtu {mtu}");
                assert_eq!(out.len(), tus.len(), "{name} mtu {mtu}");
                for (got, tu) in out.iter().zip(&tus) {
                    assert_eq!(&got.data[..], &without_delimiter(tu)[..], "{name} mtu {mtu}");
                }
                assert!(out[0].keyframe);
            }
        }
    }
}

#[test]
fn nothing_comes_out_before_a_key_unit() {
    let tus = clip("av1_640x360");
    let mut d = track("av1", Codec::Av1, CAP);
    let first = units(0, 0, &tus[1], 1000, false);
    let seq = u16::try_from(first.len()).unwrap();
    let (out, failures) = feed(&mut d, &first);
    assert_eq!((out.len(), failures), (0, 0));
    let (out, _) = feed(&mut d, &units(seq, 3000, &tus[0], 1000, false));
    assert_eq!(out.len(), 1);
}

#[test]
fn a_key_unit_without_its_sequence_header_gets_the_one_in_force() {
    let tus = clip("av1_640x360");
    let key = &tus[0];
    let mut stripped = Vec::new();
    for o in obu::parse_obus(key).unwrap() {
        if o.kind != obu::SEQUENCE_HEADER {
            stripped.extend_from_slice(o.raw);
        }
    }
    let mut d = track("av1", Codec::Av1, CAP);
    let (out, _) = feed(&mut d, &units(0, 0, key, 1000, false));
    let seq = u16::try_from(out.len() + 3).unwrap();
    let (again, failures) = feed(&mut d, &units(seq, 3000, &stripped, 1000, false));
    assert_eq!(failures, 0);
    assert_eq!(again.len(), 1);
    assert!(again[0].keyframe && !again[0].new_parameters);
    assert_eq!(&again[0].data[..], &without_delimiter(key)[..]);
}

#[test]
fn padding_tile_lists_and_delimiters_are_dropped() {
    let tus = clip("av1_640x360");
    let mut extended = vec![0x12, 0x00];
    extended.extend_from_slice(&[(obu::PADDING << 3) | 0x02, 0x03, 0, 0, 0]);
    for o in obu::parse_obus(&tus[0]).unwrap() {
        if o.kind != obu::TEMPORAL_DELIMITER {
            extended.extend_from_slice(o.raw);
        }
    }
    extended.extend_from_slice(&[(obu::TILE_LIST << 3) | 0x02, 0x01, 0]);
    let mut d = track("av1", Codec::Av1, CAP);
    let (out, failures) = feed(&mut d, &units(0, 0, &extended, 1000, false));
    assert_eq!(failures, 0);
    assert_eq!(&out[0].data[..], &without_delimiter(&tus[0])[..]);
}

#[test]
fn a_gap_in_a_unit_drops_it_and_the_units_up_to_the_next_key_unit() {
    let tus = clip("av1_640x360");
    let mut d = track("av1", Codec::Av1, CAP);
    let mut all = units(0, 0, &tus[0], 1000, false);
    let seq = u16::try_from(all.len()).unwrap();
    let mut lossy = units(seq, 3000, &tus[1], 150, false);
    assert!(lossy.len() > 3, "{}", tus[1].len());
    lossy.remove(1);
    let next = seq + u16::try_from(lossy.len() + 1).unwrap();
    all.extend(lossy);
    let third = units(next, 6000, &tus[2], 1000, false);
    let after = next + u16::try_from(third.len()).unwrap();
    all.extend(third);
    all.extend(units(after, 9000, &tus[0], 1000, false));
    let (out, _) = feed(&mut d, &all);
    let kinds: Vec<(i64, bool)> = out.iter().map(|f| (f.pts, f.keyframe)).collect();
    assert_eq!(kinds, [(0, true), (9000, true)]);
}

#[test]
fn a_unit_joined_in_the_middle_of_an_obu_is_skipped() {
    let tus = clip("av1_640x360");
    let mut all = units(0, 0, &tus[0], 200, false);
    all.remove(0);
    let seq = u16::try_from(all.len() + 1).unwrap();
    all.extend(units(seq, 3000, &tus[0], 200, false));
    let mut d = track("av1", Codec::Av1, CAP);
    let (out, failures) = feed(&mut d, &all);
    assert_eq!(failures, 0);
    assert_eq!(out.iter().map(|f| f.pts).collect::<Vec<_>>(), [3000]);
}

#[test]
fn units_that_are_not_av1_are_errors_and_the_next_key_unit_recovers() {
    let tus = clip("av1_640x360");
    let mut d = track("av1", Codec::Av1, CAP);
    // An element with the forbidden bit set, and one whose size field lies.
    for body in [vec![0x01, 0x80], vec![0x03, 0x0a, 0x10, 0x00, 0x00]] {
        let mut payload = vec![0x00];
        payload.extend(body);
        let (out, failures) = feed(&mut d, &[rtp(0, 0, true, &payload)]);
        assert_eq!((out.len(), failures), (0, 1), "{payload:02x?}");
    }
    let (out, failures) = feed(&mut d, &units(10, 6000, &tus[0], 1000, false));
    assert_eq!((out.len(), failures), (1, 0));
}

#[test]
fn a_unit_over_the_cap_is_refused() {
    let tus = clip("av1_640x360");
    let key = tus.iter().find(|t| t.len() > 5000).unwrap();
    let mut d = track("av1", Codec::Av1, 3000);
    let (out, failures) = feed(&mut d, &units(0, 0, key, 1000, false));
    assert_eq!(out.len(), 0);
    assert!(failures >= 1);
}

#[test]
fn a_resolution_switch_says_new_parameters() {
    let tus = clip("av1_ressw_640x360_1280x720");
    let mut d = track("av1", Codec::Av1, CAP);
    let mut seq = 0u16;
    let mut changes = 0;
    for (i, tu) in tus.iter().enumerate() {
        let packets = units(seq, 3000 * i as u32, tu, 1100, false);
        seq = seq.wrapping_add(packets.len() as u16);
        let (out, failures) = feed(&mut d, &packets);
        assert_eq!(failures, 0, "unit {i}");
        changes += out.iter().filter(|f| f.new_parameters).count();
    }
    assert!(changes >= 2, "{changes}");
}
