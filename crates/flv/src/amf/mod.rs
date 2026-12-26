//! AMF0 (Adobe's "Action Message Format -- AMF 0", 2007) and AMF3 ("AMF 3
//! File Format Specification", 2013): the values an RTMP command or data
//! message and an FLV script tag are made of.
//!
//! [`read_items`] reads a whole message as a list of values, as go2rtc's
//! `ReadItems` does; [`read_amf3_message`] reads the AMF3 command and data
//! messages (RTMP types 17 and 15: a zero byte, then AMF0, where each value
//! may switch to AMF3 with the marker `0x11`). [`write_items`] writes AMF0,
//! which is all a server or a client has to send.
//!
//! What is read from the network is bounded by [`Limits`]; an [`AmfError`]
//! names the byte it stopped at and never a value, so that logging it never
//! logs a stream key or a password.

mod amf0;
mod amf3;
mod cursor;
mod decoder;
mod error;
mod value;
mod write;

pub use error::{AmfError, AmfErrorKind, AmfWriteError};
pub use value::AmfValue;
pub use write::{MAX_WRITE_DEPTH, write_items, write_value};

use cursor::Cursor;
use decoder::Decoder;

/// What a message may hold. The default is what oxrtc reads from a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How deep containers nest: a top-level value is at depth 1.
    pub depth: usize,
    /// Members of one container: properties of an object, elements of an
    /// array, a vector or a dictionary.
    pub members: usize,
    /// Bytes of one AMF3 string, XML text or byte array. (An AMF0 short
    /// string cannot hold more than 65,535.)
    pub string_bytes: usize,
    /// Bytes of one AMF0 long string or XML document.
    pub long_string_bytes: usize,
    /// Values in one message, those a reference repeats included.
    pub values: usize,
    /// Entries of one reference table (AMF0 objects; AMF3 strings, objects
    /// and traits).
    pub references: usize,
    /// Bytes of text that references may repeat in one message: without it
    /// one long string referenced again and again would be copied without
    /// end.
    pub expanded_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 8,
            members: 1024,
            string_bytes: 64 * 1024,
            long_string_bytes: 64 * 1024,
            values: 4096,
            references: 1024,
            expanded_bytes: 256 * 1024,
        }
    }
}

/// Reads every AMF0 value of `data`: a command or a data message, or the body
/// of an FLV script tag.
pub fn read_items(data: &[u8], limits: &Limits) -> Result<Vec<AmfValue>, AmfError> {
    read_from(Cursor::new(data), limits)
}

/// Reads an AMF3 command or data message (RTMP message types 17 and 15): a
/// zero byte, then the values as [`read_items`] reads them.
pub fn read_amf3_message(data: &[u8], limits: &Limits) -> Result<Vec<AmfValue>, AmfError> {
    let mut cursor = Cursor::new(data);
    let format = cursor.u8()?;
    if format != 0 {
        return Err(AmfError { offset: 0, kind: AmfErrorKind::MessageFormat });
    }
    read_from(cursor, limits)
}

fn read_from(cursor: Cursor<'_>, limits: &Limits) -> Result<Vec<AmfValue>, AmfError> {
    let mut decoder = Decoder::new(cursor, *limits);
    let mut values = Vec::new();
    // AMF0's reference table runs over the whole message.
    let mut table = amf0::Table::default();
    while !decoder.cursor.is_empty() {
        values.push(amf0::value(&mut decoder, &mut table, 1)?);
    }
    Ok(values)
}

#[cfg(test)]
mod tests;
