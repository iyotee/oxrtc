//! Every type of both formats from bytes written by the specifications'
//! layouts, and the writer.

use bytes::Bytes;

use super::*;

mod bounds;

pub(super) fn read(data: &[u8]) -> Result<Vec<AmfValue>, AmfError> {
    read_items(data, &Limits::default())
}

pub(super) fn one(data: &[u8]) -> AmfValue {
    let mut values = read(data).unwrap();
    assert_eq!(values.len(), 1, "{values:?}");
    values.remove(0)
}

fn text(value: &str) -> AmfValue {
    AmfValue::from(value)
}

#[test]
fn every_amf0_type_reads() {
    assert_eq!(one(&[0x00, 0x3F, 0xF8, 0, 0, 0, 0, 0, 0]), AmfValue::Number(1.5));
    assert_eq!(one(&[0x01, 0x00]), AmfValue::Boolean(false));
    assert_eq!(one(&[0x01, 0x07]), AmfValue::Boolean(true));
    assert_eq!(one(b"\x02\x00\x04live"), text("live"));
    assert_eq!(one(b"\x03\x00\x01a\x05\x00\x00\x09"), AmfValue::object([("a", AmfValue::Null)]));
    assert_eq!(one(&[0x05]), AmfValue::Null);
    assert_eq!(one(&[0x06]), AmfValue::Undefined);
    assert_eq!(one(&[0x0D]), AmfValue::Unsupported);
    // The ECMA array's count is a hint: 7 declared, one member there.
    assert_eq!(
        one(b"\x08\x00\x00\x00\x07\x00\x01w\x00\x40\x94\x00\x00\x00\x00\x00\x00\x00\x00\x09"),
        AmfValue::EcmaArray(vec![("w".into(), AmfValue::Number(1280.0))])
    );
    assert_eq!(
        one(b"\x0A\x00\x00\x00\x02\x05\x01\x01"),
        AmfValue::StrictArray(vec![AmfValue::Null, AmfValue::Boolean(true)])
    );
    assert_eq!(one(b"\x0B\x00\x00\x00\x00\x00\x00\x00\x00\xFF\xC4"), AmfValue::Date { millis: 0.0, timezone: -60 });
    assert_eq!(one(b"\x0C\x00\x00\x00\x02ok"), text("ok"));
    assert_eq!(one(b"\x0F\x00\x00\x00\x04<a/>"), AmfValue::XmlDocument("<a/>".into()));
    assert_eq!(
        one(b"\x10\x00\x01C\x00\x01a\x06\x00\x00\x09"),
        AmfValue::TypedObject { class: "C".into(), members: vec![("a".into(), AmfValue::Undefined)] }
    );
}

#[test]
fn a_reference_repeats_the_container_it_names() {
    // [ {a: null}, reference 1 ]: the array is 0, the object 1.
    let data = b"\x0A\x00\x00\x00\x02\x03\x00\x01a\x05\x00\x00\x09\x07\x00\x01";
    let object = AmfValue::object([("a", AmfValue::Null)]);
    assert_eq!(one(data), AmfValue::StrictArray(vec![object.clone(), object]));
    // A second top-level value refers to the first: one table per message.
    let values = read(b"\x03\x00\x00\x09\x07\x00\x00").unwrap();
    assert_eq!(values, vec![AmfValue::Object(vec![]), AmfValue::Object(vec![])]);
}

#[test]
fn an_empty_name_ends_an_object_only_before_the_end_marker() {
    let value = one(b"\x03\x00\x00\x05\x00\x00\x09");
    assert_eq!(value, AmfValue::object([("", AmfValue::Null)]));
}

#[test]
fn text_that_is_not_utf8_is_kept_readable() {
    assert_eq!(one(b"\x02\x00\x03a\xFFb"), text("a\u{FFFD}b"));
}

#[test]
fn reserved_and_unknown_markers_are_refused_where_they_are() {
    for (data, kind) in [
        (&[0x04u8][..], AmfErrorKind::Reserved),
        (&[0x0E], AmfErrorKind::Reserved),
        (&[0x09], AmfErrorKind::ObjectEnd),
        (&[0x12], AmfErrorKind::Marker(0x12)),
        (&[0x11, 0x12], AmfErrorKind::Marker(0x12)),
    ] {
        let error = read(data).unwrap_err();
        assert_eq!((error.kind, error.offset), (kind, data.len()), "{data:?}");
    }
    assert_eq!(read(b"\x05\x02\x00\x09ab").unwrap_err(), AmfError { offset: 4, kind: AmfErrorKind::Truncated });
}

#[test]
fn an_error_names_the_byte_and_no_value() {
    // A stream key, then a broken value.
    let error = read(b"\x02\x00\x06secret\x12").unwrap_err();
    let said = error.to_string();
    assert!(said.contains("byte 10") && !said.contains("secret"), "{said}");
}

/// AMF0's switch marker, then the bytes of one AMF3 value.
fn amf3(data: &[u8]) -> AmfValue {
    one(&[&[0x11u8][..], data].concat())
}

#[test]
fn every_amf3_type_reads() {
    assert_eq!(amf3(&[0x00]), AmfValue::Undefined);
    assert_eq!(amf3(&[0x01]), AmfValue::Null);
    assert_eq!(amf3(&[0x02]), AmfValue::Boolean(false));
    assert_eq!(amf3(&[0x03]), AmfValue::Boolean(true));
    // U29 of one to four bytes, and the sign of the 29th bit.
    assert_eq!(amf3(&[0x04, 0x7F]), AmfValue::Number(127.0));
    assert_eq!(amf3(&[0x04, 0x81, 0x00]), AmfValue::Number(128.0));
    assert_eq!(amf3(&[0x04, 0x81, 0x80, 0x00]), AmfValue::Number(16384.0));
    assert_eq!(amf3(&[0x04, 0x80, 0xC0, 0x80, 0x00]), AmfValue::Number(2_097_152.0));
    assert_eq!(amf3(&[0x04, 0xBF, 0xFF, 0xFF, 0xFF]), AmfValue::Number(268_435_455.0));
    assert_eq!(amf3(&[0x04, 0xFF, 0xFF, 0xFF, 0xFF]), AmfValue::Number(-1.0));
    assert_eq!(amf3(&[0x05, 0x40, 0, 0, 0, 0, 0, 0, 0]), AmfValue::Number(2.0));
    assert_eq!(amf3(b"\x06\x09live"), text("live"));
    assert_eq!(amf3(b"\x07\x09<a/>"), AmfValue::XmlDocument("<a/>".into()));
    assert_eq!(amf3(b"\x0B\x09<a/>"), AmfValue::XmlDocument("<a/>".into()));
    assert_eq!(amf3(b"\x08\x01\x00\x00\x00\x00\x00\x00\x00\x00"), AmfValue::Date { millis: 0.0, timezone: 0 });
    assert_eq!(amf3(b"\x0C\x07\x01\x02\x03"), AmfValue::ByteArray(Bytes::from_static(&[1, 2, 3])));
}

#[test]
fn amf3_arrays_read_as_what_they_hold() {
    assert_eq!(amf3(b"\x09\x03\x01\x03"), AmfValue::StrictArray(vec![AmfValue::Boolean(true)]));
    assert_eq!(amf3(b"\x09\x01\x03k\x03\x01"), AmfValue::EcmaArray(vec![("k".into(), AmfValue::Boolean(true))]));
    assert_eq!(
        amf3(b"\x09\x03\x03k\x03\x01\x02"),
        AmfValue::MixedArray {
            named: vec![("k".into(), AmfValue::Boolean(true))],
            dense: vec![AmfValue::Boolean(false)]
        }
    );
}

#[test]
fn amf3_objects_vectors_and_dictionaries_read() {
    // A dynamic anonymous object {app: "live"}, as `connect` is.
    assert_eq!(amf3(b"\x0A\x0B\x01\x07app\x06\x09live\x01"), AmfValue::object([("app", text("live"))]));
    // Class "C" with one sealed member "a".
    assert_eq!(
        amf3(b"\x0A\x13\x03C\x03a\x04\x05"),
        AmfValue::TypedObject { class: "C".into(), members: vec![("a".into(), AmfValue::Number(5.0))] }
    );
    assert_eq!(amf3(b"\x0D\x03\x00\xFF\xFF\xFF\xFE"), AmfValue::VectorInt(vec![-2]));
    assert_eq!(amf3(b"\x0E\x03\x01\xFF\xFF\xFF\xFE"), AmfValue::VectorUint(vec![u32::MAX - 1]));
    assert_eq!(amf3(b"\x0F\x03\x00\x40\x00\x00\x00\x00\x00\x00\x00"), AmfValue::VectorDouble(vec![2.0]));
    assert_eq!(
        amf3(b"\x10\x03\x00\x03*\x01"),
        AmfValue::VectorObject { class: "*".into(), values: vec![AmfValue::Null] }
    );
    assert_eq!(amf3(b"\x11\x03\x00\x06\x03k\x03"), AmfValue::Dictionary(vec![(text("k"), AmfValue::Boolean(true))]));
}

#[test]
fn amf3_references_to_strings_objects_and_traits() {
    // An array of: "ab", string 0, an object of class C {a}, object 1 (the
    // array is object 0), and another object with traits 0.
    let data = b"\x09\x0B\x01\x06\x05ab\x06\x00\x0A\x13\x03C\x03a\x03\x0A\x02\x0A\x01\x02";
    let object = |value| AmfValue::TypedObject { class: "C".into(), members: vec![("a".into(), value)] };
    assert_eq!(
        amf3(data),
        AmfValue::StrictArray(vec![
            text("ab"),
            text("ab"),
            object(AmfValue::Boolean(true)),
            object(AmfValue::Boolean(true)),
            object(AmfValue::Boolean(false)),
        ])
    );
}

#[test]
fn each_switch_to_amf3_has_tables_of_its_own() {
    let error = read(b"\x11\x06\x03a\x11\x06\x00").unwrap_err();
    assert_eq!(error.kind, AmfErrorKind::UnknownReference);
}

#[test]
fn an_externalizable_object_is_refused_by_name() {
    let error = read(b"\x11\x0A\x07\x03C").unwrap_err();
    assert_eq!(error.kind, AmfErrorKind::Externalizable);
    assert!(error.to_string().contains("externalizable"), "{error}");
}

#[test]
fn an_amf3_message_is_a_zero_byte_then_amf0_with_switches() {
    let data = b"\x00\x02\x00\x07connect\x00\x3F\xF0\x00\x00\x00\x00\x00\x00\x11\x0A\x0B\x01\x01";
    let values = read_amf3_message(data, &Limits::default()).unwrap();
    assert_eq!(values, vec![text("connect"), AmfValue::Number(1.0), AmfValue::Object(vec![])]);
    let error = read_amf3_message(b"\x05", &Limits::default()).unwrap_err();
    assert_eq!(error.kind, AmfErrorKind::MessageFormat);
    assert_eq!(read_amf3_message(b"", &Limits::default()).unwrap_err().kind, AmfErrorKind::Truncated);
}

#[test]
fn what_is_written_reads_back_the_same() {
    let values = vec![
        text("onMetaData"),
        AmfValue::EcmaArray(vec![
            ("duration".into(), AmfValue::Number(0.0)),
            ("stereo".into(), AmfValue::Boolean(true)),
            ("keyframes".into(), AmfValue::object([("times", AmfValue::StrictArray(vec![0.5.into()]))])),
        ]),
        AmfValue::Null,
        AmfValue::Undefined,
        AmfValue::Unsupported,
        AmfValue::Date { millis: 1.5e12, timezone: 0 },
        AmfValue::XmlDocument("<a/>".into()),
        AmfValue::TypedObject { class: "C".into(), members: vec![] },
    ];
    let written = write_items(&values).unwrap();
    assert_eq!(read(&written).unwrap(), values);
}

#[test]
fn a_string_over_65535_bytes_is_written_long() {
    let long = AmfValue::String("a".repeat(65_536));
    let written = write_items(std::slice::from_ref(&long)).unwrap();
    assert_eq!(written.first(), Some(&0x0C));
    assert_eq!(one(&written), long);
    let longest_short = write_items(&[AmfValue::String("a".repeat(65_535))]).unwrap();
    assert_eq!(longest_short.first(), Some(&0x02));
}

#[test]
fn what_amf0_cannot_say_is_not_written() {
    for value in [
        AmfValue::ByteArray(Bytes::new()),
        AmfValue::VectorInt(vec![]),
        AmfValue::VectorUint(vec![]),
        AmfValue::VectorDouble(vec![]),
        AmfValue::VectorObject { class: String::new(), values: vec![] },
        AmfValue::Dictionary(vec![]),
        AmfValue::MixedArray { named: vec![], dense: vec![] },
    ] {
        assert_eq!(write_items(&[value]), Err(AmfWriteError::Amf3Only));
    }
    let name = AmfValue::Object(vec![("n".repeat(65_536), AmfValue::Null)]);
    assert_eq!(write_items(&[name]), Err(AmfWriteError::NameTooLong));
    let mut deep = AmfValue::Null;
    for _ in 0..write::MAX_WRITE_DEPTH {
        deep = AmfValue::StrictArray(vec![deep]);
    }
    assert_eq!(write_items(&[deep]), Err(AmfWriteError::TooDeep));
}

#[test]
fn a_property_is_found_by_its_name() {
    let object = AmfValue::object([("app", text("live")), ("app", text("other")), ("n", 3.0.into())]);
    assert_eq!(object.get("app").and_then(AmfValue::as_str), Some("live"));
    assert_eq!(object.get("n").and_then(AmfValue::as_f64), Some(3.0));
    assert_eq!(object.get("absent"), None);
    assert_eq!(AmfValue::from(true).as_bool(), Some(true));
    assert_eq!(AmfValue::Null.get("app"), None);
}
