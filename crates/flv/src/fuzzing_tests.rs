//! The fuzz target's harness on stable, under proptest, and the committed
//! seeds.

use proptest::prelude::*;

use crate::amf::{AmfValue, Limits, read_items, write_items};
use crate::fuzzing::amf_bytes;

/// Cases per property: 1000 in `cargo test`, more with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

fn name() -> BoxedStrategy<String> {
    prop_oneof![Just(String::new()), "[a-zA-Z0-9_]{1,12}", "\\PC{0,4}"].boxed()
}

/// Any value AMF0 says, nested a few levels.
fn amf0_value() -> impl Strategy<Value = AmfValue> {
    let leaf = prop_oneof![
        (-1.0e12..1.0e12f64).prop_map(AmfValue::Number),
        any::<bool>().prop_map(AmfValue::Boolean),
        name().prop_map(AmfValue::String),
        Just(AmfValue::Null),
        Just(AmfValue::Undefined),
        Just(AmfValue::Unsupported),
        (0.0..2.0e12f64, any::<i16>()).prop_map(|(millis, timezone)| AmfValue::Date { millis, timezone }),
        name().prop_map(AmfValue::XmlDocument),
    ];
    leaf.prop_recursive(5, 40, 5, |inner| {
        let members = prop::collection::vec((name(), inner.clone()), 0..5);
        prop_oneof![
            members.clone().prop_map(AmfValue::Object),
            members.clone().prop_map(AmfValue::EcmaArray),
            prop::collection::vec(inner, 0..5).prop_map(AmfValue::StrictArray),
            (name(), members).prop_map(|(class, members)| AmfValue::TypedObject { class, members }),
        ]
    })
}

/// Pieces both formats are made of: markers, lengths, references, names.
fn pieces() -> impl Strategy<Value = Vec<u8>> {
    let piece: Vec<&'static [u8]> = vec![
        b"\x00\x3F\xF0\x00\x00\x00\x00\x00\x00",
        b"\x01\x01",
        b"\x02\x00\x01a",
        b"\x03",
        b"\x00\x01k",
        b"\x00\x00\x09",
        b"\x05",
        b"\x07\x00\x00",
        b"\x07\x00\x01",
        b"\x08\x00\x00\x00\x01",
        b"\x0A\x00\x00\x00\x02",
        b"\x0C\x00\x00\x00\x01a",
        b"\x10\x00\x01C",
        b"\x11",
        b"\x04\xFF\xFF\xFF\xFF",
        b"\x06\x03a",
        b"\x06\x00",
        b"\x08\x01\x00\x00\x00\x00\x00\x00\x00\x00",
        b"\x09\x05\x01",
        b"\x09\x00",
        b"\x09\x01\x03k",
        b"\x0A\x0B\x01",
        b"\x0A\x13\x03C\x03a",
        b"\x0A\x01",
        b"\x0A\x02",
        b"\x03k",
        b"\x01",
        b"\x0C\x05ab",
        b"\x0D\x03\x00\x00\x00\x00\x01",
        b"\x0F\x03\x00\x00\x00\x00\x00\x00\x00\x00\x00",
        b"\x10\x03\x00\x01",
        b"\x11\x03\x00",
    ];
    prop::collection::vec(prop::sample::select(piece), 0..24).prop_map(|chosen| chosen.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(amf_bytes(&data), Ok(()));
    }

    #[test]
    fn bytes_close_to_amf_keep_the_readers_invariants(data in pieces()) {
        prop_assert_eq!(amf_bytes(&data), Ok(()));
    }

    #[test]
    fn written_values_read_back_equal(values in prop::collection::vec(amf0_value(), 0..4)) {
        let written = write_items(&values).unwrap();
        let read = read_items(&written, &Limits::default()).unwrap();
        prop_assert_eq!(&read, &values);
        prop_assert_eq!(amf_bytes(&written), Ok(()));
    }

    #[test]
    fn written_values_damaged_keep_the_readers_invariants(
        values in prop::collection::vec(amf0_value(), 1..4),
        flips in prop::collection::vec((any::<usize>(), any::<u8>()), 1..5),
        cut in any::<usize>(),
    ) {
        let mut data = write_items(&values).unwrap();
        for (at, value) in flips {
            let length = data.len().max(1);
            if let Some(byte) = data.get_mut(at % length) {
                *byte = value;
            }
        }
        data.truncate(cut % (data.len() + 1));
        prop_assert_eq!(amf_bytes(&data), Ok(()));
    }
}

fn seeds() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/amf_values")
}

#[test]
fn the_committed_seeds_pass() {
    let mut replayed = 0;
    let mut read = 0;
    for entry in std::fs::read_dir(seeds()).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(amf_bytes(&data), Ok(()));
        replayed += 1;
        read += usize::from(read_items(&data, &Limits::default()).is_ok_and(|values| !values.is_empty()));
    }
    // The seeds reach past the first check: most are whole messages.
    assert!(replayed >= 8 && read >= 6, "{replayed} seeds, {read} read");
}
