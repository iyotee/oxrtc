//! The commands of an RTMP connection, read from AMF into what a server has to
//! decide on (SRV2, D204).
//!
//! A command message is a list of AMF values: the name, the transaction number
//! (0 for a command that expects no answer) and then the command's own
//! arguments, the first being the "command object" (null for most). This
//! module turns that list into a [`Request`], one variant per command the
//! references and the Flash-era peers send; what no variant names is
//! [`Request::Other`] with the name cut to a bounded length, so that the
//! session can answer `_error` and go on (go2rtc prints the name and goes on).
//!
//! Nothing here keeps what the peer wrote beyond the bounds below, and no
//! error carries a value: a stream key is a secret.

use oxrtc_flv::amf::{AmfError, AmfValue, Limits, read_amf3_message, read_items};

use crate::message::{COMMAND_AMF0, COMMAND_AMF3, DATA_AMF0, DATA_AMF3, Message};

/// The longest text of the `connect` object the session keeps (`tcUrl`,
/// `flashVer`, `swfUrl`, `pageUrl`, `app`), in characters.
pub const MAX_FIELD: usize = 2048;
/// The `fourCcList` entries kept, and the longest of them. A code is four
/// characters; some encoders write a few more.
pub const MAX_FOUR_CCS: usize = 32;
const MAX_FOUR_CC: usize = 8;
/// The longest command name kept for a log line.
const MAX_NAME: usize = 64;

/// A command message: the name, the transaction and the rest.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// `connect`, `publish`, `onStatus`...
    pub name: String,
    /// The transaction number the answer must carry; 0 for none.
    pub transaction: f64,
    /// What follows: the command object first, then the arguments.
    pub args: Vec<AmfValue>,
}

/// Why a message is not a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// The payload is not AMF this crate reads (the error names the byte, never
    /// a value).
    #[error("{0}")]
    Amf(AmfError),
    /// It reads, but does not begin with a name.
    #[error("the message does not begin with a command name")]
    NoName,
}

impl Command {
    /// The command of an AMF0 or AMF3 command message (types 20 and 17), or
    /// the values of a data message (types 18 and 15) read the same way, whose
    /// first string is the handler's name (`@setDataFrame`, `onMetaData`).
    ///
    /// # Errors
    ///
    /// [`CommandError`].
    pub fn parse(message: &Message, limits: &Limits) -> Result<Self, CommandError> {
        let values = match message.type_id {
            COMMAND_AMF3 | DATA_AMF3 => read_amf3_message(&message.payload, limits),
            COMMAND_AMF0 | DATA_AMF0 => read_items(&message.payload, limits),
            _ => return Err(CommandError::NoName),
        }
        .map_err(CommandError::Amf)?;
        Self::from_values(values).ok_or(CommandError::NoName)
    }

    /// The command a list of values is. A data message has no transaction: a
    /// second value that is not a number is an argument.
    #[must_use]
    pub fn from_values(values: Vec<AmfValue>) -> Option<Self> {
        let mut values = values.into_iter();
        let AmfValue::String(name) = values.next()? else {
            return None;
        };
        let rest: Vec<AmfValue> = values.collect();
        match rest.first() {
            Some(AmfValue::Number(transaction)) => {
                let transaction = if transaction.is_finite() { *transaction } else { 0.0 };
                Some(Self { name, transaction, args: rest.into_iter().skip(1).collect() })
            }
            _ => Some(Self { name, transaction: 0.0, args: rest }),
        }
    }

    /// The text argument after the command object (`args[1]`).
    fn name_arg(&self) -> Option<&str> {
        self.args.get(1)?.as_str()
    }
}

/// What a client puts in its `connect` object, bounded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectInfo {
    /// The application: `live`, `cam`, or `live?user=a&pass=b`.
    pub app: String,
    /// The URL it dialled.
    pub tc_url: String,
    /// What it calls itself: `FMLE/3.0 (compatible; Lavf...)`, `LNX 9,0,124,2`.
    pub flash_ver: String,
    /// The player it comes from (a web player's address).
    pub swf_url: String,
    /// The page that embeds it.
    pub page_url: String,
    /// 0 for AMF0, 3 for AMF3 (the answer echoes it).
    pub object_encoding: u8,
    /// The codecs it takes or sends (Enhanced RTMP's `fourCcList`), when it
    /// says any.
    pub four_cc_list: Option<Vec<String>>,
    /// Enhanced RTMP's `capsEx` flags.
    pub caps_ex: Option<u32>,
}

fn text(object: &AmfValue, key: &str) -> String {
    object.get(key).and_then(AmfValue::as_str).unwrap_or_default().chars().take(MAX_FIELD).collect()
}

impl ConnectInfo {
    /// Reads the command object of a `connect`.
    #[must_use]
    pub fn read(object: Option<&AmfValue>) -> Self {
        let Some(object) = object else {
            return Self::default();
        };
        let four_cc_list = match object.get("fourCcList") {
            Some(AmfValue::StrictArray(items)) => Some(
                items
                    .iter()
                    .filter_map(AmfValue::as_str)
                    .filter(|code| !code.is_empty() && code.len() <= MAX_FOUR_CC)
                    .take(MAX_FOUR_CCS)
                    .map(str::to_owned)
                    .collect(),
            ),
            // A single string is what some encoders send for one codec.
            Some(AmfValue::String(code)) if !code.is_empty() && code.len() <= MAX_FOUR_CC => Some(vec![code.clone()]),
            _ => None,
        };
        let caps_ex = object.get("capsEx").and_then(AmfValue::as_f64).and_then(whole);
        Self {
            app: text(object, "app"),
            tc_url: text(object, "tcUrl"),
            flash_ver: text(object, "flashVer"),
            swf_url: text(object, "swfUrl"),
            page_url: text(object, "pageUrl"),
            object_encoding: match object.get("objectEncoding").and_then(AmfValue::as_f64) {
                Some(n) if (n - 3.0).abs() < f64::EPSILON => 3,
                _ => 0,
            },
            four_cc_list,
            caps_ex,
        }
    }
}

/// An AMF number as the unsigned whole it carries, when it carries one.
fn whole(number: f64) -> Option<u32> {
    (number.is_finite() && number >= 0.0 && number <= f64::from(u32::MAX) && number.fract() == 0.0)
        // Checked above.
        .then_some(number as u32)
}

/// How the client announced a `publish`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishKind {
    /// `live`: what an encoder sends.
    Live,
    /// `record`: take it as live; nothing is recorded by this.
    Record,
    /// `append`: the same.
    Append,
}

/// What a client asks of a server, one variant a command.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// `connect`.
    Connect(ConnectInfo),
    /// `releaseStream`: an encoder frees the name before publishing.
    ReleaseStream(String),
    /// `FCPublish`: an encoder announces the name.
    FcPublish(String),
    /// `FCUnpublish`: it is done.
    FcUnpublish(String),
    /// `createStream`.
    CreateStream,
    /// `publish`: the stream key, with its query when it has one.
    Publish {
        /// The name, `cam` or `cam?user=a&pass=b`.
        key: String,
        /// `live`, `record`, `append`.
        kind: PublishKind,
    },
    /// `play`.
    Play {
        /// The name, with its query.
        key: String,
        /// Where to start.
        start: PlayStart,
        /// -1 to the end, 0 one frame, above a number of seconds.
        duration: f64,
        /// Whether to drop what plays now (default true).
        reset: bool,
    },
    /// `play2`: a stream switch, which a live server does not do.
    Play2,
    /// `seek`.
    Seek,
    /// `pause`: true pauses, false resumes.
    Pause(bool),
    /// `receiveAudio`.
    ReceiveAudio(bool),
    /// `receiveVideo`.
    ReceiveVideo(bool),
    /// `getStreamLength`.
    GetStreamLength,
    /// `deleteStream`: the message stream to end.
    DeleteStream(u32),
    /// `closeStream`: the message stream it came on.
    CloseStream,
    /// `_checkbandwidth` and `checkBandwidth`.
    CheckBandwidth,
    /// What a peer answers to a command of ours (`_result`, `_error`,
    /// `onStatus`, `onBWDone`...): nothing to do.
    Reply,
    /// A command no variant names; its name, cut to a short length.
    Other(String),
}

/// Where a `play` starts. The specification says -2 (a live stream if there
/// is one, else a recorded one), -1 (live only) and 0 and above (a recorded
/// stream from that second); FFmpeg writes its `rtmp_live` option in
/// milliseconds, -2000 and -1000, which every server takes for the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayStart {
    /// -2 and anything else below -1.
    Any,
    /// -1 and -1000.
    LiveOnly,
    /// A time in seconds: a live server serves it as [`PlayStart::Any`].
    Recorded(f64),
}

impl PlayStart {
    fn from_wire(number: f64) -> Self {
        if number == -1.0 || number == -1000.0 {
            Self::LiveOnly
        } else if number < 0.0 {
            Self::Any
        } else {
            Self::Recorded(number)
        }
    }
}

fn flag(value: Option<&AmfValue>, default: bool) -> bool {
    match value {
        Some(AmfValue::Boolean(on)) => *on,
        Some(AmfValue::Number(n)) => *n != 0.0,
        _ => default,
    }
}

fn number(value: Option<&AmfValue>, default: f64) -> f64 {
    value.and_then(AmfValue::as_f64).filter(|n| n.is_finite()).unwrap_or(default)
}

impl Request {
    /// What `command` asks. A command whose arguments are missing or of the
    /// wrong type reads as it would with an empty one (`publish` with no name
    /// has an empty key, which the session refuses by name).
    #[must_use]
    pub fn from_command(command: &Command) -> Self {
        let key = || command.name_arg().unwrap_or_default().to_owned();
        match command.name.as_str() {
            "connect" => Self::Connect(ConnectInfo::read(command.args.first())),
            "releaseStream" => Self::ReleaseStream(key()),
            "FCPublish" => Self::FcPublish(key()),
            "FCUnpublish" => Self::FcUnpublish(key()),
            "createStream" => Self::CreateStream,
            "publish" => Self::Publish {
                key: key(),
                kind: match command.args.get(2).and_then(AmfValue::as_str) {
                    Some("record") => PublishKind::Record,
                    Some("append") => PublishKind::Append,
                    _ => PublishKind::Live,
                },
            },
            "play" => Self::Play {
                key: key(),
                start: PlayStart::from_wire(number(command.args.get(2), -2.0)),
                duration: number(command.args.get(3), -1.0),
                reset: flag(command.args.get(4), true),
            },
            "play2" => Self::Play2,
            "seek" => Self::Seek,
            "pause" => Self::Pause(flag(command.args.get(1), true)),
            "receiveAudio" => Self::ReceiveAudio(flag(command.args.get(1), true)),
            "receiveVideo" => Self::ReceiveVideo(flag(command.args.get(1), true)),
            "getStreamLength" => Self::GetStreamLength,
            "deleteStream" => Self::DeleteStream(whole(number(command.args.get(1), 0.0)).unwrap_or(0)),
            "closeStream" => Self::CloseStream,
            "_checkbandwidth" | "checkBandwidth" => Self::CheckBandwidth,
            "_result" | "_error" | "onStatus" | "onBWDone" | "onFCPublish" | "onFCUnpublish" | "onBWCheck" => {
                Self::Reply
            }
            other => Self::Other(other.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect()),
        }
    }
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
