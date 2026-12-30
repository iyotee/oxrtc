//! The media segments and parts the reference servers hand out - MediaMTX
//! 1.21.3's Low-Latency HLS (one rendition for the picture, one for the sound,
//! 200 ms parts) and go2rtc 1.9.15's `stream.m3u8?mp4` (both tracks in one
//! segment) - read by [`FragmentReader`] and compared packet for packet with
//! what FFmpeg demuxes from the same bytes. FFmpeg publishes the camera.
//! Skipped without the binaries (`OXRTC_MEDIAMTX`, `OXRTC_GO2RTC`, FFmpeg),
//! a failure where `OXRTC_NO_SKIP` is set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod origin;

use std::path::Path;

use bytes::Bytes;
use common::{compare, demux, dir, tools};
use origin::{Go2rtc, MediaMtx, Rendition};
use oxrtc_hls_media::{FragmentEvent, FragmentReader, Init, ReadFrame};

/// The frames of `pieces` (segments or parts, in order), per track of `init`.
fn read(case: &str, init: &Init, reader: &mut FragmentReader, pieces: &[Vec<u8>]) -> Vec<Vec<ReadFrame>> {
    let mut got: Vec<Vec<ReadFrame>> = vec![Vec::new(); init.tracks.len()];
    for piece in pieces {
        for event in reader.read(&Bytes::from(piece.clone())).unwrap().events {
            match event {
                FragmentEvent::Frame(frame) => {
                    let at = init.tracks.iter().position(|t| t.id == frame.track_id).unwrap();
                    got[at].push(frame);
                }
                FragmentEvent::Tracks(_) => {}
                other => panic!("{case}: {other:?}"),
            }
        }
    }
    got
}

/// `segments` read by oxrtc and by FFmpeg (which gets the init in front).
fn against_ffmpeg(case: &str, ffmpeg: &Path, ffprobe: &Path, init_bytes: &[u8], segments: &[Vec<u8>]) {
    let out = dir(case);
    let all = out.join("all.mp4");
    std::fs::write(&all, [init_bytes.to_vec(), segments.concat()].concat()).unwrap();
    let truth = demux(ffmpeg, ffprobe, &all, &out);
    let init = Init::parse(init_bytes).unwrap();
    let mut reader = FragmentReader::new(&init);
    let got = read(case, &init, &mut reader, segments);
    compare(case, &truth, &got, &init, &reader);
}

/// One rendition of MediaMTX: whole segments against FFmpeg, then each
/// segment's parts, read one at a time, against the segment itself.
fn mediamtx_rendition(case: &str, ffmpeg: &Path, ffprobe: &Path, rendition: &Rendition) {
    against_ffmpeg(case, ffmpeg, ffprobe, &rendition.init, &rendition.segments);
    let init = Init::parse(&rendition.init).unwrap();
    assert!(!rendition.parts.is_empty(), "{case}: no segment lists its parts");
    for (at, parts) in &rendition.parts {
        assert!(parts.len() > 1, "{case}: {} parts", parts.len());
        let from_parts = read(case, &init, &mut FragmentReader::new(&init), parts);
        let whole = std::slice::from_ref(&rendition.segments[*at]);
        let from_segment = read(case, &init, &mut FragmentReader::new(&init), whole);
        assert_eq!(from_parts.len(), from_segment.len());
        for (a, b) in from_parts.iter().zip(&from_segment) {
            assert_eq!(a.len(), b.len(), "{case}: frames of the parts and of their segment");
            for (a, b) in a.iter().zip(b) {
                assert_eq!((a.dts, a.ticks, a.frame.pts), (b.dts, b.ticks, b.frame.pts), "{case}: times");
                assert_eq!(a.frame.keyframe, b.frame.keyframe, "{case}: keyframe");
                assert_eq!(a.frame.data, b.frame.data, "{case}: bytes");
            }
        }
    }
}

#[test]
fn mediamtx_and_go2rtc_segments_read_packet_for_packet_as_ffmpeg_demuxes_them() {
    let (Some(ffmpeg), Some(ffprobe)) = (tools::ffmpeg(), tools::ffprobe()) else { return };
    let Some(mediamtx) = MediaMtx::start(&ffmpeg, &dir("mediamtx")) else { return };
    let renditions = mediamtx.renditions();
    assert_eq!(renditions.len(), 2, "a picture and a sound rendition");
    for (n, rendition) in renditions.iter().enumerate() {
        mediamtx_rendition(&format!("mediamtx_rendition{n}"), &ffmpeg, &ffprobe, rendition);
    }
    let Some(go2rtc) = Go2rtc::start(&mediamtx.rtsp_url(), &dir("go2rtc")) else { return };
    let (init_bytes, segments) = go2rtc.capture(8);
    assert_eq!(Init::parse(&init_bytes).unwrap().tracks.len(), 2, "go2rtc: picture and sound together");
    against_ffmpeg("go2rtc_mp4", &ffmpeg, &ffprobe, &init_bytes, &segments);
}
