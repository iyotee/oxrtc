//! A stub track of every codec of `Codec::ALL` appears in `/api/streams` with
//! the names go2rtc's JSON gives it (F30 CDC3): FFmpeg's `codec_name`, the
//! rtpmap form in `medias`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use oxrtc_core::{Codec, MediaKind, TrackInfo};

/// The track a stub source announces for `codec`.
fn stub(codec: Codec) -> TrackInfo {
    match codec.kind() {
        MediaKind::Video => TrackInfo::video(codec),
        MediaKind::Audio => TrackInfo::audio(codec, 48_000, 2),
        MediaKind::Data => TrackInfo::data(codec),
    }
}

/// `(codec_name, the rtpmap name in medias)`, as `ffprobe` and go2rtc write them.
fn names(codec: Codec) -> (&'static str, &'static str) {
    match codec {
        Codec::H264 => ("h264", "H264"),
        Codec::H265 => ("hevc", "H265"),
        Codec::Jpeg => ("mjpeg", "JPEG"),
        Codec::Opus => ("opus", "OPUS"),
        Codec::Pcma => ("pcm_alaw", "PCMA"),
        Codec::Pcmu => ("pcm_mulaw", "PCMU"),
        Codec::Aac => ("aac", "MPEG4-GENERIC"),
        Codec::L16 => ("pcm_s16be", "L16"),
        Codec::Vp8 => ("vp8", "VP8"),
        Codec::Vp9 => ("vp9", "VP9"),
        Codec::Av1 => ("av1", "AV1"),
        Codec::Mpeg4Video => ("mpeg4", "MP4V-ES"),
        Codec::Mpeg12Video => ("mpeg2video", "MPV"),
        Codec::G722 => ("g722", "G722"),
        Codec::G726 => ("adpcm_g726", "G726-32"),
        Codec::MpegAudio => ("mp3", "MPA"),
        Codec::Ac3 => ("ac3", "AC3"),
        Codec::Eac3 => ("eac3", "EAC3"),
        Codec::Flac => ("flac", "FLAC"),
        Codec::L8 => ("pcm_u8", "L8"),
        Codec::L24 => ("pcm_s24be", "L24"),
        Codec::Klv => ("klv", "KLV"),
        Codec::PassVideo | Codec::PassAudio | Codec::PassData => ("", "PASS-THROUGH"),
    }
}

#[tokio::test]
async fn every_codec_shows_with_its_ffmpeg_name_and_its_rtpmap_name() {
    for codec in Codec::ALL {
        let api = Api::new();
        // No consumer asks for data yet (CDC4): a data track rides beside a video one, which starts the source.
        let tracks = if codec.kind() == MediaKind::Data {
            vec![TrackInfo::video(Codec::H264), stub(codec)]
        } else {
            vec![stub(codec)]
        };
        api.factory.add("stub", Script::tracks(tracks, 3));
        assert_eq!(api.call(Method::PUT, "/api/streams?name=cam&src=fake:stub").await.status, StatusCode::OK);
        let stream = api.hub.get("cam").unwrap();
        let _viewer = stream.subscribe(&oxrtc_core::Want::all(), oxrtc_core::ConsumerTag::new("rtsp")).await.unwrap();
        // The source starts on its first reader: wait for its tracks.
        let mut listed = None;
        for _ in 0..50 {
            let info = api.call(Method::GET, "/api/streams?src=cam").await.json();
            if info["producers"][0]["receivers"].as_array().is_some_and(|r| !r.is_empty()) {
                listed = Some(info);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let info = listed.unwrap_or_else(|| panic!("{codec:?}: the track never appeared"));
        let (ffmpeg, rtpmap) = names(codec);
        let receivers = info["producers"][0]["receivers"].as_array().unwrap();
        let shown = &receivers.last().unwrap()["codec"]["codec_name"];
        if ffmpeg.is_empty() {
            assert_eq!(
                shown,
                codec.as_str(),
                "{codec:?}: a pass-through track without parameters keeps the core's name"
            );
        } else {
            assert_eq!(shown, ffmpeg, "{codec:?}: codec_name");
        }
        let media = info["producers"][0]["medias"].as_array().unwrap().last().unwrap().as_str().unwrap();
        assert!(media.contains(rtpmap), "{codec:?}: {media} should name {rtpmap}");
    }
}
