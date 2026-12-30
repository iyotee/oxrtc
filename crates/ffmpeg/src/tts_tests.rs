use std::path::PathBuf;

use super::*;
use crate::FfmpegConfig;

#[test]
fn the_phrase_is_a_file_of_the_working_directory_never_a_piece_of_the_filter() {
    let args = flite_args("s3.txt", None);
    let source = args.iter().position(|a| a == "-i").and_then(|i| args.get(i + 1)).unwrap();
    assert_eq!(source, "flite=textfile=s3.txt");
    assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
    let args = flite_args("s3.txt", Some("slt"));
    assert!(args.contains(&"flite=textfile=s3.txt:voice=slt".to_owned()), "{args:?}");
}

#[test]
fn the_voices_are_read_from_what_ffmpeg_prints() {
    let printed = "[Parsed_flite_0 @ 0x619807b4bb00] awb\n[Parsed_flite_0 @ 0x619807b4bb00] kal16\n\
        [Parsed_flite_0 @ 0x619807b4bb00] slt\n\
        [AVFilterGraph @ 0x619807b9f900] Error processing filtergraph: Immediate exit requested\n\
        Error opening input file flite=list_voices=1.\n";
    assert_eq!(voices_of(printed), ["awb", "kal16", "slt"]);
    assert!(voices_of("[flite @ 1] a:b\n[x] slt\n").is_empty());
}

#[test]
fn flite_speaks_english_only() {
    for lang in [None, Some("en"), Some("en-US"), Some("EN_gb")] {
        assert!(check_english(lang).is_ok(), "{lang:?}");
    }
    for lang in ["fr", "de-CH", "english"] {
        assert!(matches!(check_english(Some(lang)), Err(TtsError::Invalid(m)) if m.contains("talk.tts.url")), "{lang}");
    }
}

fn engine(bin: PathBuf) -> FliteTts {
    let config = FfmpegConfig { bin, ..FfmpegConfig::default() };
    let dir = Arc::new(PrivateDir::new(&std::env::temp_dir()).unwrap());
    FliteTts::new(Launch::new(&config), Limiter::new(1), Arc::default(), dir)
}

#[tokio::test]
async fn an_ffmpeg_that_is_not_there_has_no_flite() {
    let flite = engine(PathBuf::from("oxrtc-no-such-ffmpeg"));
    assert!(!flite.available().await);
    let request = SpeechRequest { text: "hi".into(), voice: None, lang: None };
    let error = flite.synthesize(request.clone(), CancellationToken::new()).await.unwrap_err();
    assert_eq!(error, TtsError::Unavailable(NO_FLITE.to_owned()));
    // A request that is wrong in itself is refused before FFmpeg is asked anything.
    let bad = SpeechRequest { voice: Some("x=y".into()), ..request };
    assert!(matches!(flite.synthesize(bad, CancellationToken::new()).await, Err(TtsError::Invalid(_))));
    let done = CancellationToken::new();
    done.cancel();
    let request = SpeechRequest { text: "hi".into(), voice: None, lang: None };
    assert!(matches!(flite.synthesize(request, done).await, Err(TtsError::Failed(_))));
}
