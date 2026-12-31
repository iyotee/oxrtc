//! A source whose transcode needs an encoder the FFmpeg that runs lacks is
//! refused, naming it: when it is built once the probe has been read, and when
//! it runs if it was built before (F16 FFIN2).

use std::collections::BTreeMap;
use std::sync::Weak;

use oxrtc_core::SourceSpec;

use super::*;
use crate::caps::tests::{fake_ffmpeg, listings_without};

struct Nowhere;

impl PublishTarget for Nowhere {
    fn lease(&self, _sink: ProducerSink) -> Box<dyn crate::PublishLease> {
        unreachable!("nothing is run here")
    }
}

fn factory_without(encoder: &str, dir: &std::path::Path) -> FfmpegFactory {
    let bin = fake_ffmpeg(dir, &listings_without(encoder));
    FfmpegFactory::new(FfmpegConfig { bin, native_audio: false, ..FfmpegConfig::default() }, Arc::new(Nowhere))
}

fn built(factory: &FfmpegFactory, spec: &str) -> Result<(), SpecError> {
    factory.build(&SourceSpec::parse(spec).unwrap(), &FactoryCtx::new(Weak::new(), "camera")).map(|_| ())
}

#[tokio::test]
async fn a_source_that_needs_a_missing_encoder_is_refused_when_built_once_the_probe_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory_without("libx264", dir.path());
    // Nothing is known before the first probe, and building never waits for one.
    assert!(built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h264").is_ok());

    let caps = factory.caps().await.expect("the fake answers");
    assert!(!caps.has_encoder("libx264"));
    let refused = built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h264").unwrap_err();
    let SpecError::Invalid(why) = &refused else { panic!("{refused:?}") };
    assert!(why.contains("libx264") && why.contains("8.0.1"), "{why}");
    // What this FFmpeg can encode is still built: Motion JPEG, a copy, the other codecs.
    for spec in [
        "ffmpeg:rtsp://192.0.2.10/live#video=mjpeg",
        "ffmpeg:rtsp://192.0.2.10/live#video=copy#audio=aac",
        "ffmpeg:rtsp://192.0.2.10/live#video=h265",
    ] {
        assert_eq!(built(&factory, spec), Ok(()), "{spec}");
    }
}

#[tokio::test]
async fn a_source_built_before_the_probe_is_refused_when_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory_without("libx264", dir.path());
    let driver = |spec: &str| FfmpegDriver {
        label: String::new(),
        plan: plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&BTreeMap::new()), "127.0.0.1:8554", "camera")
            .unwrap(),
        launch: factory.launch.clone(),
        start_timeout: Duration::from_secs(5),
        limiter: factory.limiter.clone(),
        target: Arc::new(Nowhere),
        caps: factory.caps.clone(),
        hardware: factory.hardware(),
    };
    let refused = driver("ffmpeg:rtsp://192.0.2.10/live#video=h264").arguments("", None).await.unwrap_err();
    assert!(matches!(&refused, SourceError::Unsupported(why) if why.contains("libx264")), "{refused:?}");
    assert!(!refused.is_retryable(), "asking again gets the same answer");
    let (args, _) = driver("ffmpeg:rtsp://192.0.2.10/live#video=mjpeg").arguments("", None).await.unwrap();
    assert!(args.windows(2).any(|pair| pair == ["-c:v", "mjpeg"]), "{args:?}");
}

#[tokio::test]
async fn an_ffmpeg_that_cannot_be_asked_refuses_nothing() {
    let factory = FfmpegFactory::new(
        FfmpegConfig { bin: "oxrtc-no-such-ffmpeg".into(), native_audio: false, ..FfmpegConfig::default() },
        Arc::new(Nowhere),
    );
    assert!(factory.caps().await.is_none());
    assert!(built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h264").is_ok());
}

/// `#hardware=cuda` on an FFmpeg built without `h264_nvenc` (F16 FFHW3): refused
/// at build once the probe is read, at run before it, naming the engine and the
/// encoder; the same source in software is not refused for it.
#[tokio::test]
async fn a_named_engine_whose_encoder_is_missing_is_refused_naming_both() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory_without("h264_nvenc", dir.path());
    assert!(built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h264#hardware=cuda").is_ok());
    factory.caps().await.expect("the fake answers");
    let refused = built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h264#hardware=cuda").unwrap_err();
    let SpecError::Invalid(why) = &refused else { panic!("{refused:?}") };
    assert!(why.contains("#hardware=cuda") && why.contains("h264_nvenc"), "{why}");
    assert_eq!(built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h264"), Ok(()));
    // H.265 on the same engine has its encoder.
    assert_eq!(built(&factory, "ffmpeg:rtsp://192.0.2.10/live#video=h265#hardware=cuda"), Ok(()));

    let driver = FfmpegDriver {
        label: String::new(),
        plan: plan(
            &SourceSpec::parse("ffmpeg:rtsp://192.0.2.10/live#video=h264#hardware=cuda").unwrap(),
            &Templates::new(&BTreeMap::new()),
            "127.0.0.1:8554",
            "camera",
        )
        .unwrap(),
        launch: factory.launch.clone(),
        start_timeout: Duration::from_secs(5),
        limiter: factory.limiter.clone(),
        target: Arc::new(Nowhere),
        caps: factory.caps.clone(),
        hardware: factory.hardware(),
    };
    let refused = driver.arguments("", None).await.unwrap_err();
    assert!(matches!(&refused, SourceError::Unsupported(why) if why.contains("#hardware=cuda")), "{refused:?}");
}
