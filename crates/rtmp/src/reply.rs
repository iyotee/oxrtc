//! What a server says, as messages: `_result`, `_error` and `onStatus`.
//!
//! Every status code the session sends is a constant here, so that the tests
//! and the documentation name the same strings. The messages are built from
//! shallow AMF values that always write; a failure to write (impossible by
//! construction, and tested) would give an empty payload, never a panic.

use bytes::Bytes;
use oxrtc_flv::amf::{AmfValue, write_items};

use crate::message::{COMMAND_AMF0, DATA_AMF0, Message};

/// The chunk stream of the commands of the connection itself (message stream
/// 0): FFmpeg, go2rtc and MediaMTX all use 3.
pub const COMMAND_CSID: u32 = 3;
/// The chunk stream of audio.
pub const AUDIO_CSID: u32 = 4;
/// The chunk stream of the commands and data of a message stream (`onStatus`,
/// `onMetaData`).
pub const STATUS_CSID: u32 = 5;
/// The chunk stream of video: not the audio's, so that a reader that keeps one
/// header per chunk stream never mixes their types.
pub const VIDEO_CSID: u32 = 6;

/// `NetConnection.Connect.Success`.
pub const CONNECT_SUCCESS: &str = "NetConnection.Connect.Success";
/// `NetStream.Publish.Start`.
pub const PUBLISH_START: &str = "NetStream.Publish.Start";
/// `NetStream.Publish.BadName`: the name cannot be published.
pub const PUBLISH_BAD_NAME: &str = "NetStream.Publish.BadName";
/// `NetStream.Publish.Failed`: the claim failed for another reason.
pub const PUBLISH_FAILED: &str = "NetStream.Publish.Failed";
/// `NetStream.Publish.Rejected`: the publisher is not allowed, or was replaced.
pub const PUBLISH_REJECTED: &str = "NetStream.Publish.Rejected";
/// `NetStream.Unpublish.Success`.
pub const UNPUBLISH_SUCCESS: &str = "NetStream.Unpublish.Success";
/// `NetStream.Play.Reset`.
pub const PLAY_RESET: &str = "NetStream.Play.Reset";
/// `NetStream.Play.Start`.
pub const PLAY_START: &str = "NetStream.Play.Start";
/// `NetStream.Play.StreamNotFound`.
pub const PLAY_NOT_FOUND: &str = "NetStream.Play.StreamNotFound";
/// `NetStream.Play.Failed`.
pub const PLAY_FAILED: &str = "NetStream.Play.Failed";
/// `NetStream.Play.UnpublishNotify`: the stream a reader plays has ended.
pub const PLAY_UNPUBLISH_NOTIFY: &str = "NetStream.Play.UnpublishNotify";
/// `NetStream.Data.Start`: the metadata of the stream follows.
pub const DATA_START: &str = "NetStream.Data.Start";
/// `NetStream.Play.PublishNotify`: the stream a reader plays is live.
pub const PLAY_PUBLISH_NOTIFY: &str = "NetStream.Play.PublishNotify";
/// `NetStream.Pause.Notify`.
pub const PAUSE_NOTIFY: &str = "NetStream.Pause.Notify";
/// `NetStream.Unpause.Notify`.
pub const UNPAUSE_NOTIFY: &str = "NetStream.Unpause.Notify";
/// `NetStream.Seek.Failed`.
pub const SEEK_FAILED: &str = "NetStream.Seek.Failed";
/// `NetStream.Failed`: the command is not one this server does.
pub const STREAM_FAILED: &str = "NetStream.Failed";

/// The value `fmsVer` carries: what FMS 3 and go2rtc say.
pub const FMS_VERSION: &str = "FMS/3,0,1,123";
/// The `capabilities` of a connect answer: FMS's 31.
pub const CAPABILITIES: f64 = 31.0;

/// How serious a status is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// `status`.
    Status,
    /// `error`.
    Error,
}

impl Level {
    fn text(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Error => "error",
        }
    }
}

fn amf(chunk_stream_id: u32, type_id: u8, stream_id: u32, values: &[AmfValue]) -> Message {
    Message {
        chunk_stream_id,
        timestamp: 0,
        type_id,
        stream_id,
        payload: Bytes::from(write_items(values).unwrap_or_default()),
    }
}

fn info(level: Level, code: &str, description: &str) -> AmfValue {
    AmfValue::object([("level", level.text().into()), ("code", code.into()), ("description", description.into())])
}

/// `_result` of a command of the connection: the answer to `connect` carries
/// the server's properties and the status object.
#[must_use]
pub fn result(transaction: f64, properties: AmfValue, status: AmfValue) -> Message {
    amf(COMMAND_CSID, COMMAND_AMF0, 0, &["_result".into(), transaction.into(), properties, status])
}

/// `_result` with a null where the properties go and no status: the answer to
/// `releaseStream`, `getStreamLength`, `_checkbandwidth`.
#[must_use]
pub fn null_result(transaction: f64) -> Message {
    amf(COMMAND_CSID, COMMAND_AMF0, 0, &["_result".into(), transaction.into(), AmfValue::Null])
}

/// The answer to `createStream`: the id of the message stream.
#[must_use]
pub fn stream_created(transaction: f64, stream_id: u32) -> Message {
    amf(
        COMMAND_CSID,
        COMMAND_AMF0,
        0,
        &["_result".into(), transaction.into(), AmfValue::Null, f64::from(stream_id).into()],
    )
}

/// `_error` for a command this server does not do or refuses.
#[must_use]
pub fn error(transaction: f64, code: &str, description: &str) -> Message {
    amf(
        COMMAND_CSID,
        COMMAND_AMF0,
        0,
        &["_error".into(), transaction.into(), AmfValue::Null, info(Level::Error, code, description)],
    )
}

/// The answer to `connect`: FMS's properties, the success status with the
/// object encoding echoed, and the Enhanced RTMP `fourCcList` when there is
/// one to say.
#[must_use]
pub fn connect_result(transaction: f64, object_encoding: u8, four_cc: Option<&[String]>) -> Message {
    let properties =
        AmfValue::object([("fmsVer", FMS_VERSION.into()), ("capabilities", CAPABILITIES.into()), ("mode", 1.0.into())]);
    let mut status = vec![
        ("level".to_owned(), "status".into()),
        ("code".to_owned(), CONNECT_SUCCESS.into()),
        ("description".to_owned(), "Connection succeeded.".into()),
        ("objectEncoding".to_owned(), f64::from(object_encoding).into()),
        ("data".to_owned(), AmfValue::EcmaArray(vec![("version".to_owned(), "3,0,1,123".into())])),
    ];
    if let Some(codes) = four_cc {
        status.push((
            "fourCcList".to_owned(),
            AmfValue::StrictArray(codes.iter().map(|code| AmfValue::String(code.clone())).collect()),
        ));
    }
    result(transaction, properties, AmfValue::Object(status))
}

/// `onStatus` on a message stream: what a publisher or a reader is told.
#[must_use]
pub fn status(stream_id: u32, level: Level, code: &str, description: &str) -> Message {
    amf(
        STATUS_CSID,
        COMMAND_AMF0,
        stream_id,
        &["onStatus".into(), 0.0.into(), AmfValue::Null, info(level, code, description)],
    )
}

/// `onFCPublish`, which FMS sends after `FCPublish`: the encoder may start.
#[must_use]
pub fn on_fc_publish(name: &str) -> Message {
    amf(
        COMMAND_CSID,
        COMMAND_AMF0,
        0,
        &[
            "onFCPublish".into(),
            0.0.into(),
            AmfValue::Null,
            AmfValue::object([("code", PUBLISH_START.into()), ("description", name.into())]),
        ],
    )
}

/// `onFCUnpublish`.
#[must_use]
pub fn on_fc_unpublish(name: &str) -> Message {
    amf(
        COMMAND_CSID,
        COMMAND_AMF0,
        0,
        &[
            "onFCUnpublish".into(),
            0.0.into(),
            AmfValue::Null,
            AmfValue::object([("code", UNPUBLISH_SUCCESS.into()), ("description", name.into())]),
        ],
    )
}

/// `|RtmpSampleAccess`: whether a player's script may read the audio and video
/// samples. Flash-era players wait for it; FMS sends `true, true`.
#[must_use]
pub fn sample_access(stream_id: u32) -> Message {
    amf(STATUS_CSID, DATA_AMF0, stream_id, &["|RtmpSampleAccess".into(), true.into(), true.into()])
}

#[cfg(test)]
mod tests {
    use oxrtc_flv::amf::{Limits, read_items};

    use super::*;

    fn read(message: &Message) -> Vec<AmfValue> {
        read_items(&message.payload, &Limits::default()).unwrap_or_default()
    }

    #[test]
    fn every_builder_writes_and_reads_back() {
        let messages = [
            result(1.0, AmfValue::Null, AmfValue::Null),
            null_result(2.0),
            stream_created(3.0, 1),
            error(4.0, "NetStream.Failed", "no"),
            connect_result(1.0, 3, Some(&["hvc1".to_owned(), "av01".to_owned()])),
            status(1, Level::Status, PUBLISH_START, "x"),
            on_fc_publish("cam"),
            on_fc_unpublish("cam"),
            sample_access(1),
        ];
        for message in &messages {
            assert!(!read(message).is_empty(), "{message:?} wrote nothing");
        }
    }

    #[test]
    fn the_connect_answer_says_what_fms_says() {
        let values = read(&connect_result(1.0, 0, None));
        assert_eq!(values[0].as_str(), Some("_result"));
        assert_eq!(values[1].as_f64(), Some(1.0));
        assert_eq!(values[2].get("fmsVer").and_then(AmfValue::as_str), Some(FMS_VERSION));
        assert_eq!(values[2].get("capabilities").and_then(AmfValue::as_f64), Some(31.0));
        let status = &values[3];
        assert_eq!(status.get("code").and_then(AmfValue::as_str), Some(CONNECT_SUCCESS));
        assert_eq!(status.get("objectEncoding").and_then(AmfValue::as_f64), Some(0.0));
        assert!(status.get("fourCcList").is_none(), "a client that sent no list is sent none");
    }

    #[test]
    fn a_status_is_on_its_message_stream() {
        let message = status(3, Level::Error, PUBLISH_BAD_NAME, "no such name");
        assert_eq!((message.stream_id, message.type_id), (3, COMMAND_AMF0));
        let values = read(&message);
        assert_eq!(values[0].as_str(), Some("onStatus"));
        assert_eq!(values[3].get("level").and_then(AmfValue::as_str), Some("error"));
    }
}
