//! Each bound of [`Limits`], reached: the last that is taken and the first
//! that is refused.

use super::super::*;
use super::{one, read};

fn refused(data: &[u8]) -> AmfErrorKind {
    read(data).unwrap_err().kind
}

/// `depth` strict arrays around a null.
fn nested(depth: usize) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..depth {
        data.extend_from_slice(b"\x0A\x00\x00\x00\x01");
    }
    data.push(0x05);
    data
}

#[test]
fn nesting_stops_at_eight() {
    // Seven arrays and the null at depth 8.
    assert!(read(&nested(7)).is_ok());
    assert_eq!(refused(&nested(8)), AmfErrorKind::TooDeep);
    // Objects too, and a hundred thousand of them do not run the stack out.
    assert_eq!(refused(&b"\x03\x00\x01a".repeat(100_000)), AmfErrorKind::TooDeep);
}

#[test]
fn a_reference_counts_the_depth_of_what_it_repeats() {
    // Value 0 is six levels high; a reference to it inside two more arrays is
    // nine.
    let deep = nested(5);
    let mut taken = deep.clone();
    taken.extend_from_slice(b"\x0A\x00\x00\x00\x01\x0A\x00\x00\x00\x01\x07\x00\x00");
    assert!(read(&taken).is_ok(), "{:?}", read(&taken));
    let mut over = deep;
    over.extend_from_slice(b"\x0A\x00\x00\x00\x01\x0A\x00\x00\x00\x01\x0A\x00\x00\x00\x01\x07\x00\x00");
    assert_eq!(refused(&over), AmfErrorKind::TooDeep);
}

fn object_of(members: usize) -> Vec<u8> {
    let mut data = vec![0x03];
    for _ in 0..members {
        data.extend_from_slice(b"\x00\x01a\x05");
    }
    data.extend_from_slice(b"\x00\x00\x09");
    data
}

fn array_of(members: u32) -> Vec<u8> {
    let mut data = vec![0x0A];
    data.extend_from_slice(&members.to_be_bytes());
    data.resize(data.len() + members as usize, 0x05);
    data
}

#[test]
fn a_container_holds_1024_members() {
    assert!(read(&object_of(1024)).is_ok());
    assert_eq!(refused(&object_of(1025)), AmfErrorKind::TooManyMembers);
    assert!(read(&array_of(1024)).is_ok());
    assert_eq!(refused(&array_of(1025)), AmfErrorKind::TooManyMembers);
    // AMF3: an array of 1025 (U29 of 1025 * 2 + 1), and 1025 named members.
    assert_eq!(refused(b"\x11\x09\x90\x03\x01"), AmfErrorKind::TooManyMembers);
    let mut named = b"\x11\x09\x01".to_vec();
    // "a": null, then 1024 times the name by reference (string 0).
    named.extend_from_slice(b"\x03a\x01");
    named.extend_from_slice(&b"\x00\x01".repeat(1024));
    assert_eq!(refused(&named), AmfErrorKind::TooManyMembers);
}

#[test]
fn a_declared_count_is_checked_against_the_bytes_there() {
    // 4 billion elements declared, none there: refused at once, nothing
    // allocated for them.
    assert_eq!(refused(b"\x0A\xFF\xFF\xFF\xFF"), AmfErrorKind::TooManyMembers);
    assert_eq!(refused(b"\x0A\x00\x00\x04\x00\x05"), AmfErrorKind::Truncated);
    assert_eq!(refused(b"\x0C\xFF\xFF\xFF\xFFab"), AmfErrorKind::Truncated);
    assert_eq!(refused(b"\x02\xFF\xFFab"), AmfErrorKind::Truncated);
    // AMF3: a vector of doubles, a byte array and a string longer than what
    // follows.
    assert_eq!(refused(b"\x11\x0F\x88\x01\x00"), AmfErrorKind::Truncated);
    assert_eq!(refused(b"\x11\x0C\xFF\xFF\xFF\xFF"), AmfErrorKind::Truncated);
    assert_eq!(refused(b"\x11\x06\xFF\xFF\xFF\xFF"), AmfErrorKind::Truncated);
    // A sealed member count with nothing behind it.
    assert_eq!(refused(b"\x11\x0A\x81\x03\x01"), AmfErrorKind::Truncated);
}

fn long_string(length: usize) -> Vec<u8> {
    let mut data = vec![0x0C];
    data.extend_from_slice(&u32::try_from(length).unwrap().to_be_bytes());
    data.resize(data.len() + length, b'a');
    data
}

/// The U29 of a value below 2^21.
fn u29(number: usize) -> [u8; 3] {
    [(number >> 14) as u8 | 0x80, (number >> 7) as u8 | 0x80, number as u8 & 0x7F]
}

fn amf3_bytes(marker: u8, length: usize) -> Vec<u8> {
    let mut data = vec![0x11, marker];
    data.extend_from_slice(&u29(length * 2 + 1));
    data.resize(data.len() + length, b'a');
    data
}

#[test]
fn a_string_is_64_kib_unless_the_caller_allows_a_longer_one() {
    assert!(read(&long_string(65_536)).is_ok());
    assert_eq!(refused(&long_string(65_537)), AmfErrorKind::StringTooLong);
    let more = Limits { long_string_bytes: 100_000, ..Limits::default() };
    assert!(read_items(&long_string(65_537), &more).is_ok());
    // AMF3's string, XML and byte array.
    for marker in [0x06, 0x07, 0x0B, 0x0C] {
        assert!(read(&amf3_bytes(marker, 65_536)).is_ok(), "{marker}");
        assert_eq!(refused(&amf3_bytes(marker, 65_537)), AmfErrorKind::StringTooLong, "{marker}");
    }
}

#[test]
fn a_message_holds_4096_values() {
    assert_eq!(read(&[0x05; 4096]).unwrap().len(), 4096);
    assert_eq!(refused(&[0x05; 4097]), AmfErrorKind::TooManyValues);
    // Members of vectors count: four vectors of 1024 integers (U29 of
    // 1024 * 2 + 1) are 4100 values, three of them 3075.
    let vector = [&b"\x11\x0D\x90\x01\x00"[..], &[0; 1024 * 4]].concat();
    assert!(read(&vector.repeat(3)).is_ok());
    assert_eq!(refused(&vector.repeat(4)), AmfErrorKind::TooManyValues);
}

#[test]
fn references_that_repeat_references_are_bounded() {
    // An array of 100 nulls, then arrays of references to it: a few hundred
    // bytes that would otherwise be thousands of values.
    let mut data = array_of(100);
    for _ in 0..41 {
        data.extend_from_slice(b"\x07\x00\x00");
    }
    assert_eq!(refused(&data), AmfErrorKind::TooManyValues);
    // The same with text: one 60 kB string, repeated by reference.
    let mut text = vec![0x0A, 0, 0, 0, 1];
    text.extend_from_slice(&long_string(60_000));
    for _ in 0..8 {
        text.extend_from_slice(b"\x07\x00\x00");
    }
    assert_eq!(refused(&text), AmfErrorKind::TooMuchRepeated);
    // And AMF3's string table.
    let mut amf3 = amf3_bytes(0x06, 60_000);
    amf3.splice(1..1, [0x09, 0x0D, 0x01]);
    amf3.extend_from_slice(&b"\x06\x00".repeat(5));
    assert_eq!(refused(&amf3), AmfErrorKind::TooMuchRepeated);
}

#[test]
fn a_reference_table_holds_1024_entries() {
    let objects = b"\x03\x00\x00\x09".repeat(1024);
    assert!(read(&objects).is_ok());
    assert_eq!(refused(&b"\x03\x00\x00\x09".repeat(1025)), AmfErrorKind::TooManyReferences);
    // AMF3 strings: an array whose 1025 named members have names of their
    // own ("0000" to "1024"), within the member bound of a wider limit.
    let mut strings = b"\x11\x09\x01".to_vec();
    for number in 0..1025 {
        strings.push(0x09);
        strings.extend_from_slice(format!("{number:04}").as_bytes());
        strings.push(0x01);
    }
    strings.push(0x01);
    let wide = Limits { members: 2048, ..Limits::default() };
    assert_eq!(read_items(&strings, &wide).unwrap_err().kind, AmfErrorKind::TooManyReferences);
}

#[test]
fn a_container_that_contains_itself_is_refused() {
    assert_eq!(refused(b"\x03\x00\x01a\x07\x00\x00\x00\x00\x09"), AmfErrorKind::CircularReference);
    assert_eq!(refused(b"\x0A\x00\x00\x00\x01\x07\x00\x00"), AmfErrorKind::CircularReference);
    assert_eq!(refused(b"\x11\x09\x03\x01\x09\x00"), AmfErrorKind::CircularReference);
    assert_eq!(refused(b"\x07\x00\x00"), AmfErrorKind::UnknownReference);
    // A finished one may be named.
    assert!(matches!(one(b"\x0A\x00\x00\x00\x02\x0A\x00\x00\x00\x00\x07\x00\x01"), AmfValue::StrictArray(_)));
}
