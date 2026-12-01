//! Opening a line to a stream's speaker: which source, which format, who
//! holds the speaker.
//!
//! The decisions, each measured on go2rtc 1.9.15 and written in D61:
//!
//! - the first source of the stream, in its order, whose speaker takes a
//!   format the input can be (go2rtc: the stream's first producer that is
//!   also a consumer); a source that has no speaker, or none the input fits,
//!   or cannot be reached, is passed over for the next;
//! - one line per source: a newer one replaces the older (`takeover=replace`,
//!   go2rtc's play stops the previous playback) or is refused (`refuse`);
//! - a line is a session of its own, never the session that reads the camera.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::hub::Hub;
use crate::info::TalkState;
use crate::limits::Limits;
use crate::select::{MAX_ALIAS_DEPTH, MAX_ALIAS_VISITS};
use crate::slot::Slot;
use crate::stream::{ConsumerStats, ConsumerTag, Source, Stream};
use crate::talk::{ConverterStats, TalkAdapter, TalkError, TalkFormat, TalkKind, TalkLimits, TalkWant, Talker};
use crate::talk_handle::TalkHandle;
use crate::talk_line::TalkLine;
use crate::talk_seat::{Claim, Ending, Lease, TalkInfo};
use crate::talk_task::{Session, Task};

/// One source of a stream that has a speaker.
#[derive(Clone)]
pub struct TalkSource {
    /// The source's position in the stream (an alias: its own, not the
    /// position in the stream it names).
    pub index: usize,
    /// The source, redacted.
    pub source: String,
    /// Its speaker.
    pub talker: Arc<dyn Talker>,
    slot: Arc<Slot>,
}

impl std::fmt::Debug for TalkSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkSource").field("index", &self.index).field("source", &self.source).finish_non_exhaustive()
    }
}

/// What one source's speaker takes, or why it takes nothing.
#[derive(Debug, Clone)]
pub struct TalkProbe {
    /// The source's position in the stream.
    pub index: usize,
    /// The source, redacted.
    pub source: String,
    /// Its formats in its order of preference, or why there are none.
    pub formats: Result<Vec<TalkFormat>, TalkError>,
}

fn collect(stream: &Stream, owner: Option<usize>, depth: usize, visits: &mut usize, out: &mut Vec<TalkSource>) {
    for (index, source) in stream.sources().iter().enumerate() {
        *visits += 1;
        if *visits > MAX_ALIAS_VISITS {
            return;
        }
        let index = owner.unwrap_or(index);
        match source {
            Source::Slot(slot) => {
                if let Some(talker) = slot.talker() {
                    out.push(TalkSource { index, source: slot.spec.redacted(), talker, slot: slot.clone() });
                }
            }
            Source::Alias { alias, .. } => {
                if depth >= MAX_ALIAS_DEPTH {
                    continue;
                }
                if let Some(target) = stream.hub().and_then(|hub| hub.get(alias.target())) {
                    collect(&target, Some(index), depth + 1, visits, out);
                }
            }
        }
    }
}

/// The format the line is made in: the speaker's, the input's, and whether a
/// converter is needed. A pass-through (the speaker's own sound) is preferred
/// to a conversion whatever the speaker's order, then the speaker's order.
fn choose(
    want: &TalkWant,
    speaker: &[TalkFormat],
    adapter: Option<&Arc<dyn TalkAdapter>>,
) -> Option<(TalkFormat, TalkFormat, bool)> {
    if want.inputs.is_empty() {
        return speaker.first().map(|s| (s.clone(), s.clone(), false));
    }
    for s in speaker {
        if let Some(i) = want.inputs.iter().find(|i| i.same_sound(s)) {
            return Some((s.clone(), i.clone(), false));
        }
    }
    let adapter = adapter?;
    for s in speaker {
        if let Some(i) = want.inputs.iter().find(|i| adapter.accepts(i, s)) {
            return Some((s.clone(), i.clone(), true));
        }
    }
    None
}

fn named_talk(tag: ConsumerTag) -> ConsumerTag {
    if tag.kind == "talk" || tag.kind.starts_with("talk/") {
        tag
    } else {
        ConsumerTag { kind: format!("talk/{}", tag.kind), ..tag }
    }
}

impl Stream {
    /// Its sources that have a speaker, in the stream's order. A source that
    /// is an alias of another stream brings that stream's speakers (the
    /// aliases a hub follows, [`MAX_ALIAS_DEPTH`] deep).
    pub fn talkers(&self) -> Vec<TalkSource> {
        let mut out = Vec::new();
        collect(self, None, 0, &mut 0, &mut out);
        out
    }

    /// What each speaker of the stream takes, in the stream's order: the
    /// probe link's answer and the browser's codec choice. Cached per source.
    pub async fn talk_formats(self: &Arc<Self>, cancel: CancellationToken) -> Vec<TalkProbe> {
        let Some(hub) = self.hub() else { return Vec::new() };
        let limits = hub.limits().talk.clone();
        let probes = self.talkers().into_iter().map(|t| {
            let (limits, cancel) = (limits.clone(), cancel.clone());
            async move {
                let formats = t.slot.talk.formats(&t.talker, &limits, &cancel).await;
                TalkProbe { index: t.index, source: t.source, formats }
            }
        });
        futures_util::future::join_all(probes).await
    }

    /// Opens a line to the first speaker of the stream that takes a format
    /// the input can be ([`TalkWant`]) and returns the handle that accepts the
    /// input's frames. A source with no speaker, none the input fits, or one
    /// that cannot be reached is passed over for the next; when none opens,
    /// the error that says most (a refused login, a busy speaker, an
    /// unreachable one, then the formats that do not match, then that there is
    /// no speaker). The line is a consumer of kind `talk/<origin>`.
    pub async fn open_talk(self: &Arc<Self>, want: TalkWant, tag: ConsumerTag) -> Result<TalkHandle, TalkError> {
        let hub = self.hub().ok_or(TalkError::Stopped)?;
        let limits = hub.limits().talk.clone();
        if limits.max_total == 0 {
            return Err(TalkError::Unsupported("talk is turned off".to_owned()));
        }
        if self.is_closed() {
            return Err(TalkError::Stopped);
        }
        let candidates: Vec<TalkSource> =
            self.talkers().into_iter().filter(|t| want.source.is_none_or(|index| index == t.index)).collect();
        if candidates.is_empty() {
            return Err(TalkError::NoSpeaker(format!("no source of {} has a speaker", self.name())));
        }
        let tag = named_talk(tag);
        let mut errors = Vec::new();
        for candidate in candidates {
            match self.open_one(&hub, &limits, &want, &tag, &candidate).await {
                Ok(handle) => return Ok(handle),
                Err(error @ (TalkError::Limit(_) | TalkError::Stopped)) => return Err(error),
                Err(error) => errors.push(error),
            }
        }
        Err(most_useful(errors, &want))
    }

    async fn open_one(
        self: &Arc<Self>,
        hub: &Arc<Hub>,
        limits: &TalkLimits,
        want: &TalkWant,
        tag: &ConsumerTag,
        candidate: &TalkSource,
    ) -> Result<TalkHandle, TalkError> {
        let ending = Ending::new();
        let formats = candidate.slot.talk.formats(&candidate.talker, limits, &ending.token).await?;
        let adapter = hub.talk_adapter();
        let Some((speaker, input, convert)) = choose(want, &formats, adapter) else {
            return Err(TalkError::NoFormat {
                speaker: formats.iter().map(TalkFormat::name).collect(),
                input: want.inputs.iter().map(TalkFormat::name).collect(),
            });
        };
        let takeover = want.takeover.unwrap_or(limits.takeover);
        let claim = Claim::take(hub, &candidate.slot, &ending, takeover, limits.max_total)?;
        let info = Arc::new(TalkInfo {
            source: candidate.source.clone(),
            input: input.name(),
            speaker: speaker.name(),
            state: AtomicU8::new(TalkState::Opening as u8),
            input_stats: Arc::new(ConsumerStats::default()),
            out: Arc::new(ConsumerStats::default()),
            converter: Mutex::new(ConverterStats::default()),
        });
        let registration = self.register_talk(tag.clone(), info.clone());
        let lease = Arc::new(Lease { claim: Mutex::new(Some(claim)), registration: Mutex::new(Some(registration)) });
        let converter = match (convert, adapter) {
            (true, Some(adapter)) => Some(adapter.converter(&input, &speaker)?),
            _ => None,
        };
        let session = Session::open(&candidate.talker, &speaker, limits, &info, &ending, &self.closed).await?;
        info.set(TalkState::Open);
        let (input_line, input_rx) = TalkLine::channel_counted(limits.queue, info.input_stats.clone());
        let max = match want.kind {
            TalkKind::Live => limits.max_duration_live,
            TalkKind::Playback => limits.max_duration_play,
        };
        let task = Task {
            talker: candidate.talker.clone(),
            speaker_format: speaker.clone(),
            adapter: adapter.cloned().filter(|_| convert),
            input_format: input.clone(),
            limits: limits.clone(),
            input: input_rx,
            session: Some(session.with_converter(converter)),
            info: info.clone(),
            ending: ending.clone(),
            closed: self.closed.clone(),
            lease: lease.clone(),
            max_duration: max,
            source: candidate.source.clone(),
            stream: self.name().to_owned(),
        };
        tokio::spawn(task.run());
        Ok(TalkHandle::new(input_line, ending, info, lease, input, speaker))
    }
}

/// The error that says most about why no source opened.
fn most_useful(errors: Vec<TalkError>, want: &TalkWant) -> TalkError {
    let rank = |e: &TalkError| match e {
        TalkError::Auth => 0,
        TalkError::Busy(_) | TalkError::Declined(_) => 1,
        TalkError::Unreachable(_) | TalkError::TimedOut(_) => 2,
        TalkError::Unsupported(_) => 3,
        TalkError::NoFormat { .. } => 4,
        _ => 5,
    };
    let mut speaker = Vec::new();
    for error in &errors {
        if let TalkError::NoFormat { speaker: names, .. } = error {
            speaker.extend(names.iter().cloned());
        }
    }
    let best = errors.into_iter().min_by_key(rank);
    match best {
        Some(TalkError::NoFormat { .. }) => {
            TalkError::NoFormat { speaker, input: want.inputs.iter().map(TalkFormat::name).collect() }
        }
        Some(error) => error,
        None => TalkError::NoSpeaker("no speaker".to_owned()),
    }
}

impl Hub {
    /// Sets what turns an input into a speaker's format, once: a later call is
    /// ignored and returns `false` ([`crate::talk::TalkAdapter`]).
    pub fn set_talk_adapter(&self, adapter: Arc<dyn TalkAdapter>) -> bool {
        self.talk.adapter.set(adapter).is_ok()
    }

    /// What turns an input into a speaker's format, when one was set.
    pub fn talk_adapter(&self) -> Option<&Arc<dyn TalkAdapter>> {
        self.talk.adapter.get()
    }

    /// Talk lines open or opening now, in the whole hub.
    pub fn talk_lines(&self) -> usize {
        self.talk.active.load(Ordering::SeqCst)
    }
}

impl Limits {
    /// The same limits with `talk` replaced.
    #[must_use]
    pub fn with_talk(mut self, talk: TalkLimits) -> Self {
        self.talk = talk;
        self
    }
}
