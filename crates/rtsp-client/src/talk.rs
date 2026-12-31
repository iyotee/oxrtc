//! A camera's speaker over RTSP: ONVIF's backchannel (Streaming Specification
//! 5.3), the speaker of the source `rtsp://...` (F12A3).
//!
//! The speaker is a session of its own, opened on demand beside the one that
//! reads the camera and never through it: opening a line costs the viewers of
//! the camera nothing (go2rtc closes the reading session and opens it again,
//! and every viewer sees the gap). [`RtspTalker`] answers the core's two
//! questions: what the camera's backchannel takes (one DESCRIBE that asks for
//! it) and a line in one of those formats (DESCRIBE, SETUP of the sending
//! stream only, PLAY, then the frames the core queues, `talk_session.rs`). A
//! line opened right after the question goes on with the question's session.
//!
//! The camera's own answers are the taxonomy of [`TalkError`]: a camera that
//! does not know the feature (551) or has no speaker line is
//! [`TalkError::NoSpeaker`], which the core remembers (`talk.negative_cache`),
//! so that it is not dialled again at every request; refused credentials are
//! [`TalkError::Auth`] and feed the same memory as the reading session's
//! (`talk_gate.rs`); a camera past its session limit (453, 461) or in
//! trouble (5xx) is [`TalkError::Busy`].

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, CodecParams, G726Packing, SourceError, TalkError, TalkFormat, TalkLine,
    TalkOpen, Talker,
};
use retina::client::{Connector, Described, Session, SessionGroup, SessionOptions, Stream, StreamDirection};
use tokio::time::timeout;
use tracing::debug;

use crate::codec::classify;
use crate::driver::{common_options, settle};
use crate::stale::StaleWait;
use crate::talk_gate::AuthGate;
use crate::target::CameraTarget;
use crate::transport::Wire;

/// Most sending lines of a camera's answer that are read: more is not a
/// camera (THREAT_MODEL, F12A3).
pub(crate) const MAX_LINES: usize = 8;

/// Longest `a=fmtp` value a line may carry and still be read.
pub(crate) const MAX_FMTP_BYTES: usize = 512;

/// How long the session of a question about the formats is kept for the line
/// that usually follows it at once (`talk_open.rs` asks, then opens).
pub(crate) const PROBE_KEPT: Duration = Duration::from_millis(250);

/// Statuses a camera answers to a DESCRIBE that names a feature it does not
/// know or a method it does not do: 551 is RFC 2326's own for it, the others
/// are what the cameras that choke on `Require` say (go2rtc's files carry
/// `#backchannel=0` for them).
const NO_FEATURE: [u16; 6] = [400, 405, 406, 415, 501, 551];

/// A camera's speaker: a handle on what its sessions share, which the futures
/// the core is given own.
pub(crate) struct RtspTalker(Arc<Speaker>);

/// What the speaker's sessions share.
pub(crate) struct Speaker {
    pub(crate) target: Arc<CameraTarget>,
    /// The source, redacted: what the logs name.
    pub(crate) label: String,
    user_agent: String,
    connector: Option<Arc<dyn Connector>>,
    pub(crate) gate: Arc<AuthGate>,
    /// Tracks this speaker's torn-down sessions across lines.
    group: Arc<SessionGroup>,
    stale_wait: StaleWait,
    /// The session of the last question about the formats, and its number.
    probed: Mutex<(u64, Option<Session<Described>>)>,
}

impl RtspTalker {
    pub(crate) fn new(
        target: Arc<CameraTarget>,
        label: String,
        user_agent: String,
        connector: Option<Arc<dyn Connector>>,
        gate: Arc<AuthGate>,
    ) -> Self {
        Self(Arc::new(Speaker::new(target, label, user_agent, connector, gate)))
    }
}

impl Speaker {
    fn new(
        target: Arc<CameraTarget>,
        label: String,
        user_agent: String,
        connector: Option<Arc<dyn Connector>>,
        gate: Arc<AuthGate>,
    ) -> Self {
        Self {
            target,
            label,
            user_agent,
            connector,
            gate,
            group: Arc::new(SessionGroup::default()),
            stale_wait: StaleWait::default(),
            probed: Mutex::default(),
        }
    }

    fn options(&self) -> SessionOptions {
        let options = common_options(&self.target, &self.user_agent, &self.group, Wire::Tcp).backchannel(true);
        match &self.connector {
            Some(connector) => options.connector(connector.clone()),
            None => options,
        }
    }

    /// Keeps a question's session for [`PROBE_KEPT`]. A server such as go2rtc
    /// 1.9.15 has started its speaker for the question, and stops it a moment
    /// after the connection closed: a line that dials again in between is
    /// accepted and stays silent. Going on with the same session has no such
    /// moment, and asks the camera once instead of twice.
    fn keep(self: &Arc<Self>, session: Session<Described>) {
        let number = {
            let mut probed = self.probed.lock().unwrap_or_else(PoisonError::into_inner);
            *probed = (probed.0.wrapping_add(1), Some(session));
            probed.0
        };
        let speaker = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(PROBE_KEPT).await;
            let mut probed = speaker.probed.lock().unwrap_or_else(PoisonError::into_inner);
            if probed.0 == number {
                probed.1 = None;
            }
        });
    }

    /// The session of a question asked a moment ago, for a line to go on with.
    pub(crate) fn kept(&self) -> Option<Session<Described>> {
        self.probed.lock().unwrap_or_else(PoisonError::into_inner).1.take()
    }

    /// The camera's DESCRIBE answer to a request for its backchannel.
    pub(crate) async fn describe(&self) -> Result<Session<Described>, TalkError> {
        if let Some(left) = self.gate.closed_for() {
            debug!(source = %self.label, "credentials refused a moment ago; not asking for {} s", left.as_secs());
            return Err(TalkError::Auth);
        }
        let shortened = settle(&self.label, &self.group, &self.stale_wait).await;
        let result = self.step("DESCRIBE", Session::describe(self.target.url.clone(), self.options())).await;
        if result.is_err() && shortened {
            self.stale_wait.connection_failed();
        }
        result
    }

    /// Bounds one step by the source's `#talk_timeout` and classifies its error.
    pub(crate) async fn step<T>(
        &self,
        what: &str,
        step: impl std::future::Future<Output = Result<T, retina::Error>>,
    ) -> Result<T, TalkError> {
        let limit = self.target.talk.timeout;
        match timeout(limit, step).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => {
                debug!(source = %self.label, %error, "the speaker's {what} failed");
                let error = talk_error(what, &error);
                if error == TalkError::Auth {
                    self.gate.refused();
                }
                Err(error)
            }
            Err(_) => Err(TalkError::Unreachable(format!("no answer to {what} within {} s", limit.as_secs()))),
        }
    }

    /// What the camera's backchannel takes, in the camera's order, limited to
    /// `#talk_format` when the source says one.
    async fn probe(self: &Arc<Self>) -> Result<Vec<TalkFormat>, TalkError> {
        let session = self.describe().await?;
        let lines = lines_of(session.streams());
        let formats: Vec<TalkFormat> = lines
            .into_iter()
            .map(|(_, format)| format)
            .filter(|format| self.target.talk.format.as_ref().is_none_or(|only| only.same_sound(format)))
            .collect();
        if formats.is_empty() {
            return Err(TalkError::NoSpeaker(match &self.target.talk.format {
                Some(only) => format!("the camera has no speaker line in {only} (#talk_format)"),
                None => "the camera has no speaker (no sendonly audio line in its answer)".to_owned(),
            }));
        }
        self.keep(session);
        Ok(formats)
    }
}

impl Talker for RtspTalker {
    fn formats(&self, cancel: CancellationToken) -> BoxFuture<'static, Result<Vec<TalkFormat>, TalkError>> {
        let talker = self.0.clone();
        Box::pin(async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(TalkError::Stopped),
                formats = talker.probe() => formats,
            }
        })
    }

    fn open(&self, format: TalkFormat, open: TalkOpen) -> BoxFuture<'static, Result<TalkLine, TalkError>> {
        let talker = self.0.clone();
        Box::pin(async move { crate::talk_session::open(talker, format, open).await })
    }
}

/// The speaker's lines of a camera's answer: for each `a=sendonly` audio
/// stream retina found (the first format it offers: choosing among several is
/// F12A4's), its index and what it takes, in the camera's order. Capped at
/// [`MAX_LINES`] lines; a line whose `a=fmtp` is over [`MAX_FMTP_BYTES`] is a
/// hostile one and is left out.
pub(crate) fn lines_of(streams: &[Stream]) -> Vec<(usize, TalkFormat)> {
    streams
        .iter()
        .enumerate()
        .filter(|(_, stream)| stream.direction() == StreamDirection::Sending && stream.media() == "audio")
        .take(MAX_LINES)
        .filter_map(|(index, stream)| Some((index, format_of(stream)?)))
        .collect()
}

/// What a sending stream takes, or `None` when its codec is not one the core
/// carries or its parameters are out of bounds.
fn format_of(stream: &Stream) -> Option<TalkFormat> {
    let fmtp = stream.format_specific_params().unwrap_or_default();
    if fmtp.len() > MAX_FMTP_BYTES {
        return None;
    }
    // What `TalkFormat::parse` reads back: a listing names a format by it.
    let clock_rate = stream.clock_rate_hz();
    if !(1..=192_000).contains(&clock_rate) {
        return None;
    }
    let (codec, params) = codec_of(stream.encoding_name(), stream.rtp_payload_type(), fmtp)?;
    let channels = stream.channels().map_or(1, std::num::NonZeroU16::get);
    if channels > 8 {
        return None;
    }
    Some(TalkFormat::new(codec, clock_rate, channels).with_params(params))
}

/// The core codec of an encoding name (lower case) or, with none, of a static
/// payload type, and what its `a=fmtp` says of it.
fn codec_of(encoding: &str, payload_type: u8, fmtp: &str) -> Option<(Codec, CodecParams)> {
    let none = |codec| Some((codec, CodecParams::None));
    match encoding {
        "" => match payload_type {
            0 => none(Codec::Pcmu),
            8 => none(Codec::Pcma),
            9 => none(Codec::G722),
            10 | 11 => none(Codec::L16),
            _ => None,
        },
        "g722" => none(Codec::G722),
        "mpeg4-generic" | "mp4a-latm" => {
            let config = fmtp.split(';').find_map(|part| part.trim().strip_prefix("config="))?;
            Some((Codec::Aac, CodecParams::Aac { config: hex(config)?.into() }))
        }
        name if name.starts_with("g726-") => g726(name.strip_prefix("g726-")?, G726Packing::Rfc3551),
        name if name.starts_with("aal2-g726-") => g726(name.strip_prefix("aal2-g726-")?, G726Packing::Aal2),
        name => crate::codec_table::by_encoding("audio", name)
            .filter(|codec| matches!(codec, Codec::Pcma | Codec::Pcmu | Codec::Opus | Codec::L16))
            .and_then(none),
    }
}

/// `G726-32`'s bit rate in kbit/s as the bits per sample the core says it in.
fn g726(kbits: &str, packing: G726Packing) -> Option<(Codec, CodecParams)> {
    let bits = match kbits {
        "16" => 2,
        "24" => 3,
        "32" => 4,
        "40" => 5,
        _ => return None,
    };
    Some((Codec::G726, CodecParams::g726(bits, packing).ok()?))
}

/// The bytes of a hexadecimal text of at most [`MAX_FMTP_BYTES`] characters.
fn hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) || text.len() > MAX_FMTP_BYTES {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |b: u8| char::from(b).to_digit(16);
            u8::try_from(digit(*pair.first()?)? * 16 + digit(*pair.get(1)?)?).ok()
        })
        .collect()
}

/// How a camera's answer to one of the speaker's requests is told to the core.
/// The text never carries an address with a credential: retina's messages name
/// the request and the status, and the URL it was given has no user
/// information.
pub(crate) fn talk_error(what: &str, error: &retina::Error) -> TalkError {
    let status = error.status_code();
    match (what, status) {
        // The camera does not know the feature: it has no speaker.
        ("DESCRIBE", Some(code)) if NO_FEATURE.contains(&code) => {
            TalkError::NoSpeaker(format!("the camera answered {code} to the request for its backchannel"))
        }
        (_, Some(403)) => TalkError::Declined("403 forbidden: the camera's user may not use its speaker".to_owned()),
        _ => match classify(status, &error.to_string()) {
            SourceError::Auth => TalkError::Auth,
            SourceError::Busy(why) => TalkError::Busy(why),
            SourceError::Unreachable(why) => TalkError::Unreachable(why),
            SourceError::Unsupported(why) => TalkError::Unsupported(why),
            other => TalkError::Declined(other.to_string()),
        },
    }
}

#[cfg(test)]
#[path = "talk_tests.rs"]
mod tests;
