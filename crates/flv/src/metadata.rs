//! The `onMetaData` script tag, and its `@setDataFrame` form in RTMP.

use crate::amf::{self, AmfValue};
use crate::events::Metadata;

/// Longest `encoder` string kept, in characters.
const MAX_ENCODER_CHARS: usize = 128;

/// Reads the values of a script tag body. `Err` when it is not AMF; `Ok(None)`
/// when it is a script other than `onMetaData`.
pub(crate) fn parse(payload: &[u8], limits: &amf::Limits) -> Result<Option<Metadata>, amf::AmfError> {
    let items = amf::read_items(payload, limits)?;
    let mut items = items.iter();
    // `@setDataFrame` precedes the name in an RTMP publisher's message.
    let mut name = items.next();
    if name.and_then(AmfValue::as_str) == Some("@setDataFrame") {
        name = items.next();
    }
    if name.and_then(AmfValue::as_str) != Some("onMetaData") {
        return Ok(None);
    }
    Ok(items.next().map(from_value))
}

fn number(properties: &AmfValue, name: &str) -> Option<f64> {
    properties.get(name)?.as_f64().filter(|n| n.is_finite())
}

fn pixels(properties: &AmfValue, name: &str) -> Option<u32> {
    number(properties, name).filter(|n| (0.0..=f64::from(u32::MAX)).contains(n)).map(|n| n as u32)
}

fn from_value(properties: &AmfValue) -> Metadata {
    let video_codec_id = number(properties, "videocodecid");
    let audio_codec_id = number(properties, "audiocodecid");
    let frame_rate = number(properties, "framerate").or_else(|| number(properties, "videoframerate"));
    let width = pixels(properties, "width");
    // A stream with no picture says `videocodecid` 0 or leaves it out; Dahua
    // leaves it out with a picture, and says the width and the rate instead.
    let names_video = video_codec_id.is_some_and(|id| id != 0.0)
        || (video_codec_id.is_none() && (width.is_some() || properties.get("framerate").is_some()));
    let names_audio = audio_codec_id.is_some_and(|id| id != 0.0)
        || (properties.get("audiocodecid").is_some() && audio_codec_id.is_none());
    Metadata {
        width,
        height: pixels(properties, "height"),
        frame_rate,
        video_codec_id,
        audio_codec_id,
        audio_sample_rate: number(properties, "audiosamplerate"),
        stereo: properties.get("stereo").and_then(AmfValue::as_bool),
        duration: number(properties, "duration"),
        encoder: properties
            .get("encoder")
            .and_then(AmfValue::as_str)
            .map(|text| text.chars().take(MAX_ENCODER_CHARS).collect()),
        names_video,
        names_audio,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(items: &[AmfValue]) -> Vec<u8> {
        amf::write_items(items).unwrap()
    }

    fn ecma(members: &[(&str, AmfValue)]) -> AmfValue {
        AmfValue::EcmaArray(members.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    #[test]
    fn reads_what_ffmpeg_and_obs_write() {
        let body = ecma(&[
            ("duration", 0.0.into()),
            ("width", 1920.0.into()),
            ("height", 1080.0.into()),
            ("videocodecid", 7.0.into()),
            ("framerate", 25.0.into()),
            ("audiocodecid", 10.0.into()),
            ("audiosamplerate", 44100.0.into()),
            ("stereo", true.into()),
            ("encoder", "Lavf62".into()),
        ]);
        for bytes in [
            script(&["onMetaData".into(), body.clone()]),
            script(&["@setDataFrame".into(), "onMetaData".into(), body.clone()]),
        ] {
            let m = parse(&bytes, &amf::Limits::default()).unwrap().unwrap();
            assert_eq!((m.width, m.height, m.frame_rate), (Some(1920), Some(1080), Some(25.0)));
            assert_eq!((m.video_codec_id, m.audio_codec_id, m.stereo), (Some(7.0), Some(10.0), Some(true)));
            assert_eq!((m.audio_sample_rate, m.encoder.as_deref()), (Some(44100.0), Some("Lavf62")));
            assert!(m.names_video && m.names_audio);
        }
    }

    #[test]
    fn a_stream_without_one_kind_does_not_name_it() {
        let video_only = ecma(&[("width", 640.0.into()), ("videocodecid", 7.0.into())]);
        let m = parse(&script(&["onMetaData".into(), video_only]), &amf::Limits::default()).unwrap().unwrap();
        assert!(m.names_video && !m.names_audio);
        let audio_only = ecma(&[("audiocodecid", 10.0.into()), ("videocodecid", 0.0.into())]);
        let m = parse(&script(&["onMetaData".into(), audio_only]), &amf::Limits::default()).unwrap().unwrap();
        assert!(!m.names_video && m.names_audio);
    }

    #[test]
    fn dahua_names_no_codec_but_a_picture() {
        let dahua = ecma(&[("width", 1280.0.into()), ("height", 720.0.into()), ("framerate", 25.0.into())]);
        let m = parse(&script(&["onMetaData".into(), dahua]), &amf::Limits::default()).unwrap().unwrap();
        assert!(m.names_video && !m.names_audio);
    }

    #[test]
    fn a_fourcc_codec_id_is_a_name() {
        let enhanced = ecma(&[("videocodecid", f64::from(u32::from_be_bytes(*b"hvc1")).into())]);
        let m = parse(&script(&["onMetaData".into(), enhanced]), &amf::Limits::default()).unwrap().unwrap();
        assert!(m.names_video);
    }

    #[test]
    fn other_scripts_and_garbage_are_told_apart() {
        let other = script(&["onCuePoint".into(), ecma(&[])]);
        assert_eq!(parse(&other, &amf::Limits::default()).unwrap(), None);
        assert!(parse(&[0x03, 0xFF], &amf::Limits::default()).is_err());
        let long = ecma(&[("encoder", "x".repeat(5000).as_str().into())]);
        let m = parse(&script(&["onMetaData".into(), long]), &amf::Limits::default()).unwrap().unwrap();
        assert_eq!(m.encoder.map(|e| e.len()), Some(MAX_ENCODER_CHARS));
    }
}
