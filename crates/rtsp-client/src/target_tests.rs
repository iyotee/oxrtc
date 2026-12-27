use super::*;

const PORTS: &[u16] = &[8554, 18_123];
const DEFAULT: Duration = Duration::from_secs(15);

fn target(raw: &str) -> Result<Target, SpecError> {
    parse(
        &SourceSpec::parse(raw).unwrap(),
        PORTS,
        Defaults { stall_timeout: DEFAULT, transport: ClientTransport::Tcp, udp: UdpSettings::default(), bind: None },
    )
}

fn camera(raw: &str) -> CameraTarget {
    match target(raw).unwrap() {
        Target::Camera(c) => *c,
        Target::Loopback { .. } => panic!("{raw} taken for a loopback"),
    }
}

fn loopback(raw: &str) -> (String, String) {
    match target(raw).unwrap() {
        Target::Loopback { name, query } => (name, query),
        Target::Camera(c) => panic!("{raw} taken for a camera: {c:?}"),
    }
}

#[test]
fn our_own_ports_on_loopback_hosts_are_the_relay() {
    for host in ["127.0.0.1", "localhost", "LOCALHOST", "[::1]", "127.0.0.2"] {
        let (name, query) = loopback(&format!("rtsp://{host}:8554/camera_1_src?video#timeout=20"));
        assert_eq!(name, "camera_1_src", "{host}");
        assert_eq!(query, "video", "{host}");
    }
    assert_eq!(loopback("rtsp://127.0.0.1:18123/cam?video=h264&audio=opus").1, "video=h264&audio=opus");
    assert_eq!(loopback("rtsp://127.0.0.1:8554/cam").1, "");
}

#[test]
fn other_ports_hosts_and_tls_are_cameras() {
    for raw in [
        "rtsp://127.0.0.1:9554/cam",
        "rtsp://127.0.0.1/cam",
        "rtsp://192.168.1.10:8554/cam",
        "rtsp://camera.local:8554/cam",
        "rtsps://127.0.0.1:8554/cam",
    ] {
        let c = camera(raw);
        assert_eq!(c.tls, raw.starts_with("rtsps"), "{raw}");
    }
    assert_eq!(camera("rtsp://cam/live").url.port(), None);
}

#[test]
fn credentials_are_decoded_and_removed_from_the_url() {
    let c = camera("rtsp://admin:p%40ss%3Aw0rd@192.168.1.100:554/live/ch00_0?x=1#timeout=15");
    let creds = c.creds.unwrap();
    assert_eq!(creds.username, "admin");
    assert_eq!(creds.password, "p@ss:w0rd");
    assert_eq!(c.url.as_str(), "rtsp://192.168.1.100:554/live/ch00_0?x=1");
    assert_eq!(c.url.username(), "");
    assert_eq!(c.url.password(), None);

    let c = camera("rtsp://admin:p@ss@cam/live");
    assert_eq!(c.creds.unwrap().password, "p@ss");
    assert_eq!(c.url.as_str(), "rtsp://cam/live");

    let c = camera("rtsp://user@cam/live");
    let creds = c.creds.unwrap();
    assert_eq!((creds.username.as_str(), creds.password.as_str()), ("user", ""));

    assert!(camera("rtsp://cam/live").creds.is_none());
}

#[test]
fn debug_never_shows_credentials() {
    let c = camera("rtsp://admin:hunter2@cam/live");
    let shown = format!("{c:?}");
    assert!(!shown.contains("hunter2") && !shown.contains("admin"), "{shown}");
}

#[test]
fn timeout_fragment_sets_the_stall_timeout() {
    assert_eq!(camera("rtsp://cam/live#timeout=20").stall_timeout, Duration::from_secs(20));
    assert_eq!(camera("rtsp://cam/live#raw#timeout=3").stall_timeout, Duration::from_secs(3));
    assert_eq!(camera("rtsp://cam/live").stall_timeout, DEFAULT);
    assert_eq!(camera("rtsp://cam/live#timeout=3600").stall_timeout, Duration::from_secs(3600));
    for bad in
        ["rtsp://cam/x#timeout=", "rtsp://cam/x#timeout=abc", "rtsp://cam/x#timeout=0", "rtsp://cam/x#timeout=3601"]
    {
        assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
    }
}

#[test]
fn bad_urls_are_refused() {
    for bad in ["rtsp:", "rtsp:cam", "rtsp:///live", "rtsp://", "rtsp://[zz]/x", "rtsp://cam:99999/x"] {
        assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad} accepted");
    }
}

#[test]
fn bad_percent_encoding_in_credentials_is_refused() {
    assert!(matches!(target("rtsp://admin:%FF%FE@cam/x"), Err(SpecError::Invalid(_))));
}

#[test]
fn user_names_that_cannot_be_a_header_are_refused() {
    // SourceSpec refuses raw control characters; percent-decoding must not
    // bring them back into the Digest header retina builds.
    for bad in
        ["rtsp://a%0D%0Ab:pw@cam/x", "rtsp://ad%00min:pw@cam/x", "rtsp://jos%C3%A9:pw@cam/x", "rtsp://a%22b:pw@cam/x"]
    {
        assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
    }
    // The password is never written into a header as is: anything goes.
    assert_eq!(camera("rtsp://admin:p%0A%C3%A9%22@cam/x").creds.unwrap().password, "p\n\u{e9}\"");
    assert_eq!(camera("rtsp://my%20user:pw@cam/x").creds.unwrap().username, "my user");
}

#[test]
fn refusal_messages_never_quote_the_password() {
    for bad in ["rtsp://admin:hunter2@[zz]/x", "rtsp://admin:hunter2@cam:99999/x", "rtsp://a:hunter2@c/x#timeout=x"] {
        let Err(SpecError::Invalid(why)) = target(bad) else { panic!("{bad} accepted") };
        assert!(!why.contains("hunter2"), "{why}");
    }
}

#[test]
fn only_verify_turns_the_check_of_the_certificate_on() {
    for (raw, verify) in [
        ("rtsps://cam/x", false),
        ("rtsps://cam/x#insecure", false),
        ("rtsps://cam/x#verify", true),
        ("rtsps://cam/x#verify=1#timeout=5", true),
        ("rtsps://cam/x#verify=0", false),
        ("rtsps://cam/x#verify=false", false),
    ] {
        let camera = camera(raw);
        assert_eq!((camera.tls, camera.verify), (true, verify), "{raw}");
    }
    assert!(!camera("rtsp://cam/x").verify);
    for bad in ["rtsps://cam/x#verify#insecure", "rtsp://cam/x#verify"] {
        assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
    }
}

const DIGEST: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

#[test]
fn media_chooses_the_tracks_a_camera_source_takes() {
    assert_eq!(camera("rtsp://cam/x").media, MediaFilter::ALL);
    assert_eq!(camera("rtsp://cam/x#media=video").media, MediaFilter { video: true, audio: false });
    assert_eq!(camera("rtsps://cam/x#media=audio#verify").media, MediaFilter { video: false, audio: true });
    assert_eq!(camera("rtsp://cam/x#media=video,audio").media, MediaFilter::ALL);
    for bad in ["none", "", "videos", "video#media=audio"] {
        assert!(matches!(target(&format!("rtsp://cam/x#media={bad}")), Err(SpecError::Invalid(_))), "{bad}");
    }
}

#[test]
fn media_of_a_stream_of_this_server_is_its_query() {
    assert_eq!(loopback("rtsp://127.0.0.1:8554/cam#media=audio"), ("cam".into(), "audio".into()));
    assert_eq!(loopback("rtsp://127.0.0.1:8554/cam#media=video"), ("cam".into(), "video".into()));
    assert_eq!(loopback("rtsp://127.0.0.1:8554/cam#media=video,audio").1, "");
    assert!(matches!(target("rtsp://127.0.0.1:8554/cam?video#media=audio"), Err(SpecError::Invalid(_))));
}

#[test]
fn a_fingerprint_pins_an_rtsps_certificate_and_nothing_else_is_said_beside_it() {
    let pinned = camera(&format!("rtsps://cam/x#fingerprint=sha256:{DIGEST}#timeout=5"));
    assert_eq!(pinned.pin, Fingerprint::parse(DIGEST).ok());
    assert!(!pinned.verify);
    assert_eq!(camera("rtsps://cam/x").pin, None);
    for bad in [
        format!("rtsps://cam/x#fingerprint=sha256:{DIGEST}#verify"),
        format!("rtsps://cam/x#fingerprint={DIGEST}#insecure"),
        format!("rtsp://cam/x#fingerprint={DIGEST}"),
        "rtsps://cam/x#fingerprint=sha256:00".to_owned(),
        "rtsps://cam/x#fingerprint".to_owned(),
    ] {
        assert!(matches!(target(&bad), Err(SpecError::Invalid(_))), "{bad}");
    }
    let shown = format!("{pinned:?}");
    assert!(!shown.contains("admin"), "{shown}");
}

#[test]
fn rtspx_is_tls_that_is_never_checked_and_dials_554_as_go2rtc_does() {
    let c = camera("rtspx://admin:pw@cam/live?x=1#timeout=5");
    assert!(c.tls && !c.verify, "{c:?}");
    assert_eq!((c.tls_port, c.scheme), (554, "rtspx"));
    // Once connected go2rtc names the scheme rtsps: so does the request line.
    assert_eq!(c.url.as_str(), "rtsps://cam/live?x=1");
    let secure = camera("rtsps://cam/live");
    assert_eq!((secure.tls_port, secure.scheme), (322, "rtsps"));
    assert_eq!(camera("rtsp://cam/live").scheme, "rtsp");
    assert_eq!(camera("rtspx://cam:8322/live").url.port(), Some(8322));
    assert!(camera("rtspx://cam/x#insecure").tls);
    for bad in ["rtspx://cam/x#verify", "rtspx://cam/x#verify=1#insecure"] {
        assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
    }
    // Not our own relay, whatever the host and port.
    assert!(matches!(target("rtspx://127.0.0.1:8554/cam"), Ok(Target::Camera(_))));
}

#[test]
fn the_options_that_say_how_it_is_read_are_parsed_with_the_url() {
    let c = camera("rtsp://cam/x#transport=tcp#media=video#backchannel=0");
    assert_eq!(c.transport.name(), "tcp");
    assert_eq!(c.media, MediaFilter { video: true, audio: false });
    assert_eq!(camera("rtsp://cam/x").media, MediaFilter::ALL);
    assert!(matches!(target("rtsp://cam/x#transport=multicast"), Err(SpecError::Unsupported(_))));
    let udp = camera("rtsp://cam/x#transport=udp#any_port");
    assert_eq!((udp.transport.name(), udp.any_port, udp.udp), ("udp", true, UdpSettings::default()));
    assert!(!camera("rtsp://cam/x#transport=udp").any_port);
    assert!(matches!(target("rtsp://cam/x#any_port"), Err(SpecError::Invalid(_))), "any_port is UDP's");
    // The speaker is asked for unless the source says not (F12A3).
    assert!(camera("rtsp://cam/x").talk.enabled && camera("rtsp://cam/x#backchannel=1").talk.enabled);
    assert!(!c.talk.enabled);
    assert!(matches!(target("rtsp://cam/x#talk_transport=udp"), Err(SpecError::Unsupported(_))));
    assert!(matches!(target("rtsp://cam/x#media=text"), Err(SpecError::Invalid(_))));
    // A loopback relay takes none of it: the stream it names has its own.
    assert!(matches!(target("rtsp://127.0.0.1:8554/cam#transport=udp"), Ok(Target::Loopback { .. })));
}

#[test]
fn loopback_hosts() {
    assert!(is_loopback_host("127.0.0.1"));
    assert!(is_loopback_host("[::1]"));
    assert!(is_loopback_host("localhost"));
    assert!(!is_loopback_host("192.168.1.1"));
    assert!(!is_loopback_host("localhost.evil.com"));
    assert!(!is_loopback_host("[::2]"));
}
