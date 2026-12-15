//! The commands and the metadata real peers send, byte for byte: captured on
//! 2026-12-08 from a listener that answers `connect`, `createStream`,
//! `publish` and `play`, into which FFmpeg 8.0.1 published and from which it
//! played, go2rtc 1.9.15 played (a `rtmp://` source) and to which it published
//! (`POST /api/streams?src=&dst=`), and which MediaMTX 1.21.3 played (a
//! `source: rtmp://` path). Every message is read, says what it said, and is
//! written back the same.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_flv::amf::{AmfValue, Limits, read_items, write_items};

/// The values of a capture; written again they are the capture.
fn read(name: &str) -> Vec<AmfValue> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(format!("{name}.bin"));
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let values = read_items(&bytes, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(write_items(&values).unwrap(), bytes, "{name}");
    values
}

/// The command's name and its string arguments after the command object.
fn command(name: &str) -> (String, Vec<String>) {
    let values = read(name);
    let command = values[0].as_str().unwrap().to_owned();
    assert!(values[1].as_f64().is_some(), "{name}: a transaction number");
    let arguments = values.iter().skip(3).filter_map(|v| v.as_str().map(str::to_owned)).collect();
    (command, arguments)
}

fn property<'a>(object: &'a AmfValue, name: &str) -> &'a str {
    object.get(name).and_then(AmfValue::as_str).unwrap_or_else(|| panic!("no {name} in {object:?}"))
}

#[test]
fn connect_of_each_client() {
    for (name, app, flash) in [
        ("ffmpeg-publish-connect", "live", "FMLE/3.0 (compatible; Lavf62.3.100)"),
        ("ffmpeg-play-connect", "live", "LNX 9,0,124,2"),
        ("go2rtc-play-connect", "live", "FMLE/3.0 (compatible; FMSc/1.0)"),
        // MediaMTX puts the whole path in the app and plays an empty name.
        ("mediamtx-play-connect", "live/mtxplay", "LNX 9,0,124,2"),
    ] {
        let values = read(name);
        assert_eq!(values[0].as_str(), Some("connect"), "{name}");
        assert_eq!(values[1].as_f64(), Some(1.0), "{name}");
        assert_eq!(property(&values[2], "app"), app, "{name}");
        assert_eq!(property(&values[2], "flashVer"), flash, "{name}");
        assert!(property(&values[2], "tcUrl").starts_with("rtmp://127.0.0.1:"), "{name}");
    }
}

/// MediaMTX's `connect` carries enhanced RTMP's `fourCcList`, a strict array
/// (a type go2rtc 1.9.15's AMF reader does not know).
#[test]
fn mediamtx_names_its_enhanced_codecs() {
    let values = read("mediamtx-play-connect");
    let Some(AmfValue::StrictArray(list)) = values[2].get("fourCcList") else {
        panic!("{:?}", values[2]);
    };
    let list: Vec<&str> = list.iter().filter_map(AmfValue::as_str).collect();
    assert!(list.contains(&"av01") && list.contains(&"hvc1") && list.contains(&"Opus"), "{list:?}");
    assert_eq!(values[2].get("objectEncoding").and_then(AmfValue::as_f64), Some(0.0));
}

#[test]
fn publish_and_play_of_each_client() {
    for (name, expected, arguments) in [
        ("ffmpeg-publish-releasestream", "releaseStream", &["key"][..]),
        ("ffmpeg-publish-publish", "publish", &["key", "live"]),
        ("ffmpeg-publish-deletestream", "deleteStream", &[]),
        ("ffmpeg-play-getstreamlength", "getStreamLength", &["key"]),
        ("ffmpeg-play-play", "play", &["key"]),
        ("go2rtc-play-createstream", "createStream", &[]),
        ("go2rtc-play-play", "play", &["g2play"]),
        ("go2rtc-publish-publish", "publish", &["g2pub", "live"]),
        ("mediamtx-play-play", "play", &[""]),
    ] {
        let (command, said) = command(name);
        assert_eq!(command, expected, "{name}");
        assert_eq!(said, arguments, "{name}");
    }
}

#[test]
fn the_metadata_each_publisher_announces() {
    // FFmpeg: an ECMA array.
    let values = read("ffmpeg-publish-setdataframe");
    assert_eq!(values[0].as_str(), Some("@setDataFrame"));
    assert_eq!(values[1].as_str(), Some("onMetaData"));
    assert!(matches!(values[2], AmfValue::EcmaArray(_)));
    let number = |key: &str| values[2].get(key).and_then(AmfValue::as_f64);
    assert_eq!((number("width"), number("height"), number("framerate")), (Some(320.0), Some(240.0), Some(25.0)));
    assert_eq!((number("videocodecid"), number("audiocodecid")), (Some(7.0), Some(10.0)));
    assert_eq!(number("audiosamplerate"), Some(44100.0));
    assert_eq!(property(&values[2], "encoder"), "Lavf62.3.100");
    // go2rtc: an object, with no size.
    let values = read("go2rtc-publish-setdataframe");
    assert_eq!(values[1].as_str(), Some("onMetaData"));
    assert!(matches!(values[2], AmfValue::Object(_)));
    let number = |key: &str| values[2].get(key).and_then(AmfValue::as_f64);
    assert_eq!((number("videocodecid"), number("audiocodecid")), (Some(7.0), Some(10.0)));
    assert_eq!(values[2].get("stereo").and_then(AmfValue::as_bool), Some(true));
    assert_eq!(number("width"), None);
}
