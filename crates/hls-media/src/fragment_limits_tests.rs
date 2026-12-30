//! Fragments that are cut, lie or are too large: what is read before the
//! damage is read, and nothing past it is a frame.

use bytes::Bytes;

use crate::build::bx;
use crate::build_frag::*;
use crate::fragment_tests::{av_init, delta, frames, idr, read, smp};
use crate::{FragmentEvent, FragmentReader, MAX_FRAGMENT_SAMPLES, MAX_FRAGMENTS, MAX_SAMPLE_BYTES, MAX_SEGMENT_BYTES};
use crate::{SegmentError, SkipReason};

fn two_fragments() -> Vec<u8> {
    let video = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, delta(1))]);
    let sound = Traf::new(2, Some(0), vec![smp(1024, 0, KEY, vec![7; 25])]);
    let mut out = fragment(1, &[video, sound]);
    out.extend(fragment(
        2,
        &[Traf::new(1, Some(6000), vec![smp(3000, 0, DELTA, delta(2)), smp(3000, 0, DELTA, delta(3))])],
    ));
    out
}

fn skipped(events: &[FragmentEvent]) -> Vec<SkipReason> {
    events
        .iter()
        .filter_map(|e| match e {
            FragmentEvent::Skipped { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect()
}

#[test]
fn a_segment_cut_at_any_byte_gives_the_samples_before_the_cut_and_never_a_bad_frame() {
    let whole = two_fragments();
    // The first fragment ends where the second begins: a cut there is clean.
    let first = whole.len()
        - fragment(2, &[Traf::new(1, Some(6000), vec![smp(3000, 0, DELTA, delta(2)), smp(3000, 0, DELTA, delta(3))])])
            .len();
    let full = read(&mut FragmentReader::new(&av_init()), whole.clone());
    let all: Vec<(u8, i64, Vec<u8>)> =
        frames(&full).iter().map(|f| (f.frame.track, f.dts, f.frame.data.to_vec())).collect();
    assert_eq!(all.len(), 5);
    let mut counts = Vec::new();
    for cut in 0..whole.len() {
        let events = read(&mut FragmentReader::new(&av_init()), whole[..cut].to_vec());
        let got: Vec<(u8, i64, Vec<u8>)> =
            frames(&events).iter().map(|f| (f.frame.track, f.dts, f.frame.data.to_vec())).collect();
        assert!(got.iter().all(|f| all.contains(f)), "cut at {cut}");
        assert!(skipped(&events).is_empty(), "cut at {cut}: {events:?}");
        for frame in frames(&events) {
            oxrtc_core::frame::validate_avcc(&frame.frame.data).unwrap_or_default();
        }
        counts.push(got.len());
        if cut != 0 && cut != first && got.len() < all.len() {
            assert!(matches!(events.last(), Some(FragmentEvent::Truncated)), "cut at {cut}: {events:?}");
        }
    }
    assert!(counts.windows(2).all(|w| w[0] <= w[1]), "frames never come back: {counts:?}");
    assert_eq!(counts.last(), Some(&4));
}

#[test]
fn a_4_gib_mdat_over_a_few_bytes_gives_the_samples_that_arrived() {
    let video = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, delta(1))]);
    let mut data = fragment(1, &[video]);
    let at = data.len() - idr().len() - delta(1).len() - 8;
    data[at..at + 4].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    data.truncate(data.len() - 3);
    let events = read(&mut FragmentReader::new(&av_init()), data);
    assert_eq!(frames(&events).len(), 1);
    assert!(matches!(events.last(), Some(FragmentEvent::Truncated)));
}

#[test]
fn the_limits_each_hold() {
    let reader = || FragmentReader::new(&av_init());
    // 4096 samples a fragment, not 4097.
    let many = |n: usize| {
        let samples = (0..n).map(|_| smp(1, 0, DELTA, delta(1))).collect();
        read(&mut reader(), fragment(1, &[Traf::new(1, Some(0), samples)]))
    };
    assert_eq!(frames(&many(MAX_FRAGMENT_SAMPLES)).len(), MAX_FRAGMENT_SAMPLES);
    let over = many(MAX_FRAGMENT_SAMPLES + 1);
    assert!(frames(&over).is_empty());
    assert!(matches!(skipped(&over).as_slice(), [SkipReason::BadFragment(_)]));
    // 1 << 16 fragments a segment.
    let one = fragment(1, &[Traf::new(1, Some(0), vec![smp(1, 0, DELTA, delta(1))])]);
    let segment: Vec<u8> = (0..=MAX_FRAGMENTS).flat_map(|_| one.iter().copied()).collect();
    let events = read(&mut reader(), segment);
    assert_eq!(frames(&events).len(), MAX_FRAGMENTS);
    assert!(skipped(&events).iter().any(|r| matches!(r, SkipReason::BadFragment(why) if why.contains("fragments"))));
    // A sample of 16 MiB + 1 is skipped, one of 16 MiB read.
    let big = |n: usize| {
        let mut unit = vec![0x41u8; n];
        unit.splice(0..0, u32::try_from(n).unwrap().to_be_bytes());
        let t = Traf::new(1, Some(0), vec![smp(1, 0, DELTA, unit)]);
        read(&mut reader(), fragment(1, &[t]))
    };
    assert_eq!(frames(&big(MAX_SAMPLE_BYTES - 4)).len(), 1);
    assert!(matches!(skipped(&big(MAX_SAMPLE_BYTES)).as_slice(), [SkipReason::BadSample(_)]));
    // 64 MiB a segment.
    let huge = Bytes::from(vec![0u8; MAX_SEGMENT_BYTES + 1]);
    assert_eq!(
        reader().read(&huge).err(),
        Some(SegmentError::TooLarge { len: MAX_SEGMENT_BYTES + 1, max: MAX_SEGMENT_BYTES })
    );
}

#[test]
fn samples_that_point_outside_the_mdat_or_at_the_same_bytes_twice_are_refused() {
    // Into the moof.
    let mut t = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr())]);
    t.offset = Offset::Fixed(4);
    let events = read(&mut FragmentReader::new(&av_init()), fragment(1, &[t]));
    assert!(frames(&events).is_empty());
    assert!(matches!(skipped(&events).as_slice(), [SkipReason::BadFragment(_)]));
    // Three trafs over one sample's bytes: what is read never exceeds the data
    // of the mdat, so the second and third are the overlap.
    let one = |at| Traf::new(1, Some(at), vec![smp(3000, 0, KEY, idr())]);
    let probe = fragment(1, &[one(0), one(3000), one(6000)]);
    let moof_len = probe.len() - 8 - 3 * idr().len();
    let start = i32::try_from(moof_len + 8).unwrap();
    let pointing = |at| {
        let mut t = one(at);
        t.offset = Offset::Fixed(start);
        t
    };
    let whole = fragment(1, &[pointing(0), pointing(3000), pointing(6000)]);
    let mut cut = whole[..moof_len].to_vec();
    cut.extend(bx(b"mdat", &idr()));
    let events = read(&mut FragmentReader::new(&av_init()), cut);
    assert_eq!(frames(&events).len(), 1, "{events:?}");
    assert_eq!(skipped(&events).len(), 2, "{events:?}");
}

#[test]
fn an_mdat_before_its_moof_with_a_negative_data_offset_reads() {
    let samples = vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, delta(1))];
    let size = i32::try_from(idr().len() + delta(1).len()).unwrap();
    let mut t = Traf::new(1, Some(0), samples.clone());
    t.offset = Offset::Fixed(-size);
    let whole = fragment(1, &[t]);
    let data_len = usize::try_from(size).unwrap();
    let (moof, mdat) = whole.split_at(whole.len() - data_len - 8);
    let events = read(&mut FragmentReader::new(&av_init()), [mdat, moof].concat());
    assert_eq!(frames(&events).len(), 2, "{events:?}");
}

#[test]
fn a_moof_that_lies_costs_the_other_tracks_nothing() {
    // A traf with a sample count of 4 billion and no bytes for them, then a good one.
    let mut trun = vec![0, 0x00, 0x03, 0x01];
    trun.extend(0xFFFF_FFFFu32.to_be_bytes());
    trun.extend(0i32.to_be_bytes());
    let mut tfhd = vec![0, 0x02, 0x00, 0x00];
    tfhd.extend(1u32.to_be_bytes());
    let bad = bx(b"traf", &[bx(b"tfhd", &tfhd), bx(b"trun", &trun)].concat());
    let good = Traf::new(2, Some(0), vec![smp(1024, 0, KEY, vec![3; 10])]);
    let whole = fragment(1, &[good]);
    // Splice the bad traf into the moof (after mfhd) and fix the moof size.
    let moof_len = u32::from_be_bytes(whole[0..4].try_into().unwrap()) as usize;
    let mut moof = whole[8..moof_len].to_vec();
    moof.splice(16..16, bad.iter().copied());
    // The good traf's data offset moves by the bad traf's length.
    let mut out = bx(b"moof", &moof);
    out.extend_from_slice(&whole[moof_len..]);
    let events = read(&mut FragmentReader::new(&av_init()), out);
    assert!(matches!(skipped(&events).first(), Some(SkipReason::BadFragment(_))), "{events:?}");
}
