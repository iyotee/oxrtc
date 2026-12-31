//! Sounds on a speaker: the API's `AudioPlayback` over FFmpeg's audio player
//! (F12C1, F12C2) and the spoken phrases (F12C3).

use std::sync::Arc;

use oxrtc_api::{AudioPlayback, PlaybackError, PlaybackFrame, PlaybackPacing, PlaybackRequest, PlaybackStream};
use oxrtc_core::tts::{SpeechRequest, TtsError};
use oxrtc_core::{BoxFuture, CancellationToken};
use oxrtc_ffmpeg::{
    AudioPlayer, InputError, InputPolicy, Pacing, PlayError, PlayInput, PlayLimits, PlayStream, TempFile,
};

use crate::speech::Speech;

/// Sounds played by FFmpeg's audio player (F12C1): the input is checked
/// against the policy before anything starts.
pub struct Playback {
    /// The player, sharing the sources' process cap.
    pub player: Arc<AudioPlayer>,
    /// What a request may play.
    pub policy: InputPolicy,
    /// Says a phrase (F12C3).
    pub speech: Arc<Speech>,
}

fn input_error(error: InputError) -> PlaybackError {
    let reason = error.to_string();
    match error {
        InputError::UrlsOff | InputError::PrivateUrl(_) | InputError::FilesOff | InputError::OutsideMediaDirs => {
            PlaybackError::Forbidden(reason)
        }
        InputError::NotFound => PlaybackError::NotFound(reason),
        InputError::Empty
        | InputError::TooLong(_)
        | InputError::Control
        | InputError::Scheme(_)
        | InputError::BadUrl(_)
        | InputError::NotAFile => PlaybackError::Invalid(reason),
    }
}

fn tts_error(error: TtsError) -> PlaybackError {
    let reason = error.to_string();
    match error {
        TtsError::Invalid(_) => PlaybackError::Invalid(reason),
        TtsError::Busy(_) => PlaybackError::Busy(reason),
        TtsError::Unavailable(_) | TtsError::Failed(_) => PlaybackError::Failed(reason),
    }
}

/// The sound of a phrase: said, written to a private file and played as any
/// file, at its own rate.
async fn speak(
    speech: Arc<Speech>,
    player: Arc<AudioPlayer>,
    phrase: SpeechRequest,
    limits: PlayLimits,
    cancel: CancellationToken,
) -> Result<Box<dyn PlaybackStream>, PlaybackError> {
    let audio = speech.say(phrase, cancel.clone()).await.map_err(tts_error)?;
    let (file, dir) = speech.file(&audio).await.map_err(tts_error)?;
    let policy = InputPolicy { media_dirs: vec![dir.path().to_owned()], ..InputPolicy::default() };
    let path = file.path().to_string_lossy().into_owned();
    let input = tokio::task::spawn_blocking(move || PlayInput::classify(&path, Pacing::Realtime, &policy))
        .await
        .map_err(|e| PlaybackError::Failed(format!("the input check did not finish: {e}")))?
        .map_err(input_error)?;
    let stream = player.play(input, limits, cancel).await.map_err(play_error)?;
    Ok(Box::new(Playing { stream, _file: Some(file) }) as Box<dyn PlaybackStream>)
}

fn play_error(error: PlayError) -> PlaybackError {
    let reason = error.to_string();
    match error {
        PlayError::Limits(_) => PlaybackError::Invalid(reason),
        PlayError::Busy(_) => PlaybackError::Busy(reason),
        PlayError::Spawn(_)
        | PlayError::NoSound(_)
        | PlayError::Stalled(_)
        | PlayError::TooMuch(_)
        | PlayError::NoAudio
        | PlayError::Failed(_)
        | PlayError::Cancelled
        | PlayError::Read(_) => PlaybackError::Failed(reason),
    }
}

/// A sound being played; a spoken one holds its file until it ends.
struct Playing {
    stream: PlayStream,
    /// The file of a spoken phrase, removed after the sound it feeds is dropped.
    _file: Option<TempFile>,
}

impl PlaybackStream for Playing {
    fn next(&mut self) -> BoxFuture<'_, Option<Result<PlaybackFrame, PlaybackError>>> {
        Box::pin(async move {
            let item = self.stream.next().await?;
            Some(item.map(|f| PlaybackFrame { pcm: f.pcm, offset: f.offset }).map_err(play_error))
        })
    }

    fn rate(&self) -> u32 {
        self.stream.rate()
    }

    fn dropped(&self) -> u64 {
        self.stream.dropped()
    }
}

impl AudioPlayback for Playback {
    fn play(
        &self,
        request: PlaybackRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<Box<dyn PlaybackStream>, PlaybackError>> {
        let (player, mut policy) = (self.player.clone(), self.policy.clone());
        if request.own {
            // The route built this address from a stream that exists: it is the server's own.
            policy.allow_urls = true;
            policy.allow_private_urls = true;
        }
        let limits = PlayLimits {
            rate: request.rate,
            max_duration: request.max_duration,
            volume: request.volume,
            looped: request.looped,
            ..PlayLimits::default()
        };
        if let Some(phrase) = request.speech {
            return Box::pin(speak(self.speech.clone(), player, phrase, limits, cancel));
        }
        Box::pin(async move {
            let pacing = match request.pacing {
                PlaybackPacing::Auto => Pacing::Auto,
                PlaybackPacing::Realtime => Pacing::Realtime,
                PlaybackPacing::Live => Pacing::Live,
            };
            let text = request.input;
            // A local path reaches the file system: not on the runtime's threads.
            let input = tokio::task::spawn_blocking(move || PlayInput::classify(&text, pacing, &policy))
                .await
                .map_err(|e| PlaybackError::Failed(format!("the input check did not finish: {e}")))?
                .map_err(input_error)?;
            let stream = player.play(input, limits, cancel).await.map_err(play_error)?;
            Ok(Box::new(Playing { stream, _file: None }) as Box<dyn PlaybackStream>)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice whose FFmpeg is not there.
    fn silent(config: &oxrtc_ffmpeg::FfmpegConfig) -> Arc<Speech> {
        let factory = oxrtc_ffmpeg::FfmpegFactory::new(config.clone(), Arc::new(NoTarget));
        Arc::new(Speech::new(Arc::new(factory), &oxrtc_api::config::TtsSection::default()).unwrap())
    }

    struct NoTarget;

    impl oxrtc_ffmpeg::PublishTarget for NoTarget {
        fn lease(&self, _: oxrtc_core::ProducerSink) -> Box<dyn oxrtc_ffmpeg::PublishLease> {
            panic!("nothing is published in these tests")
        }
    }

    #[test]
    fn playback_errors_say_what_the_route_answers() {
        use oxrtc_ffmpeg::InputError as I;
        for error in [I::FilesOff, I::OutsideMediaDirs, I::UrlsOff, I::PrivateUrl("x".into())] {
            assert!(matches!(input_error(error), PlaybackError::Forbidden(m) if !m.is_empty()));
        }
        assert!(matches!(input_error(I::NotFound), PlaybackError::NotFound(_)));
        for error in [I::Empty, I::TooLong(9999), I::Control, I::Scheme("pipe".into()), I::BadUrl("x"), I::NotAFile] {
            assert!(matches!(input_error(error), PlaybackError::Invalid(_)));
        }
        let d = std::time::Duration::from_secs(1);
        assert!(matches!(play_error(PlayError::Limits("rate".into())), PlaybackError::Invalid(_)));
        assert!(matches!(play_error(PlayError::Busy("full".into())), PlaybackError::Busy(_)));
        for error in [
            PlayError::Spawn("x".into()),
            PlayError::NoSound(d),
            PlayError::Stalled(d),
            PlayError::TooMuch(1),
            PlayError::NoAudio,
            PlayError::Failed("y".into()),
            PlayError::Read("z".into()),
            PlayError::Cancelled,
        ] {
            assert!(matches!(play_error(error), PlaybackError::Failed(_)));
        }
    }

    /// A WAV in a media directory is played through the API's trait with no
    /// FFmpeg at all (the binary named does not exist); what the policy
    /// refuses is refused with the reason before anything starts.
    #[tokio::test]
    async fn a_wav_is_played_through_the_api_trait_and_the_policy_is_kept() {
        let dir = std::env::temp_dir().join(format!("oxrtc-playback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut wav = b"RIFF\x24\x7d\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x00\x7d\x00\x00".to_vec();
        wav.extend(std::iter::repeat_n(0x10u8, 32_000));
        std::fs::write(dir.join("beep.wav"), &wav).unwrap();
        let config = oxrtc_ffmpeg::FfmpegConfig {
            bin: "no-such-ffmpeg-backends".into(),
            ..oxrtc_ffmpeg::FfmpegConfig::default()
        };
        let playback = Playback {
            player: Arc::new(AudioPlayer::new(&config)),
            policy: InputPolicy { media_dirs: vec![dir.clone()], allow_private_urls: false, ..InputPolicy::default() },
            speech: silent(&config),
        };
        let request = |input: &str| PlaybackRequest {
            input: input.into(),
            speech: None,
            pacing: PlaybackPacing::Auto,
            rate: 16_000,
            volume: None,
            looped: false,
            max_duration: std::time::Duration::from_secs(5),
            own: false,
        };
        let mut stream = playback.play(request("beep.wav"), CancellationToken::new()).await.unwrap();
        assert_eq!((stream.rate(), stream.dropped()), (16_000, 0));
        let (mut frames, mut bytes) = (0, 0);
        while let Some(item) = stream.next().await {
            let frame = item.unwrap();
            frames += 1;
            bytes += frame.pcm.len();
        }
        assert_eq!((frames, bytes), (50, 32_000));
        let refused = |text: &str| playback.play(request(text), CancellationToken::new());
        assert!(
            matches!(refused("http://127.0.0.1:1/a.mp3").await.err(), Some(PlaybackError::Forbidden(m)) if m.contains("allow_private_urls"))
        );
        assert!(matches!(
            refused("../beep.wav").await.err(),
            Some(PlaybackError::Forbidden(_) | PlaybackError::NotFound(_))
        ));
        assert!(matches!(refused("missing.wav").await.err(), Some(PlaybackError::NotFound(_))));
        assert!(matches!(refused("concat:a|b").await.err(), Some(PlaybackError::Invalid(_))));
        // Not a WAV: FFmpeg is needed, and its key is named.
        std::fs::write(dir.join("a.mp3"), b"ID3").unwrap();
        assert!(matches!(refused("a.mp3").await.err(), Some(PlaybackError::Failed(m)) if m.contains("ffmpeg.bin")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
