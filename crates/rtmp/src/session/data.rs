//! Data messages (types 18 and 15): `onMetaData` and its kin.
//!
//! An encoder sends the metadata as `@setDataFrame`, `onMetaData`, object (FMLE
//! and FFmpeg) or as `onMetaData`, object alone (OBS's older versions, some
//! cameras); a player is sent the second form. `@setDataFrame` and
//! `@clearDataFrame` are the writing verbs and are taken off.

use oxrtc_flv::amf::{AmfValue, Limits, read_amf3_message, read_items};

use crate::message::{DATA_AMF3, Message};

/// A data message's handler and what it carries, or `None` when it is not
/// AMF this crate reads or does not begin with a name.
#[must_use]
pub fn parse(message: &Message, limits: &Limits) -> Option<(String, Vec<AmfValue>)> {
    let values = if message.type_id == DATA_AMF3 {
        read_amf3_message(&message.payload, limits)
    } else {
        read_items(&message.payload, limits)
    }
    .ok()?;
    let mut values = values.into_iter();
    let mut name = match values.next()? {
        AmfValue::String(name) => name,
        _ => return None,
    };
    let mut rest: Vec<AmfValue> = values.collect();
    if matches!(name.as_str(), "@setDataFrame" | "@clearDataFrame") {
        if rest.is_empty() {
            return None;
        }
        if let AmfValue::String(handler) = rest.remove(0) {
            name = handler;
        } else {
            return None;
        }
    }
    name.truncate(name.char_indices().nth(64).map_or(name.len(), |(at, _)| at));
    Some((name, rest))
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use oxrtc_flv::amf::write_items;

    use super::*;
    use crate::message::DATA_AMF0;

    fn message(type_id: u8, values: &[AmfValue]) -> Message {
        let mut payload = write_items(values).unwrap();
        if type_id == DATA_AMF3 {
            payload.insert(0, 0);
        }
        Message { chunk_stream_id: 5, timestamp: 0, type_id, stream_id: 1, payload: Bytes::from(payload) }
    }

    #[test]
    fn the_writing_verb_is_taken_off_and_the_bare_form_is_read() {
        let meta = AmfValue::EcmaArray(vec![("width".into(), 1280.0.into())]);
        let with = message(DATA_AMF0, &["@setDataFrame".into(), "onMetaData".into(), meta.clone()]);
        let bare = message(DATA_AMF0, &["onMetaData".into(), meta.clone()]);
        let limits = Limits::default();
        assert_eq!(parse(&with, &limits), Some(("onMetaData".to_owned(), vec![meta.clone()])));
        assert_eq!(parse(&bare, &limits), parse(&with, &limits));
        let amf3 = message(DATA_AMF3, &["@setDataFrame".into(), "onMetaData".into(), meta.clone()]);
        assert_eq!(parse(&amf3, &limits), parse(&with, &limits));
    }

    #[test]
    fn what_is_not_a_handler_is_none() {
        let limits = Limits::default();
        assert_eq!(parse(&message(DATA_AMF0, &[1.0.into()]), &limits), None);
        assert_eq!(parse(&message(DATA_AMF0, &["@setDataFrame".into()]), &limits), None);
        assert_eq!(parse(&message(DATA_AMF0, &["@setDataFrame".into(), 3.0.into()]), &limits), None);
        let junk = Message { payload: Bytes::from_static(&[2, 0, 9, b'a']), ..message(DATA_AMF0, &[]) };
        assert_eq!(parse(&junk, &limits), None);
    }

    #[test]
    fn a_long_handler_name_is_cut() {
        let name = "x".repeat(500);
        let (cut, _) =
            parse(&message(DATA_AMF0, &[AmfValue::String(name), AmfValue::Null]), &Limits::default()).unwrap();
        assert_eq!(cut.len(), 64);
    }
}
