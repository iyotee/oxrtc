use super::*;

const SDP: &str = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=No Name\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
m=audio 5006 RTP/AVP 97\r\na=rtpmap:97 opus/48000/2\r\n\
m=video 5004 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 packetization-mode=1;profile-level-id=42e01f\r\n";

fn encoded(text: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}

fn plan(raw: &str) -> Result<RtpPlan, SpecError> {
    RtpPlan::parse(&SourceSpec::parse(raw).unwrap(), 4096)
}

fn message(raw: &str) -> String {
    plan(raw).unwrap_err().to_string()
}

#[test]
fn an_sdp_gives_the_tracks_video_first() {
    let plan = plan(&format!("rtp://0.0.0.0:5004#sdp={}", encoded(SDP))).unwrap();
    assert_eq!(plan.addrs, ["0.0.0.0:5004".parse().unwrap()]);
    let codecs: Vec<_> = plan.tracks.iter().map(|t| (t.codec, t.pt, t.socket)).collect();
    assert_eq!(codecs, [(Codec::H264, 96, 0), (Codec::Opus, 97, 0)]);
    assert_eq!(plan.tracks[0].depacketizer.fmtp.as_deref(), Some("packetization-mode=1;profile-level-id=42e01f"));
    assert_eq!((plan.rcvbuf_kib, plan.max_pps, plan.timeout), (4096, DEFAULT_MAX_PPS, None));
}

#[test]
fn the_audio_port_moves_the_sound_to_its_own_socket() {
    let plan = plan(&format!("udp+rtp://127.0.0.1:5004#audio_port=5006#sdp={}", encoded(SDP))).unwrap();
    assert_eq!(plan.addrs.len(), 2);
    assert_eq!(plan.addrs[1].port(), 5006);
    assert_eq!(plan.tracks.iter().map(|t| t.socket).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn the_query_names_the_sender_and_the_interface() {
    let plan = plan("rtp://239.1.2.3:5004?source=10.0.0.5&interface=all#video=h264").unwrap();
    assert_eq!(plan.source, Some("10.0.0.5".parse().unwrap()));
    assert_eq!(plan.interface, Interface::All);
    let sdp = String::from(
        "v=0\r\nc=IN IP4 232.1.2.3/16\r\na=source-filter: incl IN IP4 232.1.2.3 10.9.8.7\r\nm=video 5004 RTP/AVP 96\r\na=rtpmap:96 H265/90000\r\n",
    );
    let ssm = plan_from(&format!("rtp://232.1.2.3:5004#sdp={}", encoded(&sdp)));
    assert_eq!(ssm.source, Some("10.9.8.7".parse().unwrap()), "the SDP's source filter is the default");
    assert_eq!(ssm.tracks[0].codec, Codec::H265);
}

fn plan_from(raw: &str) -> RtpPlan {
    plan(raw).unwrap()
}

#[test]
fn the_shorthands_have_their_defaults() {
    let plan = plan("rtp://[::1]:5004#video=h265/100#audio=pcma").unwrap();
    assert_eq!(plan.addrs[0].port(), 5004);
    let got: Vec<_> = plan.tracks.iter().map(|t| (t.codec, t.pt, t.depacketizer.clock_rate.get())).collect();
    assert_eq!(got, [(Codec::H265, 100, 90_000), (Codec::Pcma, 8, 8000)]);
    let opus = plan_from("rtp://0.0.0.0:5004#audio=opus");
    assert_eq!((opus.tracks[0].pt, opus.tracks[0].depacketizer.clock_rate.get()), (97, 48_000));
    let aac =
        plan_from("rtp://0.0.0.0:5004#audio=aac#audio_fmtp=mode=AAC-hbr;config=1190#audio_rate=44100#audio_channels=2");
    assert_eq!(aac.tracks[0].codec, Codec::Aac);
    assert_eq!(aac.tracks[0].depacketizer.clock_rate.get(), 44_100);
}

#[test]
fn options_are_read_and_bounded() {
    let plan = plan_from("rtp://0.0.0.0:5004#video=h264#buffer=0#max_pps=100#timeout=20");
    assert_eq!((plan.rcvbuf_kib, plan.max_pps, plan.timeout), (0, 100, Some(Duration::from_secs(20))));
    assert!(message("rtp://0.0.0.0:5004#video=h264#buffer=99999999").contains("at most"));
    assert!(message("rtp://0.0.0.0:5004#video=h264#timeout=0").contains("timeout"));
    assert!(message("rtp://0.0.0.0:5004#video=h264#max_pps=x").contains("#max_pps"));
}

#[test]
fn what_is_wrong_is_said_without_echoing_the_spec() {
    for (raw, needle) in [
        ("rtp://0.0.0.0:5004", "needs to be told its media"),
        ("rtp://0.0.0.0#video=h264", "IP address and a port"),
        ("rtp://localhost:5004#video=h264", "IP address and a port"),
        ("rtp://0.0.0.0:0#video=h264", "port must not be 0"),
        ("rtp://0.0.0.0:5004?source=nope#video=h264", "?source="),
        ("rtp://0.0.0.0:5004?interface=#video=h264x", "not an encoding"),
        ("rtp://0.0.0.0:5004#video=vp8", "not an encoding"),
        ("rtp://0.0.0.0:5004#video=h264/200", "0 to 127"),
        ("rtp://0.0.0.0:5004#audio=aac", "#audio_fmtp"),
        ("rtp://0.0.0.0:5004#sdp=@@@", "base64url"),
        ("rtp://0.0.0.0:5004#sdp=aGVsbG8#video=h264", "give one"),
        ("rtp://0.0.0.0:5004#video=h264#audio_port=5004", "other than the URL"),
        ("rtp://0.0.0.0:5004#video=h264#audio_port=5006", "no audio"),
        ("rtp://0.0.0.0:5004#video=h264#media=audio", "all out"),
    ] {
        assert!(message(raw).contains(needle), "{raw}: {}", message(raw));
    }
}

#[test]
fn two_media_on_one_payload_type_need_two_ports() {
    let text = "v=0\r\nm=video 5004 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\nm=audio 5006 RTP/AVP 96\r\na=rtpmap:96 opus/48000/2\r\n";
    assert!(message(&format!("rtp://0.0.0.0:5004#sdp={}", encoded(text))).contains("same payload type"));
    plan_from(&format!("rtp://0.0.0.0:5004#audio_port=5006#sdp={}", encoded(text)));
}

#[test]
fn the_media_option_leaves_a_kind_out() {
    let plan = plan_from(&format!("rtp://0.0.0.0:5004#media=video#sdp={}", encoded(SDP)));
    assert_eq!(plan.tracks.len(), 1);
    assert_eq!(plan.tracks[0].codec, Codec::H264);
}
