//! The harness of `fuzz/fuzz_targets/amf_values.rs`, and of its property
//! test (`fuzzing_tests.rs`).

use crate::amf::{AmfError, AmfValue, AmfWriteError, Limits, read_amf3_message, read_items, write_items};

/// Any bytes through the AMF readers: as AMF0, behind the switch to AMF3, and
/// as an AMF3 message, with the usual bounds and with small ones. What is
/// accepted stays within the bounds, and what AMF0 can say is written and
/// read back the same.
pub fn amf_bytes(data: &[u8]) -> Result<(), String> {
    let usual = Limits::default();
    // Small bounds chosen by the input, so that each of them is reached.
    let pick = |at: usize, most: usize| 1 + usize::from(data.get(at).copied().unwrap_or(0)) % most;
    let small = Limits {
        depth: pick(0, 5),
        members: pick(1, 6),
        string_bytes: pick(2, 24),
        long_string_bytes: pick(3, 24),
        values: pick(4, 40),
        references: pick(5, 5),
        expanded_bytes: pick(6, 64),
    };
    let switched = [&[0x11u8][..], data].concat();
    for limits in [&usual, &small] {
        check("AMF0", read_items(data, limits), data.len(), limits)?;
        check("AMF3", read_items(&switched, limits), switched.len(), limits)?;
        check("message", read_amf3_message(data, limits), data.len(), limits)?;
    }
    Ok(())
}

fn check(what: &str, read: Result<Vec<AmfValue>, AmfError>, length: usize, limits: &Limits) -> Result<(), String> {
    let values = match read {
        Ok(values) => values,
        Err(error) if error.offset <= length => return Ok(()),
        Err(error) => return Err(format!("{what}: an error past the end: {error}")),
    };
    let mut count = 0;
    for value in &values {
        bounded(value, 1, limits, &mut count).map_err(|broken| format!("{what}: {broken}"))?;
    }
    if count > limits.values {
        return Err(format!("{what}: {count} values, over {}", limits.values));
    }
    let written = match write_items(&values) {
        Ok(written) => written,
        // Types only AMF3 has, and a name that grew past 65,535 bytes when
        // what was not UTF-8 in it was replaced.
        Err(AmfWriteError::Amf3Only | AmfWriteError::NameTooLong) => return Ok(()),
        Err(error) => return Err(format!("{what}: not written: {error}")),
    };
    // References were repeated in full: the text is longer than what was
    // read, and every bound is lifted.
    let unbounded = Limits {
        depth: limits.depth,
        members: limits.members,
        string_bytes: usize::MAX,
        long_string_bytes: usize::MAX,
        values: usize::MAX,
        references: usize::MAX,
        expanded_bytes: usize::MAX,
    };
    let back = read_items(&written, &unbounded).map_err(|error| format!("{what}: not read back: {error}"))?;
    // Compared as bytes: a NaN is not equal to itself.
    match write_items(&back) {
        Ok(again) if again == written => Ok(()),
        _ => Err(format!("{what}: read back differently")),
    }
}

fn bounded(value: &AmfValue, depth: usize, limits: &Limits, count: &mut usize) -> Result<(), String> {
    *count += 1;
    if depth > limits.depth {
        return Err(format!("depth {depth}, over {}", limits.depth));
    }
    let mut children: Vec<&AmfValue> = Vec::new();
    let members = match value {
        AmfValue::Object(members) | AmfValue::EcmaArray(members) | AmfValue::TypedObject { members, .. } => {
            children.extend(members.iter().map(|(_, value)| value));
            members.len()
        }
        AmfValue::StrictArray(values) | AmfValue::VectorObject { values, .. } => {
            children.extend(values);
            values.len()
        }
        AmfValue::MixedArray { named, dense } => {
            children.extend(named.iter().map(|(_, value)| value));
            children.extend(dense);
            named.len() + dense.len()
        }
        AmfValue::Dictionary(pairs) => {
            children.extend(pairs.iter().flat_map(|(key, value)| [key, value]));
            pairs.len()
        }
        AmfValue::VectorInt(numbers) => {
            *count += numbers.len();
            numbers.len()
        }
        AmfValue::VectorUint(numbers) => {
            *count += numbers.len();
            numbers.len()
        }
        AmfValue::VectorDouble(numbers) => {
            *count += numbers.len();
            numbers.len()
        }
        _ => 0,
    };
    if members > limits.members {
        return Err(format!("{members} members, over {}", limits.members));
    }
    for child in children {
        bounded(child, depth + 1, limits, count)?;
    }
    Ok(())
}
