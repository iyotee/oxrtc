//! The AMF3 reader (section 3 of the specification), reached through AMF0's
//! switch marker: a Flash or FMLE-era peer that asked for `objectEncoding: 3`
//! writes its objects this way. It is read, never written.

use bytes::Bytes;

use super::decoder::{Complex, Decoder};
use super::error::{AmfError, AmfErrorKind};
use super::value::AmfValue;

mod marker {
    pub(super) const UNDEFINED: u8 = 0x00;
    pub(super) const NULL: u8 = 0x01;
    pub(super) const FALSE: u8 = 0x02;
    pub(super) const TRUE: u8 = 0x03;
    pub(super) const INTEGER: u8 = 0x04;
    pub(super) const DOUBLE: u8 = 0x05;
    pub(super) const STRING: u8 = 0x06;
    pub(super) const XML_DOCUMENT: u8 = 0x07;
    pub(super) const DATE: u8 = 0x08;
    pub(super) const ARRAY: u8 = 0x09;
    pub(super) const OBJECT: u8 = 0x0A;
    pub(super) const XML: u8 = 0x0B;
    pub(super) const BYTE_ARRAY: u8 = 0x0C;
    pub(super) const VECTOR_INT: u8 = 0x0D;
    pub(super) const VECTOR_UINT: u8 = 0x0E;
    pub(super) const VECTOR_DOUBLE: u8 = 0x0F;
    pub(super) const VECTOR_OBJECT: u8 = 0x10;
    pub(super) const DICTIONARY: u8 = 0x11;
}

/// The shape of the objects of one class (section 3.12).
struct Traits {
    class: String,
    sealed: Vec<String>,
    dynamic: bool,
}

/// The three reference tables of one AMF3 value.
#[derive(Default)]
pub(super) struct Tables {
    strings: Vec<String>,
    objects: Complex,
    traits: Vec<std::rc::Rc<Traits>>,
}

/// One value at `depth`.
pub(super) fn value(decoder: &mut Decoder<'_>, tables: &mut Tables, depth: usize) -> Result<AmfValue, AmfError> {
    let kind = decoder.cursor.u8()?;
    decoder.value_at(depth)?;
    Ok(match kind {
        marker::UNDEFINED => AmfValue::Undefined,
        marker::NULL => AmfValue::Null,
        marker::FALSE => AmfValue::Boolean(false),
        marker::TRUE => AmfValue::Boolean(true),
        marker::INTEGER => {
            // 29 bits, two's complement (section 3.6).
            let raw = u29(decoder)?;
            let signed = if raw & 0x1000_0000 == 0 { i64::from(raw) } else { i64::from(raw) - 0x2000_0000 };
            AmfValue::Number(signed as f64)
        }
        marker::DOUBLE => AmfValue::Number(decoder.cursor.f64()?),
        marker::STRING => AmfValue::String(string(decoder, tables)?),
        marker::XML_DOCUMENT | marker::XML => complex(decoder, tables, depth, |decoder, _, length, _| {
            let most = decoder.limits.string_bytes;
            Ok(AmfValue::XmlDocument(decoder.text(length, most)?))
        })?,
        marker::DATE => complex(decoder, tables, depth, |decoder, _, _, _| {
            Ok(AmfValue::Date { millis: decoder.cursor.f64()?, timezone: 0 })
        })?,
        marker::BYTE_ARRAY => complex(decoder, tables, depth, |decoder, _, length, _| {
            if length > decoder.cursor.left() {
                return Err(decoder.error(AmfErrorKind::Truncated));
            }
            if length > decoder.limits.string_bytes {
                return Err(decoder.error(AmfErrorKind::StringTooLong));
            }
            Ok(AmfValue::ByteArray(Bytes::copy_from_slice(decoder.cursor.take(length)?)))
        })?,
        marker::ARRAY => complex(decoder, tables, depth, array)?,
        marker::OBJECT => complex(decoder, tables, depth, object)?,
        marker::VECTOR_INT => complex(decoder, tables, depth, |decoder, _, count, depth| {
            numbers(decoder, count, depth, 4, |d| d.cursor.i32()).map(AmfValue::VectorInt)
        })?,
        marker::VECTOR_UINT => complex(decoder, tables, depth, |decoder, _, count, depth| {
            numbers(decoder, count, depth, 4, |d| d.cursor.u32()).map(AmfValue::VectorUint)
        })?,
        marker::VECTOR_DOUBLE => complex(decoder, tables, depth, |decoder, _, count, depth| {
            numbers(decoder, count, depth, 8, |d| d.cursor.f64()).map(AmfValue::VectorDouble)
        })?,
        marker::VECTOR_OBJECT => complex(decoder, tables, depth, |decoder, tables, count, depth| {
            let count = decoder.count(count, 1)?;
            decoder.cursor.u8()?; // fixed-length flag
            let class = string(decoder, tables)?;
            let mut values = Vec::with_capacity(count);
            for _ in 0..count {
                values.push(value(decoder, tables, depth + 1)?);
            }
            Ok(AmfValue::VectorObject { class, values })
        })?,
        marker::DICTIONARY => complex(decoder, tables, depth, |decoder, tables, count, depth| {
            let count = decoder.count(count, 2)?;
            decoder.cursor.u8()?; // weak-keys flag
            let mut pairs = Vec::with_capacity(count);
            for _ in 0..count {
                let key = value(decoder, tables, depth + 1)?;
                pairs.push((key, value(decoder, tables, depth + 1)?));
            }
            Ok(AmfValue::Dictionary(pairs))
        })?,
        other => return Err(decoder.error(AmfErrorKind::Marker(other))),
    })
}

/// A variable-length 29-bit integer (section 1.3.1): up to three bytes of
/// seven bits behind a continuation bit, then a fourth of eight.
fn u29(decoder: &mut Decoder<'_>) -> Result<u32, AmfError> {
    let mut number = 0u32;
    for _ in 0..3 {
        let byte = decoder.cursor.u8()?;
        number = (number << 7) | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Ok(number);
        }
    }
    Ok((number << 8) | u32::from(decoder.cursor.u8()?))
}

/// A string, written once and referenced after (section 1.3.2). The empty
/// string is never in the table.
fn string(decoder: &mut Decoder<'_>, tables: &mut Tables) -> Result<String, AmfError> {
    let head = u29(decoder)?;
    let number = (head >> 1) as usize;
    if head & 1 == 0 {
        let text = tables.strings.get(number).ok_or_else(|| decoder.error(AmfErrorKind::UnknownReference))?;
        decoder.repeat_bytes(text.len())?;
        return Ok(text.clone());
    }
    let most = decoder.limits.string_bytes;
    let text = decoder.text(number, most)?;
    if !text.is_empty() {
        if tables.strings.len() >= decoder.limits.references {
            return Err(decoder.error(AmfErrorKind::TooManyReferences));
        }
        tables.strings.push(text.clone());
    }
    Ok(text)
}

/// A value of the object table: the low bit of its first number says whether
/// it is written here or is a reference.
fn complex<'a>(
    decoder: &mut Decoder<'a>,
    tables: &mut Tables,
    depth: usize,
    read: impl FnOnce(&mut Decoder<'a>, &mut Tables, usize, usize) -> Result<AmfValue, AmfError>,
) -> Result<AmfValue, AmfError> {
    let head = u29(decoder)?;
    let number = (head >> 1) as usize;
    if head & 1 == 0 {
        return decoder.repeat(&tables.objects, number, depth);
    }
    let open = decoder.open(&mut tables.objects, depth)?;
    let value = read(decoder, tables, number, depth)?;
    Ok(decoder.close(&mut tables.objects, open, value))
}

/// Section 3.11: named elements up to an empty name, then `count` numbered
/// ones.
fn array(decoder: &mut Decoder<'_>, tables: &mut Tables, count: usize, depth: usize) -> Result<AmfValue, AmfError> {
    let count = decoder.count(count, 1)?;
    let mut named = Vec::new();
    loop {
        let name = string(decoder, tables)?;
        if name.is_empty() {
            break;
        }
        let member = (name, value(decoder, tables, depth + 1)?);
        decoder.push(&mut named, member)?;
    }
    if named.len() + count > decoder.limits.members {
        return Err(decoder.error(AmfErrorKind::TooManyMembers));
    }
    let mut dense = Vec::with_capacity(count);
    for _ in 0..count {
        dense.push(value(decoder, tables, depth + 1)?);
    }
    Ok(match (named.is_empty(), dense.is_empty()) {
        (true, _) => AmfValue::StrictArray(dense),
        (false, true) => AmfValue::EcmaArray(named),
        (false, false) => AmfValue::MixedArray { named, dense },
    })
}

/// Section 3.12: an object, whose first number also says where its traits
/// are.
fn object(decoder: &mut Decoder<'_>, tables: &mut Tables, head: usize, depth: usize) -> Result<AmfValue, AmfError> {
    // `head` is the number without its lowest bit: bit 0 says traits are
    // written here, bit 1 that the class is externalizable, bit 2 that it is
    // dynamic, and the rest counts the sealed members.
    let traits = if head & 1 == 0 {
        let traits = tables.traits.get(head >> 1).cloned();
        let traits = traits.ok_or_else(|| decoder.error(AmfErrorKind::UnknownReference))?;
        // The names are copied into the object.
        decoder.repeat_bytes(traits.sealed.iter().map(String::len).sum::<usize>() + traits.class.len())?;
        traits
    } else {
        if head & 2 != 0 {
            return Err(decoder.error(AmfErrorKind::Externalizable));
        }
        let dynamic = head & 4 != 0;
        let class = string(decoder, tables)?;
        let count = decoder.count(head >> 3, 1)?;
        let mut sealed = Vec::with_capacity(count);
        for _ in 0..count {
            sealed.push(string(decoder, tables)?);
        }
        if tables.traits.len() >= decoder.limits.references {
            return Err(decoder.error(AmfErrorKind::TooManyReferences));
        }
        let traits = std::rc::Rc::new(Traits { class, sealed, dynamic });
        tables.traits.push(traits.clone());
        traits
    };
    let mut members = Vec::with_capacity(traits.sealed.len());
    for name in &traits.sealed {
        members.push((name.clone(), value(decoder, tables, depth + 1)?));
    }
    if traits.dynamic {
        loop {
            let name = string(decoder, tables)?;
            if name.is_empty() {
                break;
            }
            let member = (name, value(decoder, tables, depth + 1)?);
            decoder.push(&mut members, member)?;
        }
    }
    Ok(if traits.class.is_empty() {
        AmfValue::Object(members)
    } else {
        AmfValue::TypedObject { class: traits.class.clone(), members }
    })
}

/// The elements of a vector of numbers (section 3.15): a fixed-length flag,
/// then `count` numbers of `size` bytes.
fn numbers<'a, T>(
    decoder: &mut Decoder<'a>,
    count: usize,
    depth: usize,
    size: usize,
    read: impl Fn(&mut Decoder<'a>) -> Result<T, AmfError>,
) -> Result<Vec<T>, AmfError> {
    decoder.cursor.u8()?; // fixed-length flag
    let count = decoder.count(count, size)?;
    let mut numbers = Vec::with_capacity(count);
    for _ in 0..count {
        decoder.value_at(depth + 1)?;
        numbers.push(read(decoder)?);
    }
    Ok(numbers)
}
