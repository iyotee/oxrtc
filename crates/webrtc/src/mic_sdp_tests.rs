//! The two rewrites of the microphone's line.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use oxrtc_core::Codec;

use super::*;
use crate::mic_offer::tests::{CHROME_AUDIO, H264, offer, section};

fn three() -> String {
    offer(&[
        section("audio", "0", "sendonly", &CHROME_AUDIO),
        section("video", "1", "recvonly", &H264),
        section("audio", "2", "recvonly", &CHROME_AUDIO),
    ])
}

#[test]
fn a_refused_line_has_port_zero_and_leaves_the_bundle() {
    let out = refuse_lines(&three(), &[2]);
    assert!(out.contains("m=audio 0 UDP/TLS/RTP/SAVPF"), "{out}");
    assert!(out.contains("a=group:BUNDLE 0 1\r\n"), "{out}");
    // The others keep their port; only one line changed its port.
    assert_eq!(out.matches("m=audio 9").count(), 1);
    assert_eq!(out.matches("m=video 9").count(), 1);
}

/// go2rtc's page offers the microphone first, so it tags the bundle: refused by
/// its port, Edge 158 refused the whole answer ("Failed to setup RTCP mux").
#[test]
fn the_line_that_tags_the_bundle_is_made_inactive_and_keeps_its_port() {
    let out = refuse_lines(&three(), &[0]);
    assert!(out.contains("a=group:BUNDLE 0 1 2\r\n"), "{out}");
    assert_eq!(out.matches(" 0 UDP/TLS/RTP/SAVPF").count(), 0, "{out}");
    let first = out.split("m=").nth(1).unwrap();
    assert!(first.contains("a=inactive\r\n") && !first.contains("a=sendonly"), "{first}");
    assert_eq!(out.matches("a=inactive").count(), 1);
    let offer = str0m::change::SdpOffer::from_sdp_string(&out).unwrap();
    assert!(offer.media_lines.iter().all(|line| !line.disabled));
    // The second line tags nothing, so it is refused by its port beside it.
    let both = refuse_lines(&three(), &[0, 1]);
    assert!(both.contains("a=group:BUNDLE 0 2\r\n"), "{both}");
    assert!(both.contains("m=video 0 UDP/TLS/RTP/SAVPF"), "{both}");
}

#[test]
fn several_lines_are_refused_and_an_empty_bundle_goes() {
    let out = refuse_lines(&three(), &[0, 1, 2]);
    assert!(!out.contains("a=group:BUNDLE"), "{out}");
    assert_eq!(out.matches(" 0 UDP/TLS/RTP/SAVPF").count(), 3);
}

#[test]
fn nothing_to_refuse_is_nothing_changed_and_a_line_that_is_not_there_changes_nothing() {
    let sdp = three();
    assert_eq!(refuse_lines(&sdp, &[]), sdp);
    assert_eq!(refuse_lines(&sdp, &[9]), sdp);
}

#[test]
fn line_endings_and_other_lines_are_kept() {
    let sdp = three().replace("\r\n", "\n");
    let out = refuse_lines(&sdp, &[2]);
    assert!(!out.contains('\r'));
    assert!(!refuse_lines(&sdp, &[0]).contains('\r'));
    assert_eq!(out.lines().count(), sdp.lines().count());
}

/// A refused line is read by str0m as refused: its answer has port 0.
#[test]
fn str0m_reads_a_refused_line_as_rejected() {
    let sdp = refuse_lines(&three(), &[2]);
    let offer = str0m::change::SdpOffer::from_sdp_string(&sdp).unwrap();
    assert!(offer.media_lines[2].disabled);
    assert!(!offer.media_lines[0].disabled && !offer.media_lines[1].disabled);
}

fn answer() -> String {
    "v=0\r\na=group:BUNDLE 0 1\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111 0 8\r\na=mid:0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10\r\na=rtcp-fb:111 transport-cc\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:8 PCMA/8000\r\na=recvonly\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111 0 8\r\na=mid:1\r\na=rtpmap:111 opus/48000/2\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:8 PCMA/8000\r\na=sendonly\r\n".to_owned()
}

#[test]
fn the_microphones_line_lists_one_codec_and_the_others_are_untouched() {
    let out = only_codec(&answer(), "0", Codec::Pcma);
    let (first, second) = out.split_once("m=audio 9 UDP/TLS/RTP/SAVPF 111 0 8\r\na=mid:1").unwrap();
    assert!(first.contains("m=audio 9 UDP/TLS/RTP/SAVPF 8\r\n"), "{first}");
    assert!(first.contains("a=rtpmap:8 PCMA/8000") && !first.contains("opus") && !first.contains("PCMU"), "{first}");
    assert!(!first.contains("a=fmtp:111") && !first.contains("rtcp-fb:111"), "{first}");
    assert!(first.contains("a=recvonly"));
    assert!(second.contains("a=rtpmap:111 opus/48000/2") && second.contains("a=rtpmap:0 PCMU/8000"), "{second}");
    // Opus keeps its fmtp and feedback lines.
    let opus = only_codec(&answer(), "0", Codec::Opus);
    assert!(opus.contains("a=fmtp:111 minptime=10") && opus.contains("a=rtcp-fb:111 transport-cc"));
    assert!(opus.contains("SAVPF 111\r\na=mid:0"));
}

#[test]
fn the_microphones_line_names_no_stream_and_the_others_keep_theirs() {
    let sdp = "v=0\r\nm=audio 9 X 8\r\na=mid:0\r\na=recvonly\r\na=msid:s s-0\r\na=ssrc:5 msid:s s-0\r\na=ssrc:5 cname:x\r\nm=audio 9 X 8\r\na=mid:1\r\na=sendonly\r\na=msid:s s-1\r\n";
    let out = without_msid(sdp, "0");
    assert_eq!(
        out,
        "v=0\r\nm=audio 9 X 8\r\na=mid:0\r\na=recvonly\r\na=ssrc:5 cname:x\r\nm=audio 9 X 8\r\na=mid:1\r\na=sendonly\r\na=msid:s s-1\r\n"
    );
    assert_eq!(without_msid(sdp, "9"), sdp);
}

#[test]
fn an_answer_that_cannot_be_cut_is_returned_as_it_is() {
    let sdp = answer();
    assert_eq!(only_codec(&sdp, "7", Codec::Opus), sdp, "no such line");
    assert_eq!(only_codec(&sdp, "0", Codec::Aac), sdp, "a codec that has no name here");
    let no_opus = sdp.replace("a=rtpmap:111 opus/48000/2", "a=rtpmap:111 x/1");
    assert_eq!(only_codec(&no_opus, "0", Codec::Opus), no_opus, "the line does not list it");
}
