//! The recorded SDP corpus (`tests/data/sdp_announce/<publisher>.sdp`, each file
//! named after what wrote it), read as an `ANNOUNCE` body: what each file
//! yields, in the order it lists its medias; every file is also a seed of the
//! `sdp_announce` fuzz target (`fuzz/seeds/sdp_announce/corpus_<name>`).

use std::path::{Path, PathBuf};

use oxrtc_core::Codec;
use oxrtc_depacketize::TrackDepacketizer;

use super::*;

/// One media of a file: the codec it is when this server could carry it
/// (`None`: never, whatever the codecs - a secure profile, metadata), and its
/// `a=control` as read.
type Expected = (Option<Codec>, Option<&'static str>);

const CORPUS: &[(&str, &[Expected])] = &[
    ("ffmpeg_h264_aac.sdp", &[(Some(Codec::H264), Some("streamid=0")), (Some(Codec::Aac), Some("streamid=1"))]),
    ("ffmpeg_h265_opus.sdp", &[(Some(Codec::H265), Some("streamid=0")), (Some(Codec::Opus), Some("streamid=1"))]),
    ("ffmpeg_mjpeg_alaw.sdp", &[(Some(Codec::Jpeg), Some("streamid=0")), (Some(Codec::Pcma), Some("streamid=1"))]),
    ("ffmpeg_l16_pcmu.sdp", &[(Some(Codec::L16), Some("streamid=0")), (Some(Codec::Pcmu), Some("streamid=1"))]),
    ("ffmpeg_g722.sdp", &[(Some(Codec::G722), Some("streamid=0"))]),
    ("ffmpeg_vp9_mp3.sdp", &[(Some(Codec::Vp9), Some("streamid=0")), (Some(Codec::MpegAudio), Some("streamid=1"))]),
    ("gstreamer_rtspclientsink.sdp", &[(Some(Codec::H264), Some("stream=0")), (Some(Codec::Opus), Some("stream=1"))]),
    (
        "camera_trackid_absolute.sdp",
        &[
            (Some(Codec::H264), Some("rtsp://192.168.1.50:554/live/trackID=1")),
            (Some(Codec::Aac), Some("rtsp://192.168.1.50:554/live/trackID=2")),
        ],
    ),
    ("broken_quirks.sdp", &[(Some(Codec::H264), None), (Some(Codec::Pcmu), None)]),
    (
        "metadata_and_telephone_event.sdp",
        &[(Some(Codec::H264), Some("trackID=0")), (None, Some("trackID=1")), (Some(Codec::Pcma), Some("trackID=2"))],
    ),
    ("srtp_and_no_control.sdp", &[(None, Some("secure")), (Some(Codec::H264), None)]),
];

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/sdp_announce")
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(dir().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn every_corpus_file_reads_as_its_publisher_meant() {
    for (name, expected) in CORPUS {
        let report = parse_announce_report(&read(name), 8).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.media.len(), expected.len(), "{name}: {:?}", report.media);
        for (index, (medium, (codec, control))) in report.media.iter().zip(*expected).enumerate() {
            let carried = codec.is_some_and(publishable);
            match medium {
                Medium::Carried(track) => {
                    assert!(carried, "{name} media {index}: carried, expected {codec:?}");
                    assert_eq!(Some(track.info.codec), *codec, "{name} media {index}");
                    assert_eq!(track.control.as_deref(), *control, "{name} media {index}");
                    // The depacketizer takes what the SDP said (parameter sets
                    // and all): a track it refuses would be dropped at RECORD.
                    TrackDepacketizer::new(track.spec.clone(), track.info.codec, 1 << 20)
                        .unwrap_or_else(|e| panic!("{name} media {index}: {e}"));
                }
                Medium::Skipped(skipped) => {
                    assert!(!carried, "{name} media {index}: skipped as {}, expected {codec:?}", skipped.name);
                    assert_eq!(skipped.control.as_deref(), *control, "{name} media {index}");
                }
            }
        }
    }
}

#[test]
fn the_corpus_has_no_file_without_expectations_and_every_file_is_a_fuzz_seed() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let flat = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    let mut files: Vec<String> = std::fs::read_dir(dir())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".sdp"))
        .collect();
    files.sort();
    let mut known: Vec<String> = CORPUS.iter().map(|(n, _)| (*n).to_owned()).collect();
    known.sort();
    assert_eq!(files, known, "a corpus file needs a line in CORPUS, and the reverse");
    for name in &files {
        let seed = format!("corpus_{}", name.trim_end_matches(".sdp"));
        let path = seeds.join("sdp_announce").join(&seed);
        let held = std::fs::read(&path).unwrap_or_else(|_| panic!("seed {} is missing", path.display()));
        assert_eq!(flat(held), flat(read(name)), "{} differs from the corpus file", path.display());
    }
}

#[test]
fn a_hostile_description_stays_inside_the_bounds() {
    // 200 medias, each with 600 attributes and a line of 20 KiB: bounded work,
    // at most `max_tracks` carried and 16 skipped kept.
    let mut body = String::from("v=0\r\no=- 0 0 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n");
    for i in 0..200 {
        body.push_str(&format!("m=audio 0 RTP/AVP 8\r\na=control:t{i}\r\na=junk:{}\r\n", "x".repeat(20_000)));
        for j in 0..600 {
            body.push_str(&format!("a=k{j}:v\r\n"));
        }
    }
    let report = parse_announce_report(body.as_bytes(), 4).unwrap();
    let carried = report.media.iter().filter(|m| matches!(m, Medium::Carried(_))).count();
    assert_eq!(carried, 4);
    assert!(report.media.len() <= 4 + 16);
    assert!(!report.repaired.is_empty());
}

#[test]
fn a_description_with_nothing_usable_names_what_it_held() {
    let report = parse_announce_report(&read("ffmpeg_vp9_mp3.sdp"), 8).unwrap();
    let names = report.skipped();
    if !publishable(Codec::Vp9) && !publishable(Codec::MpegAudio) {
        assert_eq!(names, ["video vp9", "audio mpa"]);
    }
    let g722 = parse_announce_report(&read("ffmpeg_g722.sdp"), 8).unwrap();
    if !publishable(Codec::G722) {
        assert_eq!(g722.skipped(), ["audio g722"], "a static type with no rtpmap is still named");
    }
}
