//! Speaking a phrase (F12C3, D262): the engine `talk.tts` names (FFmpeg's
//! `flite`, or the operator's HTTP engine), the phrases already said, and the
//! private file the audio is played from, by the same player as any file.

use std::sync::Arc;

use bytes::Bytes;
use oxrtc_api::config::{TtsChoice, TtsSection};
use oxrtc_core::CancellationToken;
use oxrtc_core::tts::{PhraseCache, SpeechRequest, TtsEngine, TtsError};
use oxrtc_ffmpeg::{FfmpegFactory, FliteTts, NO_FLITE, PrivateDir, TempFile};
use oxrtc_http_client::{HttpTts, HttpTtsSettings, tts::check_settings};
use tokio::sync::OnceCell;

/// The HTTP engine's settings, when `talk.tts.url` is set.
fn http_settings(tts: &TtsSection) -> Option<HttpTtsSettings> {
    let url = tts.url.clone()?;
    Some(HttpTtsSettings {
        url,
        method: tts.method.clone(),
        body: tts.body.clone(),
        headers: tts.headers.clone(),
        response_url: tts.response_url.clone(),
    })
}

/// What a start and `--check` refuse of `talk.tts`; no URL and no header value
/// is quoted.
pub fn check(tts: &TtsSection) -> Result<(), String> {
    match http_settings(tts) {
        Some(settings) => check_settings(&settings).map_err(|why| format!("talk.tts.{why}")),
        None if tts.engine == Some(TtsChoice::Http) => Err("talk.tts.engine: http needs talk.tts.url".to_owned()),
        None => Ok(()),
    }
}

/// The directory of this process and the `flite` engine that writes into it,
/// made at the first phrase.
struct Local {
    dir: Arc<PrivateDir>,
    flite: FliteTts,
}

/// The server's voice.
pub struct Speech {
    factory: Arc<FfmpegFactory>,
    choice: Option<TtsChoice>,
    voice: Option<String>,
    lang: Option<String>,
    http: Option<HttpTts>,
    cache: PhraseCache,
    local: OnceCell<Local>,
}

impl std::fmt::Debug for Speech {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Speech").field("engine", &self.choice).field("http", &self.http).finish_non_exhaustive()
    }
}

impl Speech {
    /// The voice `tts` describes, with the FFmpeg of `factory`.
    ///
    /// # Errors
    ///
    /// What [`check`] refuses.
    pub fn new(factory: Arc<FfmpegFactory>, tts: &TtsSection) -> Result<Self, String> {
        check(tts)?;
        let http = http_settings(tts).map(HttpTts::new).transpose()?;
        Ok(Self {
            factory,
            choice: tts.engine,
            voice: tts.voice.clone(),
            lang: tts.lang.clone(),
            http,
            cache: PhraseCache::default(),
            local: OnceCell::new(),
        })
    }

    async fn local(&self) -> Result<&Local, TtsError> {
        self.local
            .get_or_try_init(|| async {
                let dir = PrivateDir::new(&std::env::temp_dir())
                    .map(Arc::new)
                    .map_err(|e| TtsError::Failed(format!("no temporary directory for speech: {e}")))?;
                Ok(Local { flite: self.factory.flite_tts(dir.clone()), dir })
            })
            .await
    }

    /// The engine that says a phrase now.
    async fn engine(&self) -> Result<&dyn TtsEngine, TtsError> {
        let http = self.http.as_ref().map(|http| http as &dyn TtsEngine);
        match self.choice {
            Some(TtsChoice::Http) => http.ok_or_else(|| TtsError::Unavailable("talk.tts.url is not set".into())),
            Some(TtsChoice::Flite) => Ok(&self.local().await?.flite),
            None => {
                let local = self.local().await?;
                if local.flite.available().await {
                    Ok(&local.flite)
                } else {
                    http.ok_or_else(|| TtsError::Unavailable(NO_FLITE.to_owned()))
                }
            }
        }
    }

    /// The audio that says `request`, the configuration's voice and language
    /// for what it does not name: from the phrases kept, or from the engine.
    pub async fn say(&self, mut request: SpeechRequest, cancel: CancellationToken) -> Result<Bytes, TtsError> {
        request.voice = request.voice.or_else(|| self.voice.clone());
        request.lang = request.lang.or_else(|| self.lang.clone());
        request.check().map_err(TtsError::Invalid)?;
        let engine = self.engine().await?;
        if let Some(audio) = self.cache.get(engine.name(), &request) {
            return Ok(audio);
        }
        let audio = engine.synthesize(request.clone(), cancel).await?;
        self.cache.put(engine.name(), request, audio.clone());
        Ok(audio)
    }

    /// `audio` in a private file of its own, and the directory it is in.
    pub async fn file(&self, audio: &[u8]) -> Result<(TempFile, Arc<PrivateDir>), TtsError> {
        let local = self.local().await?;
        let extension = if audio.starts_with(b"RIFF") {
            "wav"
        } else if audio.starts_with(b"OggS") {
            "ogg"
        } else if audio.starts_with(b"fLaC") {
            "flac"
        } else {
            "mp3"
        };
        let file = local.dir.write(audio, extension).map_err(|e| TtsError::Failed(format!("the speech file: {e}")))?;
        Ok((file, local.dir.clone()))
    }
}

#[cfg(test)]
#[path = "speech_tests.rs"]
mod tests;
