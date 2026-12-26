//! The AMF0 reader (section 2 of the specification).

use super::amf3;
use super::decoder::{Complex, Decoder};
use super::error::{AmfError, AmfErrorKind};
use super::value::AmfValue;

pub(super) mod marker {
    pub(in crate::amf) const NUMBER: u8 = 0x00;
    pub(in crate::amf) const BOOLEAN: u8 = 0x01;
    pub(in crate::amf) const STRING: u8 = 0x02;
    pub(in crate::amf) const OBJECT: u8 = 0x03;
    pub(in crate::amf) const MOVIE_CLIP: u8 = 0x04;
    pub(in crate::amf) const NULL: u8 = 0x05;
    pub(in crate::amf) const UNDEFINED: u8 = 0x06;
    pub(in crate::amf) const REFERENCE: u8 = 0x07;
    pub(in crate::amf) const ECMA_ARRAY: u8 = 0x08;
    pub(in crate::amf) const OBJECT_END: u8 = 0x09;
    pub(in crate::amf) const STRICT_ARRAY: u8 = 0x0A;
    pub(in crate::amf) const DATE: u8 = 0x0B;
    pub(in crate::amf) const LONG_STRING: u8 = 0x0C;
    pub(in crate::amf) const UNSUPPORTED: u8 = 0x0D;
    pub(in crate::amf) const RECORD_SET: u8 = 0x0E;
    pub(in crate::amf) const XML_DOCUMENT: u8 = 0x0F;
    pub(in crate::amf) const TYPED_OBJECT: u8 = 0x10;
    /// The rest of this one value is AMF3.
    pub(in crate::amf) const AMF3: u8 = 0x11;
}

/// AMF0's one reference table: objects and arrays, in the order they started.
pub(super) type Table = Complex;

/// One value at `depth`.
pub(super) fn value(decoder: &mut Decoder<'_>, table: &mut Table, depth: usize) -> Result<AmfValue, AmfError> {
    let kind = decoder.cursor.u8()?;
    if kind == marker::AMF3 {
        // Each switch has reference tables of its own; the value is counted
        // by the AMF3 reader.
        return amf3::value(decoder, &mut amf3::Tables::default(), depth);
    }
    decoder.value_at(depth)?;
    Ok(match kind {
        marker::NUMBER => AmfValue::Number(decoder.cursor.f64()?),
        marker::BOOLEAN => AmfValue::Boolean(decoder.cursor.u8()? != 0),
        marker::STRING => AmfValue::String(short_text(decoder)?),
        marker::OBJECT => {
            let open = decoder.open(table, depth)?;
            let members = members(decoder, table, depth)?;
            decoder.close(table, open, AmfValue::Object(members))
        }
        marker::NULL => AmfValue::Null,
        marker::UNDEFINED => AmfValue::Undefined,
        marker::REFERENCE => {
            let index = usize::from(decoder.cursor.u16()?);
            decoder.repeat(table, index, depth)?
        }
        marker::ECMA_ARRAY => {
            // The count is not trusted and not used: encoders write 0 or a
            // stale number, and the end marker is what ends the array.
            decoder.cursor.u32()?;
            let open = decoder.open(table, depth)?;
            let members = members(decoder, table, depth)?;
            decoder.close(table, open, AmfValue::EcmaArray(members))
        }
        marker::STRICT_ARRAY => {
            let declared = decoder.cursor.u32()? as usize;
            let count = decoder.count(declared, 1)?;
            let open = decoder.open(table, depth)?;
            let mut values = Vec::with_capacity(count);
            for _ in 0..count {
                values.push(value(decoder, table, depth + 1)?);
            }
            decoder.close(table, open, AmfValue::StrictArray(values))
        }
        marker::DATE => {
            let millis = decoder.cursor.f64()?;
            AmfValue::Date { millis, timezone: decoder.cursor.i16()? }
        }
        marker::LONG_STRING => AmfValue::String(long_text(decoder)?),
        marker::UNSUPPORTED => AmfValue::Unsupported,
        marker::XML_DOCUMENT => AmfValue::XmlDocument(long_text(decoder)?),
        marker::TYPED_OBJECT => {
            let class = short_text(decoder)?;
            let open = decoder.open(table, depth)?;
            let members = members(decoder, table, depth)?;
            decoder.close(table, open, AmfValue::TypedObject { class, members })
        }
        marker::OBJECT_END => return Err(decoder.error(AmfErrorKind::ObjectEnd)),
        marker::MOVIE_CLIP | marker::RECORD_SET => return Err(decoder.error(AmfErrorKind::Reserved)),
        other => return Err(decoder.error(AmfErrorKind::Marker(other))),
    })
}

fn short_text(decoder: &mut Decoder<'_>) -> Result<String, AmfError> {
    let length = usize::from(decoder.cursor.u16()?);
    decoder.text(length, usize::from(u16::MAX))
}

fn long_text(decoder: &mut Decoder<'_>) -> Result<String, AmfError> {
    let length = decoder.cursor.u32()? as usize;
    decoder.text(length, decoder.limits.long_string_bytes)
}

/// Names and values up to an empty name followed by the end marker.
fn members(decoder: &mut Decoder<'_>, table: &mut Table, depth: usize) -> Result<Vec<(String, AmfValue)>, AmfError> {
    let mut members = Vec::new();
    loop {
        let name = short_text(decoder)?;
        if name.is_empty() && decoder.cursor.peek() == Some(marker::OBJECT_END) {
            decoder.cursor.u8()?;
            return Ok(members);
        }
        let member = (name, value(decoder, table, depth + 1)?);
        decoder.push(&mut members, member)?;
    }
}
