//! Speech by the real FFmpeg's `flite` filter (F12C3): every character of a
//! phrase is spoken and none is read as syntax. An FFmpeg built without the
//! filter (the Windows builds) says so; on Linux the CI's one has it.

mod common;

use std::sync::Arc;

use oxrtc_core::CancellationToken;
use oxrtc_core::tts::{SpeechRequest, TtsEngine, TtsError};
use oxrtc_ffmpeg::{FfmpegConfig, FfmpegFactory, FliteTts, NO_FLITE, PrivateDir};

fn request(text: &str, voice: Option<&str>) -> SpeechRequest {
    SpeechRequest { text: text.to_owned(), voice: voice.map(str::to_owned), lang: None }
}

async fn say(flite: &FliteTts, text: &str, voice: Option<&str>) -> Result<Vec<i16>, TtsError> {
    let wav = flite.synthesize(request(text, voice), CancellationToken::new()).await?;
    assert!(wav.starts_with(b"RIFF") && wav.get(8..12) == Some(b"WAVE".as_slice()), "a WAV");
    let data = wav.windows(4).position(|w| w == b"data").map_or(wav.len(), |at| at + 8);
    let samples = wav.get(data..).unwrap_or_default();
    Ok(samples.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect())
}

#[tokio::test]
async fn flite_speaks_any_characters_and_never_reads_them_as_syntax() {
    let Some(bin) = common::ffmpeg() else { return };
    let factory = FfmpegFactory::new(
        FfmpegConfig { bin, ..FfmpegConfig::default() },
        Arc::new(common::FixedTarget(String::new())),
    );
    let dir = Arc::new(PrivateDir::new(&std::env::temp_dir()).unwrap());
    let flite = factory.flite_tts(dir.clone());
    if !flite.available().await {
        let error = say(&flite, "hello", None).await.unwrap_err();
        assert_eq!(error, TtsError::Unavailable(NO_FLITE.to_owned()));
        if cfg!(target_os = "linux") {
            common::skip("this FFmpeg has no flite filter");
        }
        return;
    }
    let hello = say(&flite, "Hello, someone is at the front door.", None).await.unwrap();
    assert!(hello.len() > 8000, "a second of speech at the least: {}", hello.len());
    assert!(hello.iter().any(|s| s.unsigned_abs() > 2000), "it is not silence");
    let again = say(&flite, "Hello, someone is at the front door.", None).await.unwrap();
    assert!(hello.len().abs_diff(again.len()) * 100 <= hello.len(), "the same phrase, the same length");

    // What go2rtc refuses (a quote, '&', '%', '$') and what a filter's syntax
    // reads (':', ';', ',', '=', '[', ']', '\\') is said as it is.
    for text in [
        "Someone's at the door",
        r#"He said "open the gate""#,
        "100% of 5$ & more",
        "a:voice=nope:textfile=/etc/passwd",
        "x';[out]anullsrc,aformat=channel_layouts=mono[a]",
        r"back\slash {brace} \' end",
        "two\nlines",
    ] {
        let pcm = say(&flite, text, None).await.unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert!(pcm.len() > 4000 && pcm.len() < 16_000 * 60, "{text:?}: {} samples", pcm.len());
    }

    let slt = say(&flite, "Package delivered.", Some("slt")).await.unwrap();
    assert!(slt.len() > 8000);
    let unknown = say(&flite, "hi", Some("nobody")).await.unwrap_err();
    assert!(matches!(&unknown, TtsError::Invalid(m) if m.contains("slt")), "{unknown}");
    for voice in ["../x", "slt:text=x", "slt'"] {
        let error = say(&flite, "hi", Some(voice)).await.unwrap_err();
        assert!(matches!(error, TtsError::Invalid(_)), "{voice}");
    }
    // Every phrase's file is gone.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
