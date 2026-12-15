//! The AMF0 writer: commands and `onMetaData`. Every peer reads AMF0,
//! whatever `objectEncoding` it asked for.

use super::amf0::marker;
use super::error::AmfWriteError;
use super::value::AmfValue;

/// Deepest nesting written: far above what is read from a peer, low enough
/// that a value built by hand cannot run the stack out.
pub const MAX_WRITE_DEPTH: usize = 32;

/// The values one after the other: the body of a command or data message.
pub fn write_items(values: &[AmfValue]) -> Result<Vec<u8>, AmfWriteError> {
    let mut out = Vec::new();
    for value in values {
        write_value(&mut out, value)?;
    }
    Ok(out)
}

/// Appends one value to `out`. On an error `out` holds a part of it.
pub fn write_value(out: &mut Vec<u8>, value: &AmfValue) -> Result<(), AmfWriteError> {
    write_at(out, value, 1)
}

fn write_at(out: &mut Vec<u8>, value: &AmfValue, depth: usize) -> Result<(), AmfWriteError> {
    if depth > MAX_WRITE_DEPTH {
        return Err(AmfWriteError::TooDeep);
    }
    match value {
        AmfValue::Number(number) => {
            out.push(marker::NUMBER);
            out.extend_from_slice(&number.to_be_bytes());
        }
        AmfValue::Boolean(value) => out.extend_from_slice(&[marker::BOOLEAN, u8::from(*value)]),
        AmfValue::String(text) => match u16::try_from(text.len()) {
            Ok(length) => {
                out.push(marker::STRING);
                out.extend_from_slice(&length.to_be_bytes());
                out.extend_from_slice(text.as_bytes());
            }
            Err(_) => {
                out.push(marker::LONG_STRING);
                long_text(out, text)?;
            }
        },
        AmfValue::Object(members) => {
            out.push(marker::OBJECT);
            write_members(out, members, depth)?;
        }
        AmfValue::Null => out.push(marker::NULL),
        AmfValue::Undefined => out.push(marker::UNDEFINED),
        AmfValue::Unsupported => out.push(marker::UNSUPPORTED),
        AmfValue::EcmaArray(members) => {
            out.push(marker::ECMA_ARRAY);
            count(out, members.len())?;
            write_members(out, members, depth)?;
        }
        AmfValue::StrictArray(values) => {
            out.push(marker::STRICT_ARRAY);
            count(out, values.len())?;
            for value in values {
                write_at(out, value, depth + 1)?;
            }
        }
        AmfValue::Date { millis, timezone } => {
            out.push(marker::DATE);
            out.extend_from_slice(&millis.to_be_bytes());
            out.extend_from_slice(&timezone.to_be_bytes());
        }
        AmfValue::XmlDocument(text) => {
            out.push(marker::XML_DOCUMENT);
            long_text(out, text)?;
        }
        AmfValue::TypedObject { class, members } => {
            out.push(marker::TYPED_OBJECT);
            name(out, class)?;
            write_members(out, members, depth)?;
        }
        AmfValue::MixedArray { .. }
        | AmfValue::ByteArray(_)
        | AmfValue::VectorInt(_)
        | AmfValue::VectorUint(_)
        | AmfValue::VectorDouble(_)
        | AmfValue::VectorObject { .. }
        | AmfValue::Dictionary(_) => return Err(AmfWriteError::Amf3Only),
    }
    Ok(())
}

fn count(out: &mut Vec<u8>, count: usize) -> Result<(), AmfWriteError> {
    let count = u32::try_from(count).map_err(|_| AmfWriteError::TooLong)?;
    out.extend_from_slice(&count.to_be_bytes());
    Ok(())
}

fn long_text(out: &mut Vec<u8>, text: &str) -> Result<(), AmfWriteError> {
    count(out, text.len())?;
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

fn name(out: &mut Vec<u8>, text: &str) -> Result<(), AmfWriteError> {
    let length = u16::try_from(text.len()).map_err(|_| AmfWriteError::NameTooLong)?;
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

/// The properties and the empty name with the end marker after them.
fn write_members(out: &mut Vec<u8>, members: &[(String, AmfValue)], depth: usize) -> Result<(), AmfWriteError> {
    for (key, value) in members {
        name(out, key)?;
        write_at(out, value, depth + 1)?;
    }
    out.extend_from_slice(&[0, 0, marker::OBJECT_END]);
    Ok(())
}
