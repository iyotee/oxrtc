//! The tags both kinds of playlist, or one of them, read from an attribute
//! list: keys and date ranges.

use crate::attr::Attrs;
use crate::error::ParseError;
use crate::media::{DateRange, ExtraAttr, Key, KeyMethod};
use crate::text::cut;
use crate::time;

/// The longest method name kept when it is not one of the four.
const MAX_METHOD_NAME: usize = 32;

/// The key an `EXT-X-KEY` or `EXT-X-SESSION-KEY` describes.
pub(crate) fn key_from(attrs: &Attrs<'_>, no: usize) -> Result<Key, ParseError> {
    let method = match attrs.str("METHOD").ok_or(ParseError::line(no, "a key without a method"))? {
        "NONE" => KeyMethod::None,
        "AES-128" => KeyMethod::Aes128,
        "SAMPLE-AES" => KeyMethod::SampleAes,
        "SAMPLE-AES-CTR" => KeyMethod::SampleAesCtr,
        other => KeyMethod::Other(cut(other, MAX_METHOD_NAME)),
    };
    let iv = match attrs.get("IV") {
        Some(iv) => {
            let bytes = iv.as_hex().filter(|b| b.len() <= 16).ok_or(ParseError::line(no, "an unreadable IV"))?;
            let mut padded = [0u8; 16];
            let skip = 16 - bytes.len();
            for (slot, byte) in padded.iter_mut().skip(skip).zip(&bytes) {
                *slot = *byte;
            }
            Some(padded)
        }
        None => None,
    };
    Ok(Key {
        method,
        uri: attrs.str("URI").map(str::to_owned),
        iv,
        key_format: attrs.str("KEYFORMAT").map(str::to_owned),
        key_format_versions: attrs.str("KEYFORMATVERSIONS").map(str::to_owned),
    })
}

/// The attributes of a date range that are read into their own fields.
const KNOWN_DATERANGE: [&str; 11] = [
    "ID",
    "CLASS",
    "START-DATE",
    "END-DATE",
    "DURATION",
    "PLANNED-DURATION",
    "CUE",
    "SCTE35-CMD",
    "SCTE35-OUT",
    "SCTE35-IN",
    "END-ON-NEXT",
];

/// `EXT-X-DATERANGE`.
pub(crate) fn daterange(attrs: &Attrs<'_>, no: usize) -> Result<DateRange, ParseError> {
    let (Some(id), Some(start)) = (attrs.str("ID"), attrs.str("START-DATE")) else {
        return Err(ParseError::line(no, "a date range without an ID and a START-DATE"));
    };
    let own = |name: &str| attrs.str(name).map(str::to_owned);
    let mut range = DateRange {
        id: id.to_owned(),
        class: own("CLASS"),
        start_date: start.to_owned(),
        start_us: time::parse(start),
        end_date: own("END-DATE"),
        duration_us: attrs.get("DURATION").and_then(|a| a.as_micros()),
        planned_duration_us: attrs.get("PLANNED-DURATION").and_then(|a| a.as_micros()),
        cue: own("CUE"),
        scte35_cmd: own("SCTE35-CMD"),
        scte35_out: own("SCTE35-OUT"),
        scte35_in: own("SCTE35-IN"),
        end_on_next: attrs.yes("END-ON-NEXT"),
        extra: Vec::new(),
    };
    for attr in attrs {
        if !KNOWN_DATERANGE.iter().any(|k| attr.name.eq_ignore_ascii_case(k)) {
            range.extra.push(ExtraAttr {
                name: attr.name.to_owned(),
                value: attr.value.to_owned(),
                quoted: attr.quoted,
            });
        }
    }
    Ok(range)
}
