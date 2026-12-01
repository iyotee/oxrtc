//! The sending lines of offers shaped as browsers make them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use oxrtc_core::Codec;

use crate::OfferedCodecs;

const FINGERPRINT: &str = "a=fingerprint:sha-256 B5:B4:FA:BF:AD:1C:AC:EC:60:DB:15:CF:8A:70:11:3F:14:8A:56:05:23:A5:F9:CD:69:9B:8E:B9:17:C1:89:22";

/// One media section: kind, mid, direction, and the lines of its codecs.
pub(crate) fn section(kind: &str, mid: &str, direction: &str, codecs: &[&str]) -> String {
    let pts: Vec<&str> = codecs.iter().filter_map(|c| c.split_whitespace().next()).collect();
    let mut text = format!(
        "m={kind} 9 UDP/TLS/RTP/SAVPF {}\r\nc=IN IP4 0.0.0.0\r\na=ice-ufrag:npht\r\na=ice-pwd:H9Z1sJQp5c+lvN1Pslc2V6wv\r\n{FINGERPRINT}\r\na=setup:actpass\r\na=mid:{mid}\r\na={direction}\r\na=rtcp-mux\r\n",
        pts.join(" ")
    );
    for codec in codecs {
        let (pt, rest) = codec.split_once(' ').unwrap_or((codec, ""));
        if let Some(fmtp) = rest.strip_prefix("fmtp ") {
            text.push_str(&format!("a=fmtp:{pt} {fmtp}\r\n"));
        } else {
            text.push_str(&format!("a=rtpmap:{pt} {rest}\r\n"));
        }
    }
    text
}

/// A whole offer of the given sections, bundled.
pub(crate) fn offer(sections: &[String]) -> String {
    let mids: Vec<String> = (0..sections.len()).map(|n| n.to_string()).collect();
    format!(
        "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE {}\r\n{}",
        mids.join(" "),
        sections.concat()
    )
}

pub(crate) const CHROME_AUDIO: [&str; 10] = [
    "111 opus/48000/2",
    "111 fmtp minptime=10;useinbandfec=1",
    "63 red/48000/2",
    "63 fmtp 111/111",
    "9 G722/8000",
    "0 PCMU/8000",
    "8 PCMA/8000",
    "13 CN/8000",
    "110 telephone-event/48000",
    "126 telephone-event/8000",
];

pub(crate) const H264: [&str; 2] =
    ["102 H264/90000", "102 fmtp level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42001f"];

fn mic(text: &str) -> crate::MicOffer {
    OfferedCodecs::from_sdp(text).unwrap().mic
}

/// Edge 158's offer to go2rtc's page: the microphone first, then the picture
/// and the sound the page receives.
#[test]
fn edge_sends_its_microphone_on_the_first_line_and_receives_the_rest() {
    // Checked out with LF on some machines: the offer is CRLF on the wire.
    let text = include_str!("../tests/data/edge-mic-offer.sdp").replace("\r\n", "\n").replace('\n', "\r\n");
    let text = text.as_str();
    let codecs = OfferedCodecs::from_sdp(text).unwrap();
    let line = codecs.mic.line.as_ref().unwrap();
    assert_eq!((line.index, line.mid.to_string()), (0, "0".to_owned()));
    let listed: Vec<(Codec, u8)> = line.codecs.iter().map(|c| (c.codec, c.pt)).collect();
    assert_eq!(listed, vec![(Codec::Opus, 111), (Codec::Pcmu, 0), (Codec::Pcma, 8)]);
    assert_eq!(line.named, vec!["OPUS", "G722", "PCMU", "PCMA"]);
    assert!(codecs.mic.refused.is_empty() && codecs.mic.shared.is_none());
    // The viewer's own lines are what they were: the microphone adds no codec.
    assert!(codecs.video_line);
    assert_eq!(codecs.audio, vec![Codec::Opus, Codec::Pcma, Codec::Pcmu]);
}

/// Firefox numbers Opus 109 and lists G.722 and telephone-event after it.
#[test]
fn firefox_numbers_its_codecs_its_own_way() {
    let text = offer(&[section(
        "audio",
        "0",
        "sendonly",
        &[
            "109 opus/48000/2",
            "109 fmtp maxplaybackrate=48000;stereo=1;useinbandfec=1",
            "9 G722/8000/1",
            "0 PCMU/8000",
            "8 PCMA/8000",
            "101 telephone-event/8000",
        ],
    )]);
    let found = mic(&text);
    let line = found.line.as_ref().unwrap();
    let listed: Vec<(Codec, u8, u32, u16)> =
        line.codecs.iter().map(|c| (c.codec, c.pt, c.clock_rate, c.channels)).collect();
    assert_eq!(listed, vec![(Codec::Opus, 109, 48000, 2), (Codec::Pcmu, 0, 8000, 1), (Codec::Pcma, 8, 8000, 1)]);
}

/// Safari lists codecs this server does not receive before the ones it does.
#[test]
fn safari_lists_isac_and_the_comfort_noises() {
    let text = offer(&[section(
        "audio",
        "0",
        "sendonly",
        &[
            "111 opus/48000/2",
            "103 ISAC/16000",
            "104 ISAC/32000",
            "9 G722/8000",
            "0 PCMU/8000",
            "8 PCMA/8000",
            "106 CN/32000",
            "105 CN/16000",
            "13 CN/8000",
            "110 telephone-event/48000",
        ],
    )]);
    let line = mic(&text).line.unwrap();
    assert_eq!(line.codecs.iter().map(|c| c.codec).collect::<Vec<_>>(), vec![Codec::Opus, Codec::Pcmu, Codec::Pcma]);
}

#[test]
fn a_line_that_sends_alone_is_the_microphone_and_one_that_also_receives_is_the_viewers() {
    let text = offer(&[section("video", "0", "recvonly", &H264), section("audio", "1", "sendrecv", &CHROME_AUDIO)]);
    let found = mic(&text);
    assert!(found.line.is_none());
    let (line, shared) = found.microphone().unwrap();
    assert!(shared, "the viewer's own line carries the microphone");
    assert_eq!(line.mid.to_string(), "1");
    // A line that only sends is preferred to the viewer's.
    let text =
        offer(&[section("audio", "0", "sendrecv", &CHROME_AUDIO), section("audio", "1", "sendonly", &CHROME_AUDIO)]);
    let (line, shared) = mic(&text).microphone().map(|(l, s)| (l.clone(), s)).unwrap();
    assert!(!shared);
    assert_eq!(line.index, 1);
}

#[test]
fn a_second_microphone_and_a_camera_are_refused() {
    let text = offer(&[
        section("audio", "0", "sendonly", &CHROME_AUDIO),
        section("audio", "1", "sendonly", &CHROME_AUDIO),
        section("video", "2", "sendonly", &H264),
        section("video", "3", "recvonly", &H264),
    ]);
    let found = mic(&text);
    assert_eq!(found.line.as_ref().map(|l| l.index), Some(0));
    assert_eq!(found.refused, vec![1, 2]);
}

#[test]
fn a_microphone_alone_makes_an_offer_that_receives_nothing() {
    let text = offer(&[section("audio", "0", "sendonly", &CHROME_AUDIO)]);
    let codecs = OfferedCodecs::from_sdp(&text).unwrap();
    assert!(codecs.is_empty(), "no codec to subscribe to");
    assert!(codecs.mic.microphone().is_some());
}

#[test]
fn a_microphone_with_only_codecs_this_server_does_not_receive_has_a_line_and_no_codec() {
    let text = offer(&[section("audio", "0", "sendonly", &["9 G722/8000", "96 AMR-WB/16000"])]);
    let line = mic(&text).line.unwrap();
    assert!(line.codecs.is_empty());
    assert_eq!(line.named, vec!["G722".to_owned(), "AMR-WB".to_owned()]);
}

#[test]
fn a_receiving_only_offer_has_no_microphone() {
    let text = offer(&[section("video", "0", "recvonly", &H264), section("audio", "1", "recvonly", &CHROME_AUDIO)]);
    assert!(mic(&text).is_empty());
}

#[test]
fn a_disabled_sending_line_is_nothing() {
    let text = offer(&[section("audio", "0", "sendonly", &CHROME_AUDIO)]).replace("m=audio 9", "m=audio 0");
    assert!(mic(&text).is_empty());
}
