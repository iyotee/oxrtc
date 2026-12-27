use super::*;

/// What FFmpeg 8 writes with `-sdp_file` for an H.264 and an Opus output.
const FFMPEG: &str = "SDP:\r\nv=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=No Name\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
a=tool:libavformat 62.3.100\r\nm=video 5004 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
a=fmtp:96 packetization-mode=1; sprop-parameter-sets=Z0IAH5WoFAFuQA==,aM48gA==; profile-level-id=42001F\r\n\
m=audio 5006 RTP/AVP 97\r\nb=AS:128\r\na=rtpmap:97 opus/48000/2\r\na=fmtp:97 sprop-stereo=1\r\n";

#[test]
fn reads_what_ffmpeg_writes() {
    // FFmpeg's file starts with an `SDP:` line that is not an SDP line: it is
    // the file's, and what the operator pastes is without it.
    let text = FFMPEG.strip_prefix("SDP:\r\n").unwrap();
    let sdp = parse(text.as_bytes()).unwrap();
    assert_eq!(sdp.medias.len(), 2);
    let video = &sdp.medias[0];
    assert_eq!((video.kind.as_str(), video.port, video.plain_rtp), ("video", 5004, true));
    let format = &video.formats[0];
    assert_eq!((format.pt, format.encoding.as_str(), format.clock_rate), (96, "H264", 90_000));
    assert!(format.fmtp.as_deref().unwrap().contains("sprop-parameter-sets=Z0IAH5WoFAFuQA==,aM48gA=="));
    let audio = &sdp.medias[1];
    let format = &audio.formats[0];
    assert_eq!((audio.port, format.pt, format.encoding.as_str()), (5006, 97, "opus"));
    assert_eq!((format.clock_rate, format.channels), (48_000, Some(2)));
    assert_eq!(sdp.group, None, "a unicast c= line is the sender's own address");
}

#[test]
fn a_static_payload_type_needs_no_rtpmap() {
    let sdp = parse(b"v=0\nm=audio 4000 RTP/AVP 8 0\nm=video 4002 RTP/AVP 26\n").unwrap();
    let audio = &sdp.medias[0].formats;
    assert_eq!((audio[0].encoding.as_str(), audio[0].clock_rate, audio[0].channels), ("PCMA", 8000, Some(1)));
    assert_eq!(audio[1].encoding, "PCMU");
    assert_eq!(sdp.medias[1].formats[0].encoding, "JPEG");
}

#[test]
fn a_multicast_group_and_its_source_filter_are_read() {
    let sdp = parse(
        b"v=0\nc=IN IP4 239.10.20.30/16\na=source-filter: incl IN IP4 239.10.20.30 192.168.1.5\nm=video 5000 RTP/AVP 96\na=rtpmap:96 H265/90000\n",
    )
    .unwrap();
    assert_eq!(sdp.group, Some("239.10.20.30".parse().unwrap()));
    assert_eq!(sdp.source, Some("192.168.1.5".parse().unwrap()));
    let sdp = parse(b"v=0\nm=video 5000 RTP/AVP 96\nc=IN IP6 ff02::1234\na=rtpmap:96 H264/90000\n").unwrap();
    assert_eq!(sdp.medias[0].group, Some("ff02::1234".parse().unwrap()));
    // An `excl` filter names senders to refuse, not the one to hear.
    let sdp = parse(b"v=0\na=source-filter: excl IN IP4 * 1.2.3.4\nm=video 5000 RTP/AVP 96\n").unwrap();
    assert_eq!(sdp.source, None);
}

#[test]
fn encrypted_rtp_is_kept_but_not_read() {
    let sdp = parse(b"m=video 5000 RTP/SAVP 96\na=rtpmap:96 H264/90000\n").unwrap();
    assert!(!sdp.medias[0].plain_rtp);
    assert!(sdp.medias[0].formats.is_empty());
}

#[test]
fn an_attribute_of_a_payload_type_the_line_does_not_list_is_ignored() {
    let sdp = parse(b"m=video 5000 RTP/AVP 96\na=rtpmap:97 H265/90000\na=fmtp:98 x=y\n").unwrap();
    assert_eq!(sdp.medias[0].formats.len(), 1);
    assert_eq!(sdp.medias[0].formats[0].clock_rate, 0, "a dynamic type with no rtpmap is not usable");
}

#[test]
fn the_limits_are_held() {
    assert_eq!(parse(&vec![b'a'; MAX_SDP_BYTES + 1]), Err(SdpError::TooLong));
    let many = "m=video 1 RTP/AVP 96\n".repeat(MAX_MEDIAS + 1);
    assert_eq!(parse(many.as_bytes()), Err(SdpError::TooManyMedias));
    let formats = (0..=MAX_FORMATS).map(|n| n.to_string()).collect::<Vec<_>>().join(" ");
    assert!(parse(format!("m=video 1 RTP/AVP {formats}\n").as_bytes()).is_err());
    let fmtp = format!("m=video 1 RTP/AVP 96\na=fmtp:96 {}\n", "x".repeat(MAX_FMTP_BYTES + 1));
    assert!(parse(fmtp.as_bytes()).is_err());
    assert_eq!(parse(b"v=0\ns=x\n"), Err(SdpError::NoMedia));
    assert_eq!(parse(&[0xff, 0xfe]), Err(SdpError::NotText));
}

#[test]
fn a_wrong_line_is_named_by_its_number_and_never_echoed() {
    for (text, line) in [
        ("v=0\nnonsense\n", 2),
        ("v=0\nm=video x RTP/AVP 96\n", 2),
        ("m=video 5000 RTP/AVP 200\n", 1),
        ("c=IN IP4 not-an-ip\nm=video 5000 RTP/AVP 96\n", 1),
        ("c=IN IP4 ::1\nm=video 5000 RTP/AVP 96\n", 1),
        ("m=video 5000 RTP/AVP 96\na=rtpmap:96 H264\n", 2),
        ("m=audio 5000 RTP/AVP 96\na=rtpmap:96 opus/48000/zero\n", 2),
    ] {
        let Err(SdpError::Line { line: got, .. }) = parse(text.as_bytes()) else { panic!("{text:?} was read") };
        assert_eq!(got, line, "{text:?}");
    }
    let error = parse(b"m=video secret-port RTP/AVP 96\n").unwrap_err().to_string();
    assert!(!error.contains("secret-port"), "{error}");
}

proptest::proptest! {
    #[test]
    fn any_bytes_are_read_or_refused_within_the_bounds(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..600)) {
        if let Ok(sdp) = parse(&bytes) {
            proptest::prop_assert!(sdp.medias.len() <= MAX_MEDIAS);
            for media in &sdp.medias {
                proptest::prop_assert!(media.formats.len() <= MAX_FORMATS);
            }
        }
    }
}
