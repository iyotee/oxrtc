//! The harness of the `talk_query` fuzz target (F12C2): the query string of
//! `POST /api/ffmpeg`, and the `src` of `POST /api/streams?dst=`.

use std::time::Duration;

use axum::http::Uri;

use crate::routes::Query;
use crate::talk_source::{FfmpegFields, Input, MAX_INPUT_BYTES, MAX_VOLUME, Wanted, from_ffmpeg, from_source};

/// Whether a text a request carries into the player is clean.
fn clean(what: &str, text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err(format!("{what}: an empty input accepted"));
    }
    if text.len() > MAX_INPUT_BYTES {
        return Err(format!("{what}: {} bytes accepted", text.len()));
    }
    if text.chars().any(char::is_control) {
        return Err(format!("{what}: a control character accepted in {text:?}"));
    }
    Ok(())
}

/// What an accepted request holds to: one clean input, a gain from 0 to 4, a
/// duration of 1 s to a day, a phrase without go2rtc's refused characters.
fn check(wanted: &Wanted) -> Result<(), String> {
    match &wanted.input {
        Input::Address(text) | Input::Name(text) => clean("input", text)?,
        Input::Speech { text, voice } => {
            clean("text", text)?;
            if text.contains(['\'', '"', '&', '%', '$']) {
                return Err(format!("a phrase with a refused character accepted: {text:?}"));
            }
            if let Some(voice) = voice {
                clean("voice", voice)?;
            }
        }
    }
    if let Some(volume) = wanted.volume
        && (!volume.is_finite() || !(0.0..=MAX_VOLUME).contains(&volume))
    {
        return Err(format!("a volume of {volume} accepted"));
    }
    if let Some(duration) = wanted.duration
        && !(Duration::from_secs(1)..=Duration::from_secs(86_400)).contains(&duration)
    {
        return Err(format!("a duration of {duration:?} accepted"));
    }
    Ok(())
}

/// A query string (any bytes after the `?`) and the same bytes as a `src`:
/// each is refused or read into one request that holds [`check`]'s rules, the
/// same one twice, and nothing panics.
pub fn talk_query(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    if let Ok(uri) = format!("/api/ffmpeg?{text}").parse::<Uri>()
        && let Ok(query) = Query::of(&uri)
    {
        let fields = || FfmpegFields {
            file: query.first("file"),
            live: query.first("live"),
            url: query.first("url"),
            text: query.first("text"),
            voice: query.first("voice"),
            volume: query.first("volume"),
            looped: query.first("loop"),
            duration: query.first("duration"),
        };
        if let Ok(wanted) = from_ffmpeg(fields()) {
            check(&wanted)?;
            if from_ffmpeg(fields()).as_ref() != Ok(&wanted) {
                return Err("two readings of one query differ".to_owned());
            }
        }
    }
    let known = |name: &str| name.len().is_multiple_of(3);
    if let Ok(wanted) = from_source(text, known) {
        check(&wanted)?;
        if from_source(text, known).as_ref() != Ok(&wanted) {
            return Err("two readings of one source differ".to_owned());
        }
        if text.starts_with("ffmpeg:")
            && let Input::Address(address) | Input::Name(address) = &wanted.input
            && !text.contains("tts?")
            && address.contains("#audio")
        {
            return Err(format!("an option reached the input: {address:?}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_harness_accepts_what_the_routes_accept_and_nothing_trips_it() {
        for text in [
            "dst=cam&file=beep.wav&volume=2&loop=1&duration=30",
            "dst=cam&live=rtsp%3A%2F%2Fnas%2Fx",
            "dst=cam&text=hello&voice=en",
            "dst=cam&text=it%27s",
            "ffmpeg:beep.wav#audio=pcma#input=file",
            "ffmpeg:tts?text=hi#audio=auto",
            "file=%00",
            "volume=nan&file=a",
            "",
            "&&&===",
        ] {
            assert_eq!(talk_query(text.as_bytes()), Ok(()), "{text}");
        }
    }
}
