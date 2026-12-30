use super::*;

#[test]
fn the_per_address_limits_reach_every_listener() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let (configured, _) = oxrtc_api::config::parse(
        "api:
  max_connections: 700
  max_connections_per_ip: 3
rtsp:
  max_connections: 1100
  max_connections_per_ip: 4
webrtc:
  max_sessions: 200
  max_sessions_per_ip: 5
",
    )
    .unwrap();
    assert_eq!(serve_limits(&configured).max_connections, 700);
    assert_eq!(rtsp_config(&configured, addr).max_connections, 1100);
    assert_eq!(serve_limits(&configured).max_connections_per_ip, 3);
    assert_eq!(rtsp_config(&configured, addr).max_connections_per_ip, 4);
    assert_eq!(webrtc_config(&configured, addr).max_sessions_per_ip, 5);
    assert_eq!(webrtc_config(&configured, addr).max_sessions, 200);
    let unset = Config::default();
    assert_eq!(serve_limits(&unset), ServeLimits::default());
    assert_eq!(rtsp_config(&unset, addr).max_connections, oxrtc_rtsp_server::DEFAULT_MAX_CONNECTIONS);
    assert_eq!(rtsp_config(&unset, addr).max_connections_per_ip, oxrtc_rtsp_server::DEFAULT_MAX_CONNECTIONS_PER_IP);
    assert_eq!(webrtc_config(&unset, addr).max_sessions_per_ip, oxrtc_webrtc::DEFAULT_MAX_SESSIONS_PER_IP);
    assert_eq!(webrtc_config(&unset, addr).max_sessions, oxrtc_webrtc::DEFAULT_MAX_SESSIONS);
}

#[test]
fn the_pull_connector_follows_webrtc_max_pull_sessions() {
    let (configured, _) = oxrtc_api::config::parse("webrtc:\n  max_pull_sessions: 3\n").unwrap();
    assert_eq!(pull_connector(&configured).max_sessions(), 3);
    assert_eq!(pull_connector(&Config::default()).max_sessions(), oxrtc_core::DEFAULT_MAX_PULL_SESSIONS);
}

#[test]
fn the_pull_timeouts_follow_their_webrtc_keys() {
    use std::time::Duration;
    let unset = pull_defaults(&Config::default().webrtc).timeouts;
    assert_eq!(unset, oxrtc_core::PeerTimeouts::default());
    let (configured, _) = oxrtc_api::config::parse(
        "webrtc:\n  pull_stun_timeout_ms: 1500\n  pull_handshake_timeout_ms: 20000\n  pull_tracks_timeout_ms: 700\n  pull_tcp_after_ms: 750\n",
    )
    .unwrap();
    let timeouts = pull_defaults(&configured.webrtc).timeouts;
    assert_eq!(timeouts.stun_gather, Duration::from_millis(1500));
    assert_eq!(timeouts.handshake, Duration::from_millis(20_000));
    assert_eq!(timeouts.tracks_gather, Duration::from_millis(700));
    assert_eq!(timeouts.tcp_after, Duration::from_millis(750));
}

#[test]
fn the_rtsp_transports_reach_the_rtsp_server() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    assert_eq!(rtsp_config(&Config::default(), addr).transports, vec![LowerTransport::Tcp]);
    let (configured, _) = oxrtc_api::config::parse("rtsp:\n  transports: [tcp]\n").unwrap();
    assert_eq!(rtsp_config(&configured, addr).transports, vec![LowerTransport::Tcp]);
}

#[test]
fn lip_sync_and_the_sound_bound_reach_the_webrtc_server() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let unset = webrtc_config(&Config::default(), addr).playout;
    assert_eq!(unset, oxrtc_webrtc::Playout::default());
    assert!(unset.lip_sync && !unset.pace_sound, "lip sync on, the sound not paced (W1b review)");
    assert_eq!(unset.sound_late_max, Some(oxrtc_webrtc::DEFAULT_SOUND_LATE_MAX));
    let parsed = |text: &str| webrtc_config(&oxrtc_api::config::parse(text).unwrap().0, addr).playout;
    let live = parsed("webrtc:\n  lip_sync: false\n  max_sound_late_ms: 250\n");
    assert!(!live.lip_sync);
    assert_eq!(live.sound_late_max, Some(std::time::Duration::from_millis(250)));
    assert_eq!(parsed("webrtc:\n  max_sound_late_ms: 0\n").sound_late_max, None, "0: all the sound is sent");
}

/// `webrtc.sound_lag_ms` (D30, W1c): absent, the server's default, inside
/// what the owner allowed (20 to 40 ms); `0` dates the sound when it arrived;
/// and the file takes no more than the WebRTC server gives.
#[test]
fn the_sound_lag_reaches_the_webrtc_server() {
    use std::time::Duration;
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let parsed = |text: &str| webrtc_config(&oxrtc_api::config::parse(text).unwrap().0, addr).playout;
    let unset = webrtc_config(&Config::default(), addr).playout.sound_lag;
    assert_eq!(unset, oxrtc_webrtc::DEFAULT_SOUND_LAG);
    assert!((Duration::from_millis(20)..=Duration::from_millis(40)).contains(&unset), "{unset:?}");
    assert_eq!(parsed("webrtc:\n  sound_lag_ms: 0\n").sound_lag, Duration::ZERO, "0: dated when it arrived");
    assert_eq!(parsed("webrtc:\n  sound_lag_ms: 25\n").sound_lag, Duration::from_millis(25));
    assert_eq!(parsed("webrtc:\n  sound_lag_ms:\n").sound_lag, unset, "empty: the default");
    assert_eq!(Duration::from_millis(oxrtc_api::config::MAX_SOUND_LAG_MS), oxrtc_webrtc::MAX_SOUND_LAG);
}

/// `webrtc.stall_hold_ms` (D70, W8): absent, the owner's half second; `0`
/// never holds a picture for a late keyframe; and the file takes no more than
/// the WebRTC server gives.
#[test]
fn the_stall_hold_reaches_the_webrtc_server() {
    use std::time::Duration;
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let parsed = |text: &str| webrtc_config(&oxrtc_api::config::parse(text).unwrap().0, addr).playout;
    let unset = webrtc_config(&Config::default(), addr).playout.stall_hold_max;
    assert_eq!(unset, Duration::from_millis(500), "the owner's answer of 2026-12-01");
    assert_eq!(parsed("webrtc:\n  stall_hold_ms: 0\n").stall_hold_max, Duration::ZERO, "0: never held");
    assert_eq!(parsed("webrtc:\n  stall_hold_ms: 300\n").stall_hold_max, Duration::from_millis(300));
    assert_eq!(parsed("webrtc:\n  stall_hold_ms:\n").stall_hold_max, unset, "empty: the default");
    assert_eq!(Duration::from_millis(oxrtc_api::config::MAX_STALL_HOLD_MS), oxrtc_webrtc::MAX_STALL_HOLD);
}

#[test]
fn the_stream_limits_and_queue_budgets_reach_the_hub() {
    let (configured, warnings) = oxrtc_api::config::parse(
        "api:
  max_streams: 40
  max_consumers_per_stream: 12
  max_frame_mib: 16
  gop_cache_mib: 24
  idle_grace_ms: 3000
  transcode_idle_grace_ms: 0
rtsp:
  queue_max_mib: 64
  queue_max_seconds: 20
webrtc:
  queue_max_seconds: 1
publish:
  max_total: 3
",
    )
    .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let limits = hub_limits(&configured);
    let defaults = Limits::default();
    let expected = Limits {
        max_streams: 40,
        max_consumers_per_stream: 12,
        max_frame_bytes: 16 << 20,
        gop_cache_bytes: 24 << 20,
        idle_grace: Duration::from_secs(3),
        transcode_idle_grace: Duration::ZERO,
        recorder_queue: QueueBudget { max_bytes: 64 << 20, max_age: Duration::from_secs(20) },
        // A part left out keeps its default.
        live_queue: QueueBudget { max_age: Duration::from_secs(1), ..defaults.live_queue },
        push: oxrtc_core::PushLimits { max_total: 3, ..defaults.push },
        ..defaults.clone()
    };
    assert_eq!(limits, expected);
    assert_eq!(hub_limits(&Config::default()), defaults, "a file written for go2rtc keeps every default");
}

#[test]
fn the_ice_servers_reach_the_webrtc_server_as_openivr_writes_them() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    // openIVR's _write_config, once Remote Access is paired.
    let (configured, _) = oxrtc_api::config::parse(
        "webrtc:
  listen: ':8555'
  candidates: [192.168.1.42]
  ice_servers:
  - urls: ['stun:relay.example.org:3478', 'turn:relay.example.org:3478?transport=udp']
    username: '1700000000:site'
    credential: c2VjcmV0
",
    )
    .unwrap();
    let webrtc = webrtc_config(&configured, addr);
    assert_eq!(webrtc.ice_servers.len(), 1);
    assert_eq!(webrtc.ice_servers[0].urls.len(), 2);
    assert_eq!(webrtc.ice_servers[0].username.as_deref(), Some("1700000000:site"));
    assert_eq!(webrtc.ice_servers[0].credential.as_deref(), Some("c2VjcmV0"));
    assert!(webrtc.tcp, "ICE-TCP on the UDP port, as go2rtc");
    assert!(!format!("{webrtc:?}").contains("c2VjcmV0"), "the credential is not printed");
}

/// A transcode's answer is held for no longer than its FFmpeg waits, and
/// how long that is the operator may have written (`ffmpeg.timeout`).
#[test]
fn the_rtsp_server_is_told_how_long_the_transcodes_ffmpeg_waits() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let told = |text: &str| rtsp_config(&oxrtc_api::config::parse(text).unwrap().0, addr).transcode_timeout;
    assert_eq!(told(""), Duration::from_secs(5));
    assert_eq!(told("ffmpeg:\n  bin: ffmpeg\n  timeout: 3\n"), Duration::from_secs(3));
    assert_eq!(told("ffmpeg:\n  timeout: '12'\n"), Duration::from_secs(12));
}

#[test]
fn the_ffmpeg_binary_is_the_configured_one_then_the_environment_then_the_path() {
    let env = || Some(OsString::from("C:/env/ffmpeg.exe"));
    assert_eq!(ffmpeg_bin(Some(Path::new("/opt/ffmpeg")), env()), PathBuf::from("/opt/ffmpeg"));
    assert_eq!(ffmpeg_bin(None, env()), PathBuf::from("C:/env/ffmpeg.exe"));
    assert_eq!(ffmpeg_bin(None, Some(OsString::new())), PathBuf::from("ffmpeg"));
    assert_eq!(ffmpeg_bin(None, None), PathBuf::from("ffmpeg"));
}

/// The H.264 transcode of an H.265 camera is sized by the camera's picture,
/// read from its SPS (libx265's, FFmpeg 8.0.1): four x264 threads for
/// 3840x2160, D49's two for 1080p and for a camera whose SPS is not known.
#[test]
fn the_h264_transcode_is_sized_by_the_camera_s_picture() {
    use oxrtc_core::{Codec, CodecParams, TrackInfo};
    let hex = |s: &str| -> bytes::Bytes {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<u8>>().into()
    };
    let camera = |sps: &str| {
        TrackInfo::video(Codec::H265).with_params(CodecParams::H265 {
            vps: bytes::Bytes::from_static(&[0x40, 0x01]),
            sps: hex(sps),
            pps: bytes::Bytes::from_static(&[0x44, 0x01]),
        })
    };
    let uhd = camera("420101016000000300900000030000030096a001e020021c596e92930bc05a020000030002000003003210");
    let full_hd = camera("420101016000000300900000030000030078a003c08010e596566924caf0168080000003008000000c84");
    assert_eq!(h264_transcode_source("cam", Some(&uhd)).as_deref(), Some("ffmpeg:cam#video=h264#threads=4"));
    assert_eq!(h264_transcode_source("cam", Some(&full_hd)).as_deref(), Some("ffmpeg:cam#video=h264"));
    assert_eq!(
        h264_transcode_source("cam", Some(&TrackInfo::video(Codec::H265))).as_deref(),
        Some("ffmpeg:cam#video=h264")
    );
    assert_eq!(h264_transcode_source("cam", None).as_deref(), Some("ffmpeg:cam#video=h264"));
    let jpeg = TrackInfo::video(Codec::Jpeg);
    assert_eq!(h264_transcode_source("cam", Some(&jpeg)).as_deref(), Some("ffmpeg:cam#video=h264"));
    let unserved = TrackInfo::video(Codec::PassVideo);
    assert_eq!(h264_transcode_source("cam", Some(&unserved)), None);
}

/// The RTSP server's deadlines and `rtsp.pkt_size` (P7), and the API's, reach
/// their servers; the bounds the file's parser holds are the servers' own.
#[test]
fn the_deadlines_and_the_payload_size_reach_the_servers() {
    use std::time::Duration;
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let unset = rtsp_config(&Config::default(), addr);
    let defaults = oxrtc_rtsp_server::RtspServerConfig::default();
    assert_eq!(
        (unset.request_timeout, unset.session_timeout, unset.setup_play_timeout, unset.max_payload),
        (defaults.request_timeout, defaults.session_timeout, defaults.setup_play_timeout, defaults.max_payload)
    );
    let (set, _) = oxrtc_api::config::parse(
        "rtsp:
  request_timeout_seconds: 4
  session_timeout_seconds: 90
  setup_play_timeout_seconds: 2
  pkt_size: 1400
api:
  head_timeout_seconds: 3
  idle_timeout_seconds: 100
",
    )
    .unwrap();
    let rtsp = rtsp_config(&set, addr);
    assert_eq!(
        (rtsp.request_timeout, rtsp.session_timeout, rtsp.setup_play_timeout, rtsp.max_payload),
        (Duration::from_secs(4), Duration::from_secs(90), Duration::from_secs(2), 1400)
    );
    let serve = serve_limits(&set);
    assert_eq!((serve.head_timeout, serve.idle_timeout), (Duration::from_secs(3), Duration::from_secs(100)));
    // The parser's bounds are the RTSP server's.
    assert_eq!(oxrtc_api::config::MIN_PKT_SIZE, oxrtc_rtsp_server::MIN_PKT_SIZE);
    assert_eq!(oxrtc_api::config::MAX_PKT_SIZE, oxrtc_rtsp_server::MAX_PKT_SIZE);
    assert_eq!(oxrtc_api::config::MIN_UDP_MAX_PAYLOAD, oxrtc_rtsp_server::MIN_MAX_DATAGRAM);
    assert_eq!(oxrtc_api::config::MAX_UDP_MAX_PAYLOAD, oxrtc_rtsp_server::DEFAULT_MAX_DATAGRAM);
    assert_eq!(oxrtc_api::config::MAX_UDP_BUFFER_KIB, oxrtc_rtsp_server::MAX_BUFFER_KIB);
    assert_eq!(defaults.max_payload, 1200);
}

#[test]
fn the_file_and_the_rtsp_client_name_the_same_transports() {
    use oxrtc_rtsp_client::ClientTransport;
    // The file's list (the API crate knows no RTSP client) is the client's own.
    assert_eq!(oxrtc_api::config::RTSP_CLIENT_TRANSPORTS, ClientTransport::CHOICES);
    for name in ClientTransport::CHOICES {
        let (config, said) = oxrtc_api::config::parse(&format!("rtsp:\n  client:\n    transport: {name}\n")).unwrap();
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(ClientTransport::parse(&config.rtsp.client.transport).map(ClientTransport::as_str), Some(name));
    }
    assert_eq!(ClientTransport::default().as_str(), oxrtc_api::config::RtspClientSection::default().transport);
}

/// A pusher that holds its destination until it is stopped.
struct Holds;

impl oxrtc_core::PushDriver for Holds {
    fn schemes(&self) -> &[&'static str] {
        &["to"]
    }

    fn run(
        self: Arc<Self>,
        session: oxrtc_core::PushSession,
    ) -> oxrtc_core::BoxFuture<'static, Result<(), oxrtc_core::PushError>> {
        Box::pin(async move {
            session.cancelled().cancelled().await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn the_pushes_of_the_file_start_and_one_refused_stops_no_other() {
    let (config, said) = oxrtc_api::config::parse(
        "streams:
  porch:
publish:
  porch: [\"to://a.example/k1\", \"nothing://a.example/k2\", \"not-an-address\"]
  later: \"to://a.example/k3\"
",
    )
    .unwrap();
    assert!(said.is_empty(), "{said:?}");
    let mut drivers = Drivers::new();
    drivers.register_push(Arc::new(Holds));
    let hub = Hub::new(drivers, hub_limits(&config));
    add_streams(&hub, &config, &crate::paths::plan(&config).unwrap());
    add_pushes(&hub, &config);
    let pushes = hub.pushes();
    let listed: Vec<(&str, &str, bool)> =
        pushes.iter().map(|p| (p.stream.as_str(), p.url.as_str(), p.configured)).collect();
    assert_eq!(listed, [("porch", "to://a.example/k1", true), ("later", "to://a.example/k3", true)]);
    assert_eq!(pushes[1].state, oxrtc_core::PushState::Waiting, "its stream does not exist yet");
    hub.shutdown();
}

#[test]
fn the_udp_keys_reach_the_rtsp_server() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 8554));
    let off = rtsp_config(&Config::default(), addr);
    assert!(off.udp.is_none(), "UDP is off unless rtsp.udp_listen says where");
    let (on, _) =
        oxrtc_api::config::parse("rtsp:\n  udp_listen: \":8000\"\n  udp_max_payload: 1400\n  udp_buffer_kib: 256\n")
            .unwrap();
    let rtsp = rtsp_config(&on, addr);
    let udp = rtsp.udp.unwrap();
    assert_eq!((udp.listen.port(), udp.max_datagram, udp.buffer_kib), (8000, 1400, 256));
    assert_eq!(rtsp.transports, vec![LowerTransport::Tcp, LowerTransport::Udp]);
    let (defaults, _) = oxrtc_api::config::parse("rtsp:\n  udp_listen: \"127.0.0.1:8000\"\n").unwrap();
    let udp = rtsp_config(&defaults, addr).udp.unwrap();
    assert_eq!((udp.max_datagram, udp.buffer_kib), (1472, 512));
    // An address that is none is refused by the start.
    let (bad, _) = oxrtc_api::config::parse("rtsp:\n  udp_listen: \"nowhere\"\n").unwrap();
    assert!(udp_settings(&bad).unwrap_err().contains("rtsp.udp_listen"));
}

#[test]
fn the_publishers_keys_reach_the_webrtc_server_and_default_to_the_documented_values() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 0));
    let (configured, warnings) = oxrtc_api::config::parse(
        "webrtc:
  max_publishers: 3
  max_publishers_per_ip: 2
  publish_max_mbps: 0
  track_gather_timeout_ms: 1500
  handshake_timeout_ms: 4000
",
    )
    .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let publish = webrtc_config(&configured, addr).publish;
    assert_eq!((publish.max_publishers, publish.max_publishers_per_ip, publish.max_mbps), (3, 2, 0));
    assert_eq!(publish.track_gather_timeout, std::time::Duration::from_millis(1500));
    assert_eq!(publish.handshake_timeout, std::time::Duration::from_millis(4000));
    assert_eq!(webrtc_config(&Config::default(), addr).publish, oxrtc_webrtc::PublishConfig::default());
    for bad in ["publish_max_mbps: -1", "publish_max_mbps: lots", "max_publishers: 0", "handshake_timeout_ms: 0"] {
        assert!(oxrtc_api::config::parse(&format!("webrtc:\n  {bad}\n")).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn a_record_path_that_cannot_name_a_segment_stops_the_start_naming_the_key() {
    let (config, _) = oxrtc_api::config::parse(
        "api:\n  listen: \"127.0.0.1:0\"\n  username: admin\n  password: s3cret-api\nrtsp:\n  listen: \"127.0.0.1:0\"\nwebrtc:\n  listen: \"127.0.0.1:0\"\n  candidates: []\n\
         record:\n  enabled: true\n  path: ./recordings/%path/fixed\n",
    )
    .unwrap();
    let error = App::start(&config, None).await.unwrap_err().to_string();
    assert!(error.contains("record.path"), "{error}");
}
