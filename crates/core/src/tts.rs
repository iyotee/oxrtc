//! Speech (F12C3, D262): what a text to speech engine is, the checks every
//! text, voice and language of a request pass before one sees them, and the
//! small cache of phrases already said.
//!
//! An engine answers with one audio file (WAV, MP3, Ogg: whatever the player
//! reads) in memory. The server's engines are FFmpeg's `flite` filter and an
//! HTTP engine of the operator's; a Wyoming voice implements the same trait.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use bytes::Bytes;
use thiserror::Error;

use crate::{BoxFuture, CancellationToken};

/// The most characters a phrase may have.
pub const MAX_TEXT_CHARS: usize = 1000;
/// The most bytes a voice's name may have.
pub const MAX_VOICE_BYTES: usize = 128;
/// The most bytes a language tag may have.
pub const MAX_LANG_BYTES: usize = 35;
/// The most bytes of audio one phrase may make.
pub const MAX_SPEECH_BYTES: usize = 8 * 1024 * 1024;
/// The phrases kept.
pub const CACHE_ENTRIES: usize = 16;
/// The most bytes of audio the kept phrases hold together.
pub const CACHE_BYTES: usize = 2 * 1024 * 1024;

/// One phrase to say. A request chooses these three and nothing else: the
/// engine, its address and its secrets are the configuration file's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpeechRequest {
    /// What to say.
    pub text: String,
    /// The voice, when one is named.
    pub voice: Option<String>,
    /// The language tag, when one is named.
    pub lang: Option<String>,
}

impl SpeechRequest {
    /// Checks the three values.
    ///
    /// # Errors
    ///
    /// Why one is not spoken: a sentence naming it.
    pub fn check(&self) -> Result<(), String> {
        check_text(&self.text)?;
        if let Some(voice) = &self.voice {
            check_voice(voice)?;
        }
        if let Some(lang) = &self.lang {
            check_lang(lang)?;
        }
        Ok(())
    }
}

/// A phrase: not blank, [`MAX_TEXT_CHARS`] characters at most, no control
/// character but the line breaks and the tab. Every other character is
/// spoken as it is: no engine is given the text on a command line or inside
/// the syntax of a filter.
///
/// # Errors
///
/// Why it is not spoken.
pub fn check_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("text: nothing to say".to_owned());
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!("text: more than {MAX_TEXT_CHARS} characters"));
    }
    if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err("text: a control character".to_owned());
    }
    Ok(())
}

/// A voice's name: a token (`slt`, `en_US-lessac-medium`, `tts.piper:amy`),
/// [`MAX_VOICE_BYTES`] at most.
///
/// # Errors
///
/// Why it is not a voice.
pub fn check_voice(voice: &str) -> Result<(), String> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'+' | b'-' | b' ');
    let edge = |b: Option<u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    if voice.len() > MAX_VOICE_BYTES
        || !voice.bytes().all(allowed)
        || !edge(voice.bytes().next())
        || voice.ends_with(' ')
    {
        return Err(format!("voice: a name of letters, digits, spaces and _.:+- ({MAX_VOICE_BYTES} bytes at most)"));
    }
    Ok(())
}

/// A language tag (`en`, `fr-CH`, `zh_Hant`).
///
/// # Errors
///
/// Why it is not one.
pub fn check_lang(lang: &str) -> Result<(), String> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    if lang.is_empty()
        || lang.len() > MAX_LANG_BYTES
        || !lang.bytes().all(allowed)
        || !lang.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
    {
        return Err(format!("lang: a language tag such as en or fr-CH ({MAX_LANG_BYTES} bytes at most)"));
    }
    Ok(())
}

/// Why a phrase was not said.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TtsError {
    /// There is no engine that can say it (the text names what to set).
    #[error("{0}")]
    Unavailable(String),
    /// The request asks what the engine does not have (a voice, a language).
    #[error("{0}")]
    Invalid(String),
    /// Every slot is taken.
    #[error("{0}")]
    Busy(String),
    /// The engine failed, took too long or said too much.
    #[error("{0}")]
    Failed(String),
}

/// A text to speech engine.
pub trait TtsEngine: Send + Sync + 'static {
    /// A short name of the engine, part of a kept phrase's key.
    fn name(&self) -> &'static str;

    /// One audio file that says `request`, [`MAX_SPEECH_BYTES`] at most. Ends
    /// with an error when `cancel` does.
    fn synthesize(
        &self,
        request: SpeechRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<Bytes, TtsError>>;
}

/// The key of a kept phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    engine: &'static str,
    request: SpeechRequest,
}

/// The phrases already said, the least recently used one forgotten first:
/// [`CACHE_ENTRIES`] of them and [`CACHE_BYTES`] of audio at most, so that a
/// doorbell's announcement is said at once the second time.
#[derive(Debug, Default)]
pub struct PhraseCache {
    /// Oldest first.
    entries: Mutex<VecDeque<(Key, Bytes)>>,
}

impl PhraseCache {
    /// The audio kept for `request` said by `engine`.
    #[must_use]
    pub fn get(&self, engine: &'static str, request: &SpeechRequest) -> Option<Bytes> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let at = entries.iter().position(|(key, _)| key.engine == engine && key.request == *request)?;
        let entry = entries.remove(at)?;
        let audio = entry.1.clone();
        entries.push_back(entry);
        Some(audio)
    }

    /// Keeps `audio`; one larger than the whole cache is not kept.
    pub fn put(&self, engine: &'static str, request: SpeechRequest, audio: Bytes) {
        if audio.len() > CACHE_BYTES {
            return;
        }
        let key = Key { engine, request };
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|(kept, _)| *kept != key);
        entries.push_back((key, audio));
        while entries.len() > CACHE_ENTRIES || entries.iter().map(|(_, a)| a.len()).sum::<usize>() > CACHE_BYTES {
            entries.pop_front();
        }
    }

    /// Phrases kept now.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Whether nothing is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
#[path = "tts_tests.rs"]
mod tests;
