//! Speech by FFmpeg's `flite` filter (F12C3, D262): go2rtc's engine, without
//! its command line.
//!
//! go2rtc writes the phrase into the filter's own syntax
//! (`flite=text='...'`) and so refuses every phrase with a quote, `&`, `%` or
//! `$`. Here the phrase is the content of a private file of this process
//! (`flite=textfile=<name>`, run in that directory), so no character of it is
//! ever read as syntax: an apostrophe is spoken. The voice is one of the names
//! FFmpeg lists (`flite=list_voices=1`), asked once. One process per phrase,
//! counted in `ffmpeg.max_processes`, confined as the others, killed at its
//! deadline, its output capped.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::tts::{MAX_SPEECH_BYTES, SpeechRequest, TtsEngine, TtsError};
use oxrtc_core::{BoxFuture, CancellationToken};
use tokio::io::AsyncReadExt;
use tokio::sync::OnceCell;

use crate::caps::probe::CapsProbe;
use crate::limiter::Limiter;
use crate::process::{Launch, Tail, command, drain, spawn_as};
use crate::tts_files::PrivateDir;

/// How long one phrase may take to be said.
const DEADLINE: Duration = Duration::from_secs(15);
/// The longest phrase made, in seconds (`-t`).
const SECONDS: &str = "300";
/// The most of the voice list read.
const MAX_LIST: u64 = 16 * 1024;

/// What a build of FFmpeg with no `flite` filter is told.
pub const NO_FLITE: &str = "this FFmpeg has no flite filter; set talk.tts.url";

/// The arguments that say the content of the file `text` of the current
/// directory, with `voice` (a name FFmpeg listed).
pub(crate) fn flite_args(text: &str, voice: Option<&str>) -> Vec<String> {
    let mut source = format!("flite=textfile={text}");
    if let Some(voice) = voice {
        source.push_str(":voice=");
        source.push_str(voice);
    }
    let mut args: Vec<String> =
        ["-hide_banner", "-nostdin", "-nostats", "-v", "error", "-f", "lavfi", "-i"].map(String::from).into();
    args.push(source);
    args.extend(["-t", SECONDS, "-ac", "1", "-c:a", "pcm_s16le", "-f", "wav", "pipe:1"].map(String::from));
    args
}

/// The voices in what FFmpeg prints for `flite=list_voices=1`:
/// `[Parsed_flite_0 @ 0x55d0] slt`, one name a line.
pub(crate) fn voices_of(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|line| line.starts_with('[') && line.contains("flite"))
        .filter_map(|line| line.split_once("] ").map(|(_, name)| name.trim()))
        .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .map(str::to_owned)
        .collect()
}

/// `flite` speaks English: any other language is for another engine.
fn check_english(lang: Option<&str>) -> Result<(), TtsError> {
    let english = |lang: &str| lang.split(['-', '_']).next().is_some_and(|l| l.eq_ignore_ascii_case("en"));
    match lang {
        Some(lang) if !english(lang) => {
            Err(TtsError::Invalid(format!("lang {lang}: flite speaks English only; set talk.tts.url")))
        }
        _ => Ok(()),
    }
}

/// The `flite` engine over one FFmpeg binary.
pub struct FliteTts {
    launch: Launch,
    limiter: Limiter,
    caps: Arc<CapsProbe>,
    dir: Arc<PrivateDir>,
    voices: Arc<OnceCell<Vec<String>>>,
}

impl std::fmt::Debug for FliteTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FliteTts").field("launch", &self.launch).finish_non_exhaustive()
    }
}

impl FliteTts {
    pub(crate) fn new(launch: Launch, limiter: Limiter, caps: Arc<CapsProbe>, dir: Arc<PrivateDir>) -> Self {
        Self { launch, limiter, caps, dir, voices: Arc::default() }
    }

    /// Whether this FFmpeg has the filter.
    pub async fn available(&self) -> bool {
        self.caps.caps(&self.launch).await.is_some_and(|caps| caps.has_filter("flite"))
    }

    fn clone_parts(&self) -> Self {
        Self {
            launch: self.launch.clone(),
            limiter: self.limiter.clone(),
            caps: self.caps.clone(),
            dir: self.dir.clone(),
            voices: self.voices.clone(),
        }
    }

    /// The voices of this FFmpeg, asked once it answered.
    async fn voices(&self) -> Result<&Vec<String>, TtsError> {
        self.voices
            .get_or_try_init(|| async {
                let args: Vec<String> =
                    ["-hide_banner", "-nostdin", "-nostats", "-f", "lavfi", "-i", "flite=list_voices=1"]
                        .map(String::from)
                        .into();
                let command = command(&self.launch, &args, Stdio::null(), Stdio::null());
                let mut process = spawn_as("tts", command, &self.launch.bin).await.map_err(TtsError::Failed)?;
                let mut printed = String::new();
                if let Some(stderr) = process.child.stderr.take() {
                    // FFmpeg exits with an error once it has listed them: the text is the answer.
                    let mut list = stderr.take(MAX_LIST);
                    let read = list.read_to_string(&mut printed);
                    tokio::time::timeout(DEADLINE, read)
                        .await
                        .map_err(|_| TtsError::Failed("flite did not list its voices".into()))?
                        .map_err(|e| TtsError::Failed(format!("reading flite's voices: {e}")))?;
                }
                let voices = voices_of(&printed);
                if voices.is_empty() {
                    return Err(TtsError::Failed("flite listed no voice".into()));
                }
                Ok(voices)
            })
            .await
    }

    async fn say(&self, request: SpeechRequest) -> Result<Bytes, TtsError> {
        request.check().map_err(TtsError::Invalid)?;
        check_english(request.lang.as_deref())?;
        if !self.available().await {
            return Err(TtsError::Unavailable(NO_FLITE.to_owned()));
        }
        if let Some(voice) = &request.voice {
            let voices = self.voices().await?;
            if !voices.iter().any(|v| v == voice) {
                return Err(TtsError::Invalid(format!("voice {voice}: flite has {}", voices.join(", "))));
            }
        }
        let permit = self.limiter.try_acquire().map_err(|e| TtsError::Busy(e.to_string()))?;
        let text = self
            .dir
            .write(request.text.as_bytes(), "txt")
            .map_err(|e| TtsError::Failed(format!("the phrase could not be written: {e}")))?;
        let args = flite_args(text.name(), request.voice.as_deref());
        let mut command = command(&self.launch.reading(text.path()), &args, Stdio::null(), Stdio::piped());
        command.current_dir(self.dir.path());
        let mut process = spawn_as("tts", command, &self.launch.bin)
            .await
            .map_err(|e| TtsError::Failed(format!("{e}: the ffmpeg.bin key names the FFmpeg executable")))?;
        let tail = Tail::default();
        let errors = process.child.stderr.take().map(|stderr| {
            let tail = tail.clone();
            tokio::spawn(async move { drain(stderr, tail, "tts").await })
        });
        let stdout = process.child.stdout.take().ok_or_else(|| TtsError::Failed("ffmpeg has no output".into()))?;
        let mut audio = Vec::new();
        let cap = u64::try_from(MAX_SPEECH_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        let run = async {
            stdout.take(cap).read_to_end(&mut audio).await.map_err(|e| TtsError::Failed(e.to_string()))?;
            if audio.len() > MAX_SPEECH_BYTES {
                return Err(TtsError::Failed(format!("more than {MAX_SPEECH_BYTES} bytes of speech")));
            }
            process.child.wait().await.map_err(|e| TtsError::Failed(e.to_string()))
        };
        // Dropping the process kills it, on the deadline as on an error.
        let status = tokio::time::timeout(DEADLINE, run)
            .await
            .map_err(|_| TtsError::Failed(format!("flite said nothing within {DEADLINE:?}")))??;
        if let Some(errors) = errors {
            let _ = tokio::time::timeout(Duration::from_millis(500), errors).await;
        }
        drop(permit);
        if !status.success() {
            let why = tail.joined().unwrap_or_else(|| "no error output".into());
            return Err(TtsError::Failed(format!("ffmpeg failed: {status}: {why}")));
        }
        Ok(Bytes::from(audio))
    }
}

impl TtsEngine for FliteTts {
    fn name(&self) -> &'static str {
        "flite"
    }

    fn synthesize(
        &self,
        request: SpeechRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<Bytes, TtsError>> {
        let engine = self.clone_parts();
        Box::pin(async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(TtsError::Failed("cancelled".into())),
                audio = engine.say(request) => audio,
            }
        })
    }
}

#[cfg(test)]
#[path = "tts_tests.rs"]
mod tests;
