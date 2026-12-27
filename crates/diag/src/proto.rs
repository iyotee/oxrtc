//! The protocol-buffers half of the pprof encoders: varints, tags, packed
//! fields, the string table and the frame (function and location) table,
//! shared by the span profile ([`crate::pprof`]) and the heap profile
//! ([`crate::heap`]). Plain proto3 from the published `profile.proto`; see
//! [`crate::pprof`] for the rules it follows.

use std::collections::HashMap;

pub(crate) fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

pub(crate) fn write_tag(out: &mut Vec<u8>, field: u32, wire_type: u32) {
    write_varint(out, (u64::from(field) << 3) | u64::from(wire_type));
}

/// A singular varint (wire type 0) field; proto3 omits a zero value.
pub(crate) fn write_varint_field(out: &mut Vec<u8>, field: u32, value: u64) {
    if value == 0 {
        return;
    }
    write_tag(out, field, 0);
    write_varint(out, value);
}

/// A singular `int64` field written as its bit pattern (pprof's own fields
/// are plain varints, not zigzag): proto3 omits a zero value.
pub(crate) fn write_i64_field(out: &mut Vec<u8>, field: u32, value: i64) {
    write_varint_field(out, field, value as u64);
}

/// A length-delimited (wire type 2) field: bytes, a string, or an embedded
/// message, which are the same on the wire.
pub(crate) fn write_bytes_field(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    write_tag(out, field, 2);
    write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A packed repeated `uint64`/varint field: one length-delimited run, every
/// element written even when it is zero (position, not presence, carries
/// the meaning of a repeated field). Nothing is written for an empty slice.
pub(crate) fn write_packed_u64(out: &mut Vec<u8>, field: u32, values: &[u64]) {
    if values.is_empty() {
        return;
    }
    let mut body = Vec::with_capacity(values.len() * 2);
    for &value in values {
        write_varint(&mut body, value);
    }
    write_bytes_field(out, field, &body);
}

/// As [`write_packed_u64`], for `int64` values written as their bit pattern.
pub(crate) fn write_packed_i64(out: &mut Vec<u8>, field: u32, values: &[i64]) {
    write_packed_u64(out, field, &values.iter().map(|&v| v as u64).collect::<Vec<_>>());
}

/// The string table: index 0 is always the empty string, as the format
/// requires.
pub(crate) struct Strings {
    pub(crate) values: Vec<String>,
    index: HashMap<String, i64>,
}

impl Strings {
    pub(crate) fn new() -> Self {
        Self { values: vec![String::new()], index: HashMap::new() }
    }

    pub(crate) fn intern(&mut self, s: &str) -> i64 {
        if s.is_empty() {
            return 0;
        }
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = self.values.len() as i64;
        self.values.push(s.to_string());
        self.index.insert(s.to_string(), id);
        id
    }
}

/// Functions and locations, one pair per distinct span name, ids starting
/// at 1 (pprof never accepts a zero id).
pub(crate) struct Frames {
    ids: HashMap<String, u64>,
    next_id: u64,
    pub(crate) functions: Vec<u8>,
    pub(crate) locations: Vec<u8>,
}

impl Frames {
    pub(crate) fn new() -> Self {
        Self { ids: HashMap::new(), next_id: 1, functions: Vec::new(), locations: Vec::new() }
    }

    /// The location id of `name`'s one frame, creating its `Function` and
    /// `Location` the first time it is asked for.
    pub(crate) fn id_of(&mut self, name: &str, strings: &mut Strings) -> u64 {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.ids.insert(name.to_owned(), id);
        let name_index = strings.intern(name);

        let mut function = Vec::new();
        write_varint_field(&mut function, 1, id); // Function.id
        write_varint_field(&mut function, 2, name_index as u64); // Function.name
        write_varint_field(&mut function, 3, name_index as u64); // Function.system_name
        write_bytes_field(&mut self.functions, 5, &function); // Profile.function

        let mut line = Vec::new();
        write_varint_field(&mut line, 1, id); // Line.function_id
        let mut location = Vec::new();
        write_varint_field(&mut location, 1, id); // Location.id
        write_bytes_field(&mut location, 4, &line); // Location.line
        write_bytes_field(&mut self.locations, 4, &location); // Profile.location

        id
    }
}

pub(crate) fn value_type(strings: &mut Strings, kind: &str, unit: &str) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint_field(&mut out, 1, strings.intern(kind) as u64);
    write_varint_field(&mut out, 2, strings.intern(unit) as u64);
    out
}

/// Writes the fields every profile ends with once its samples are written:
/// the sample types, the samples, the frames, the string table, the times,
/// the period and the default sample type.
pub(crate) struct Tail<'a> {
    pub(crate) sample_types: &'a [Vec<u8>],
    pub(crate) samples: &'a [u8],
    pub(crate) frames: &'a Frames,
    pub(crate) strings: &'a Strings,
    pub(crate) time_nanos: i64,
    pub(crate) duration_nanos: i64,
    pub(crate) period_type: &'a [u8],
    pub(crate) period: u64,
    pub(crate) default_sample_type: i64,
}

pub(crate) fn finish(tail: &Tail<'_>) -> Vec<u8> {
    let mut profile = Vec::new();
    for sample_type in tail.sample_types {
        write_bytes_field(&mut profile, 1, sample_type); // Profile.sample_type[*]
    }
    profile.extend_from_slice(tail.samples); // Profile.sample[*], field 2 already tagged
    // Profile.mapping: none (there is no address in these profiles).
    profile.extend_from_slice(&tail.frames.locations); // Profile.location[*]
    profile.extend_from_slice(&tail.frames.functions); // Profile.function[*]
    for s in &tail.strings.values {
        write_bytes_field(&mut profile, 6, s.as_bytes()); // Profile.string_table[*]
    }
    write_i64_field(&mut profile, 9, tail.time_nanos);
    write_i64_field(&mut profile, 10, tail.duration_nanos);
    write_bytes_field(&mut profile, 11, tail.period_type); // Profile.period_type
    write_varint_field(&mut profile, 12, tail.period); // Profile.period
    write_varint_field(&mut profile, 14, tail.default_sample_type as u64); // Profile.default_sample_type
    profile
}

/// One `Sample` (`location_ids` leaf first), appended to `out` as
/// `Profile.sample`.
pub(crate) fn write_sample(out: &mut Vec<u8>, location_ids: &[u64], values: &[i64]) {
    let mut sample = Vec::new();
    write_packed_u64(&mut sample, 1, location_ids); // Sample.location_id
    write_packed_i64(&mut sample, 2, values); // Sample.value
    write_bytes_field(out, 2, &sample); // Profile.sample
}
