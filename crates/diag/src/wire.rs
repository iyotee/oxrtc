//! A minimal, bounds-checked reader of the protocol-buffers wire format and
//! a structural checker of a pprof `Profile`, for the tests and the fuzz
//! harness only (`cfg(any(test, feature = "fuzzing"))`).
//!
//! It is deliberately written apart from [`crate::pprof`]: it knows the
//! published `profile.proto` field numbers and the rules a reader enforces
//! (string table starts with the empty string, ids are unique and never
//! zero, every reference resolves), not how the encoder builds anything, so
//! it cannot share a mistake with it. It never indexes a slice: every read
//! is a `get`, a short buffer is an error, never a panic.

use std::collections::HashSet;

/// One field of a message: a varint (`bytes` empty) or a length-delimited
/// run (`varint` zero).
#[derive(Debug, Clone, Copy)]
pub struct Field<'a> {
    /// The field number from the tag.
    pub number: u32,
    /// The value of a wire-type-0 field.
    pub varint: u64,
    /// The payload of a wire-type-2 field.
    pub bytes: &'a [u8],
}

fn read_varint(data: &[u8], at: &mut usize) -> Result<u64, &'static str> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *data.get(*at).ok_or("a varint runs past the end")?;
        *at += 1;
        if shift >= 64 {
            return Err("a varint longer than ten bytes");
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

/// Splits one message into its fields; only wire types 0 and 2 exist in a
/// profile, anything else is an error.
pub fn read_fields(data: &[u8]) -> Result<Vec<Field<'_>>, &'static str> {
    let mut fields = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let tag = read_varint(data, &mut at)?;
        let number = u32::try_from(tag >> 3).map_err(|_| "a field number too large")?;
        match tag & 7 {
            0 => fields.push(Field { number, varint: read_varint(data, &mut at)?, bytes: &[] }),
            2 => {
                let len = usize::try_from(read_varint(data, &mut at)?).map_err(|_| "a length too large")?;
                let end = at.checked_add(len).ok_or("a length overflows")?;
                let bytes = data.get(at..end).ok_or("a length-delimited field runs past the end")?;
                fields.push(Field { number, varint: 0, bytes });
                at = end;
            }
            _ => return Err("a wire type a profile never uses"),
        }
    }
    Ok(fields)
}

/// The elements of a packed repeated varint field.
pub fn packed(bytes: &[u8]) -> Result<Vec<u64>, &'static str> {
    let mut values = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        values.push(read_varint(bytes, &mut at)?);
    }
    Ok(values)
}

/// What [`check_profile`] counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// `Profile.sample` entries.
    pub samples: usize,
    /// `Profile.location` entries.
    pub locations: usize,
    /// `Profile.function` entries.
    pub functions: usize,
    /// `Profile.string_table` entries, the leading empty one included.
    pub strings: usize,
}

/// Checks `bytes` the way pprof's reader does and reports what it holds.
pub fn check_profile(bytes: &[u8]) -> Result<Summary, &'static str> {
    let fields = read_fields(bytes)?;
    let strings: Vec<&[u8]> = fields.iter().filter(|f| f.number == 6).map(|f| f.bytes).collect();
    if strings.first().copied() != Some(&b""[..]) {
        return Err("string_table[0] is not the empty string");
    }
    if strings.iter().any(|s| std::str::from_utf8(s).is_err()) {
        return Err("a string that is not UTF-8");
    }
    let known = |index: u64| usize::try_from(index).is_ok_and(|i| i < strings.len());

    let mut function_ids = HashSet::new();
    for function in fields.iter().filter(|f| f.number == 5) {
        let inner = read_fields(function.bytes)?;
        let id = inner.iter().find(|f| f.number == 1).map_or(0, |f| f.varint);
        if id == 0 || !function_ids.insert(id) {
            return Err("a Function.id that is zero or repeated");
        }
        if inner.iter().any(|f| (f.number == 2 || f.number == 3) && !known(f.varint)) {
            return Err("a Function name outside the string table");
        }
    }
    let mut location_ids = HashSet::new();
    for location in fields.iter().filter(|f| f.number == 4) {
        let inner = read_fields(location.bytes)?;
        let id = inner.iter().find(|f| f.number == 1).map_or(0, |f| f.varint);
        if id == 0 || !location_ids.insert(id) {
            return Err("a Location.id that is zero or repeated");
        }
        for line in inner.iter().filter(|f| f.number == 4) {
            let function_id = read_fields(line.bytes)?.iter().find(|f| f.number == 1).map_or(0, |f| f.varint);
            if !function_ids.contains(&function_id) {
                return Err("a Line naming a function that does not exist");
            }
        }
    }
    let sample_types = fields.iter().filter(|f| f.number == 1).count();
    if sample_types == 0 {
        return Err("no sample type");
    }
    for value_type in fields.iter().filter(|f| f.number == 1 || f.number == 11) {
        if read_fields(value_type.bytes)?.iter().any(|f| !known(f.varint)) {
            return Err("a ValueType outside the string table");
        }
    }
    let mut samples = 0usize;
    for sample in fields.iter().filter(|f| f.number == 2) {
        samples += 1;
        let inner = read_fields(sample.bytes)?;
        for list in inner.iter().filter(|f| f.number == 1) {
            if packed(list.bytes)?.iter().any(|id| !location_ids.contains(id)) {
                return Err("a Sample naming a location that does not exist");
            }
        }
        let values = inner.iter().find(|f| f.number == 2).map(|f| packed(f.bytes)).transpose()?.unwrap_or_default();
        if values.len() != sample_types {
            return Err("a Sample with a value count that differs from the sample types");
        }
    }
    if let Some(default) = fields.iter().find(|f| f.number == 14)
        && !known(default.varint)
    {
        return Err("default_sample_type outside the string table");
    }
    Ok(Summary { samples, locations: location_ids.len(), functions: function_ids.len(), strings: strings.len() })
}
