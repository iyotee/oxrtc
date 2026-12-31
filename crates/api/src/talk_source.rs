//! What a request asks to play on a camera (F12C2): the query of `POST
//! /api/ffmpeg` and the `src` of `POST /api/streams?dst=`, read into one
//! [`Wanted`]. Pure: no stream is looked at, no file is touched; the policy of
//! the inputs (which files, which addresses) is the player's, and a name that
//! is a stream of this server is resolved by the route.
//!
//! go2rtc 1.9.15 builds a `src` of its own spelling from the same query
//! (`file=x` is `ffmpeg:x#audio=auto#input=file`, `live=x` is
//! `ffmpeg:x#audio=auto`) and hands it to FFmpeg whole; here the input is one
//! argument at most and a fragment option never reaches a command line.

use std::time::Duration;

use oxrtc_core::tts::SpeechRequest;

use crate::playback::PlaybackPacing;

/// The longest input a request may name (the player's own bound is the same).
pub(crate) const MAX_INPUT_BYTES: usize = 4096;
/// The most a `volume=` may ask: four times the sound's level.
pub(crate) const MAX_VOLUME: f32 = 4.0;

/// Where a sound comes from, as a line's listing says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// `file=`, or a bare path or `#input=file`.
    File,
    /// `live=` or `url=`, a URL read as it comes.
    Live,
    /// A stream of this server (an intercom between cameras).
    Stream,
    /// `text=`: a phrase spoken (F12C3).
    Text,
}

impl Origin {
    /// The word a listing shows.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Live => "live",
            Self::Stream => "stream",
            Self::Text => "text",
        }
    }
}

/// What is to be played.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Input {
    /// A URL or a path: the player checks it against the policy.
    Address(String),
    /// A stream of this server, by name: the route turns it into this
    /// server's own RTSP address when it is one.
    Name(String),
    /// A phrase to say, its voice and language.
    Speech(SpeechRequest),
}

/// One request to play, read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Wanted {
    /// The sound.
    pub input: Input,
    /// Where it comes from.
    pub origin: Origin,
    /// At its own rate, or as it comes.
    pub pacing: PlaybackPacing,
    /// A gain, 0 to [`MAX_VOLUME`].
    pub volume: Option<f32>,
    /// A file again and again, until the longest duration.
    pub looped: bool,
    /// The longest to play, when the request bounds it.
    pub duration: Option<Duration>,
}

impl Wanted {
    fn new(input: Input, origin: Origin, pacing: PlaybackPacing) -> Self {
        Self { input, origin, pacing, volume: None, looped: false, duration: None }
    }
}

/// Why a request is refused (always a `400` with this text).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Refusal(pub String);

fn refuse<T>(reason: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(reason.into()))
}

/// The words of a value a request carries into the player: no control
/// character, no more than [`MAX_INPUT_BYTES`].
fn check_text(what: &str, value: &str) -> Result<(), Refusal> {
    if value.len() > MAX_INPUT_BYTES {
        return refuse(format!("{what}: more than {MAX_INPUT_BYTES} bytes"));
    }
    if value.chars().any(char::is_control) {
        return refuse(format!("{what}: a control character"));
    }
    Ok(())
}

/// A phrase to say. Every character a person writes is kept: the engine gets
/// the text in a file or a percent-encoded value, never on a command line
/// (go2rtc refuses a quote, `&`, `%` and `$` because it writes the phrase into
/// one).
fn speech(text: &str, voice: Option<&str>, lang: Option<&str>) -> Result<Wanted, Refusal> {
    let request =
        SpeechRequest { text: text.to_owned(), voice: voice.map(str::to_owned), lang: lang.map(str::to_owned) };
    request.check().map_err(Refusal)?;
    Ok(Wanted::new(Input::Speech(request), Origin::Text, PlaybackPacing::Auto))
}

/// `volume=`: a number from 0 to [`MAX_VOLUME`].
fn volume(value: &str) -> Result<f32, Refusal> {
    match value.trim().parse::<f32>() {
        Ok(v) if v.is_finite() && (0.0..=MAX_VOLUME).contains(&v) => Ok(v),
        _ => refuse(format!("volume: expected a number from 0 to {MAX_VOLUME}")),
    }
}

/// `duration=`: whole seconds, at least 1 (the line's own bound caps it).
fn duration(value: &str) -> Result<Duration, Refusal> {
    match value.trim().parse::<u64>() {
        Ok(s) if (1..=86_400).contains(&s) => Ok(Duration::from_secs(s)),
        _ => refuse("duration: expected whole seconds from 1 to 86400"),
    }
}

/// `loop=`: `1`/`true` or `0`/`false`.
fn flag(what: &str, value: &str) -> Result<bool, Refusal> {
    match value {
        "1" | "true" => Ok(true),
        "0" | "false" | "" => Ok(false),
        _ => refuse(format!("{what}: expected 1 or 0")),
    }
}

/// The fields of go2rtc's `POST /api/ffmpeg`, each the first occurrence of
/// its key: `file`, `live` (or `url`), `text` and `voice`, and oxrtc's
/// `lang`, `volume`, `loop` and `duration`. Which of the three sources is read is
/// go2rtc's order: file, then live, then text. `None` when none is given.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FfmpegFields<'a> {
    pub file: Option<&'a str>,
    pub live: Option<&'a str>,
    pub url: Option<&'a str>,
    pub text: Option<&'a str>,
    pub voice: Option<&'a str>,
    pub lang: Option<&'a str>,
    pub volume: Option<&'a str>,
    pub looped: Option<&'a str>,
    pub duration: Option<&'a str>,
}

/// What `POST /api/ffmpeg` plays. An empty value is no value (go2rtc reads
/// `file=` as absent), and nothing at all is a `400`.
pub(crate) fn from_ffmpeg(fields: FfmpegFields<'_>) -> Result<Wanted, Refusal> {
    fn present(value: Option<&str>) -> Option<&str> {
        value.filter(|v| !v.is_empty())
    }
    let mut wanted = if let Some(file) = present(fields.file) {
        check_text("file", file)?;
        Wanted::new(Input::Address(file.to_owned()), Origin::File, PlaybackPacing::Realtime)
    } else if let Some(live) = present(fields.live).or(present(fields.url)) {
        check_text("live", live)?;
        Wanted::new(Input::Address(live.to_owned()), Origin::Live, PlaybackPacing::Live)
    } else if let Some(text) = present(fields.text) {
        speech(text, present(fields.voice), present(fields.lang))?
    } else {
        return refuse("file, live or text is required");
    };
    if let Some(v) = present(fields.volume) {
        wanted.volume = Some(volume(v)?);
    }
    if let Some(v) = present(fields.looped) {
        wanted.looped = flag("loop", v)?;
    }
    if let Some(v) = present(fields.duration) {
        wanted.duration = Some(duration(v)?);
    }
    Ok(wanted)
}

/// The options of an `ffmpeg:` source after its first `#`, in go2rtc's
/// spelling: `audio=` takes any value (`pcma`, `auto`: the codec is always
/// the speaker's), `input=file` plays at the sound's own rate and `input=live`
/// as it comes; any other option or `input=` is refused, because go2rtc reads
/// them as pieces of a command line and nothing here does.
fn fragment(options: &str, wanted: &mut Wanted) -> Result<(), Refusal> {
    for option in options.split('#').filter(|o| !o.is_empty()) {
        let (key, value) = option.split_once('=').unwrap_or((option, ""));
        match (key, value) {
            ("audio", _) => {}
            ("input", "file") => wanted.pacing = PlaybackPacing::Realtime,
            ("input", "live") => wanted.pacing = PlaybackPacing::Live,
            ("input", _) => return refuse("#input=: only file and live are played"),
            ("volume", v) => wanted.volume = Some(volume(v)?),
            ("loop", v) => wanted.looped = flag("#loop", v)?,
            ("duration", v) => wanted.duration = Some(duration(v)?),
            _ => return refuse(format!("#{key}: not an option of a sound played on a camera")),
        }
    }
    Ok(())
}

/// What the `src` of `POST /api/streams?dst=<stream>&src=` plays: `ffmpeg:<input>#audio=..#input=file`
/// (go2rtc's spelling), a URL or a bare path, or the name of a stream of this
/// server (`is_stream` says whether one exists). `ffmpeg:tts?text=..` is a
/// spoken phrase.
pub(crate) fn from_source(src: &str, is_stream: impl Fn(&str) -> bool) -> Result<Wanted, Refusal> {
    check_text("src", src)?;
    let (body, options) = match src.strip_prefix("ffmpeg:") {
        Some(rest) => rest.split_once('#').map_or((rest, ""), |(body, options)| (body, options)),
        None => (src, ""),
    };
    if body.is_empty() {
        return refuse("src: nothing to play");
    }
    let mut wanted = if let Some(query) = body.strip_prefix("tts?") {
        let mut text = None;
        let mut voice = None;
        let mut lang = None;
        for (key, value) in form_urlencoded::parse(query.as_bytes()) {
            match key.as_ref() {
                "text" if text.is_none() => text = Some(value.into_owned()),
                "voice" if voice.is_none() => voice = Some(value.into_owned()),
                "lang" if lang.is_none() => lang = Some(value.into_owned()),
                _ => {}
            }
        }
        let Some(text) = text.filter(|t| !t.is_empty()) else { return refuse("src: tts needs text=") };
        speech(&text, voice.as_deref().filter(|v| !v.is_empty()), lang.as_deref().filter(|l| !l.is_empty()))?
    } else if is_stream(body) {
        Wanted::new(Input::Name(body.to_owned()), Origin::Stream, PlaybackPacing::Live)
    } else if body.contains("://") {
        Wanted::new(Input::Address(body.to_owned()), Origin::Live, PlaybackPacing::Auto)
    } else {
        Wanted::new(Input::Address(body.to_owned()), Origin::File, PlaybackPacing::Auto)
    };
    fragment(options, &mut wanted)?;
    Ok(wanted)
}

#[cfg(test)]
#[path = "talk_source_tests.rs"]
mod tests;
