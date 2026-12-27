use proptest::prelude::*;

use super::*;

const CHROME_VIDEO: [&str; 4] = ["VP8/90000", "H264/90000", "AV1/90000", "red/90000"];

fn section(kind: &str, mid: &str, direction: &str, codecs: &[&str]) -> String {
    let payloads: Vec<String> = (0..codecs.len()).map(|n| (96 + n).to_string()).collect();
    let mut out = format!(
        "m={kind} 9 UDP/TLS/RTP/SAVPF {}\r\nc=IN IP4 0.0.0.0\r\na=mid:{mid}\r\na=rtcp-mux\r\n",
        payloads.join(" ")
    );
    out.push_str(&format!(
        "a=ice-ufrag:abcd\r\na=ice-pwd:0123456789012345678901234\r\na=setup:actpass\r\na={direction}\r\n"
    ));
    out.push_str("a=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\r\n");
    for (n, codec) in codecs.iter().enumerate() {
        out.push_str(&format!("a=rtpmap:{} {codec}\r\n", 96 + n));
    }
    out
}

fn offer(sections: &[String]) -> String {
    let mids: Vec<String> = (0..sections.len()).map(|n| n.to_string()).collect();
    format!(
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE {}\r\n{}",
        mids.join(" "),
        sections.concat()
    )
}

#[test]
fn a_browsers_offer_keeps_the_bounds() {
    let sdp = offer(&[
        section("video", "0", "sendonly", &CHROME_VIDEO),
        section("audio", "1", "sendonly", &["opus/48000/2", "PCMU/8000", "PCMA/8000", "G722/8000"]),
    ]);
    assert_eq!(whip_offer(sdp.as_bytes()), Ok(()));
}

#[test]
fn an_offer_past_the_bounds_is_left_to_the_refusal_before_the_parser() {
    assert_eq!(whip_offer(&vec![b'a'; MAX_PUBLISH_OFFER_BYTES + 1]), Ok(()));
    let many =
        offer(&(0..9).map(|n| section("audio", &n.to_string(), "sendonly", &["opus/48000/2"])).collect::<Vec<_>>());
    assert_eq!(whip_offer(many.as_bytes()), Ok(()));
}

proptest! {
    #[test]
    fn any_bytes_are_an_offer_that_is_read_or_refused(data in prop::collection::vec(any::<u8>(), 0..2048)) {
        prop_assert_eq!(whip_offer(&data), Ok(()));
    }

    #[test]
    fn offers_with_sending_lines_of_every_kind_and_direction_keep_the_bounds(
        lines in prop::collection::vec(
            (
                prop::sample::select(vec!["audio", "video"]),
                prop::sample::select(vec!["sendonly", "recvonly", "sendrecv", "inactive"]),
                prop::sample::subsequence(vec!["opus/48000/2", "PCMU/8000", "PCMA/8000", "PCMA/16000", "G722/8000", "VP8/90000", "H264/90000", "H265/90000", "VP9/90000", "red/90000", "rtx/90000"], 0..6),
            ),
            1..6,
        ),
    ) {
        let sections: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(n, (kind, direction, codecs))| section(kind, &n.to_string(), direction, codecs))
            .collect();
        prop_assert_eq!(whip_offer(offer(&sections).as_bytes()), Ok(()));
    }
}
