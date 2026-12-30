//! The server's voice with an FFmpeg that is not there: a stand-in HTTP
//! engine answers with a WAV, which oxrtc reads itself, so the whole path from
//! a phrase to the speaker's PCM runs on every machine.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use oxrtc_api::{AudioPlayback, PlaybackError, PlaybackPacing, PlaybackRequest};
use oxrtc_ffmpeg::{AudioPlayer, FfmpegConfig, InputPolicy, PublishLease, PublishTarget};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::playback_backend::Playback;

struct NoTarget;

impl PublishTarget for NoTarget {
    fn lease(&self, _: oxrtc_core::ProducerSink) -> Box<dyn PublishLease> {
        panic!("nothing is published in these tests")
    }
}

fn config() -> FfmpegConfig {
    FfmpegConfig { bin: "no-such-ffmpeg-speech".into(), ..FfmpegConfig::default() }
}

fn speech(tts: &TtsSection) -> Arc<Speech> {
    let factory = Arc::new(FfmpegFactory::new(config(), Arc::new(NoTarget)));
    Arc::new(Speech::new(factory, tts).unwrap())
}

/// Half a second of 16 kHz PCM in a WAV.
fn wav() -> Vec<u8> {
    let mut wav = b"RIFF\xa4\x3e\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x80\x3e\x00\x00".to_vec();
    wav.extend(std::iter::repeat_n(0x20u8, 16_000));
    wav
}

/// A speech engine that records the request lines it gets.
async fn stand() -> (TtsSection, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut chunk = [0u8; 4096];
            let n = socket.read(&mut chunk).await.unwrap();
            let line = String::from_utf8_lossy(&chunk[..n]).lines().next().unwrap_or_default().to_owned();
            log.lock().unwrap().push(line);
            let body = wav();
            let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        }
    });
    let tts = TtsSection {
        url: Some(format!("http://127.0.0.1:{port}/say?t={{text}}&v={{voice}}&l={{lang}}")),
        voice: Some("amy".into()),
        lang: Some("en".into()),
        ..TtsSection::default()
    };
    (tts, seen)
}

fn phrase(text: &str, voice: Option<&str>) -> SpeechRequest {
    SpeechRequest { text: text.into(), voice: voice.map(str::to_owned), lang: None }
}

#[test]
fn a_start_refuses_an_engine_it_cannot_ask_without_quoting_it() {
    assert_eq!(check(&TtsSection::default()), Ok(()));
    let http = TtsSection { engine: Some(TtsChoice::Http), ..TtsSection::default() };
    assert_eq!(check(&http).unwrap_err(), "talk.tts.engine: http needs talk.tts.url");
    let bad = TtsSection { url: Some("http://{text}/s3cret".into()), ..TtsSection::default() };
    let error = check(&bad).unwrap_err();
    assert!(error.starts_with("talk.tts.url:") && !error.contains("s3cret"), "{error}");
}

#[tokio::test]
async fn a_phrase_is_asked_once_with_the_files_voice_and_then_kept() {
    let (tts, seen) = stand().await;
    let speech = speech(&tts);
    // No FFmpeg here: no flite, so the engine of the URL.
    let audio = speech.say(phrase("front door", None), CancellationToken::new()).await.unwrap();
    assert_eq!(audio.as_ref(), wav());
    let again = speech.say(phrase("front door", None), CancellationToken::new()).await.unwrap();
    assert_eq!(audio, again);
    speech.say(phrase("front door", Some("bob")), CancellationToken::new()).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, ["GET /say?t=front%20door&v=amy&l=en HTTP/1.1", "GET /say?t=front%20door&v=bob&l=en HTTP/1.1"]);
}

#[tokio::test]
async fn a_phrase_is_played_as_pcm_from_a_private_file_that_goes_with_it() {
    let (tts, _) = stand().await;
    let speech = speech(&tts);
    let playback = Playback {
        player: Arc::new(AudioPlayer::new(&config())),
        policy: InputPolicy::default(),
        speech: speech.clone(),
    };
    let request = PlaybackRequest {
        input: String::new(),
        speech: Some(phrase("it's open", None)),
        pacing: PlaybackPacing::Auto,
        rate: 16_000,
        volume: None,
        looped: false,
        max_duration: std::time::Duration::from_secs(5),
        own: false,
    };
    let mut stream = playback.play(request.clone(), CancellationToken::new()).await.unwrap();
    let dir = speech.local().await.unwrap().dir.path().to_owned();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "the sound's own file");
    let bytes = AtomicUsize::new(0);
    while let Some(frame) = stream.next().await {
        bytes.fetch_add(frame.unwrap().pcm.len(), Ordering::Relaxed);
    }
    assert_eq!(bytes.into_inner(), 16_000);
    drop(stream);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "the file went with the sound");

    // Without an engine at all: the precise answer.
    let silent = Playback {
        player: Arc::new(AudioPlayer::new(&config())),
        policy: InputPolicy::default(),
        speech: self::speech(&TtsSection::default()),
    };
    let error = silent.play(request, CancellationToken::new()).await.err().unwrap();
    assert!(matches!(&error, PlaybackError::Failed(m) if m == NO_FLITE), "{error:?}");
}
