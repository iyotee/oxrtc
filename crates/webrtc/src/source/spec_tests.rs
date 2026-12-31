#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::sync::Arc;

use super::*;
use crate::source::testing::Scripted;

fn registry() -> DialectRegistry {
    let mut registry = DialectRegistry::standard();
    registry.register(DialectKey::vendor(Signalling::Http, "milestone"), Arc::new(Scripted::new()));
    registry
}

fn read(text: &str) -> Result<Parsed, SpecError> {
    parse(&SourceSpec::parse(text).unwrap(), &registry())
}

fn ok(text: &str) -> Parsed {
    read(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn refused(text: &str) -> String {
    match read(text) {
        Err(SpecError::Invalid(reason) | SpecError::Unsupported(reason)) => reason,
        Err(other) => panic!("{text}: {other}"),
        Ok(_) => panic!("{text} was accepted"),
    }
}

#[test]
fn go2rtcs_spellings_pick_their_dialect_by_the_address() {
    let whep = ok("webrtc:http://cam.local:1984/api/webrtc?src=hall");
    assert_eq!(whep.key, DialectKey::plain(Signalling::Http));
    assert_eq!(whep.url, "http://cam.local:1984/api/webrtc?src=hall");
    assert_eq!(ok("webrtc:https://cam.local/api/webrtc?src=hall").key, DialectKey::plain(Signalling::Http));
    let ws = ok("webrtc:ws://cam.local:1984/api/ws?src=hall");
    assert_eq!(ws.key, DialectKey::plain(Signalling::Ws));
    assert_eq!(ok("webrtc:wss://cam.local/api/ws?src=hall").url, "wss://cam.local/api/ws?src=hall");
}

#[test]
fn mediamtxs_spellings_are_whep_over_http_and_tls() {
    let plain = ok("whep://cam.local:8889/hall/whep");
    assert_eq!(
        (plain.key, plain.url.as_str()),
        (DialectKey::plain(Signalling::Http), "http://cam.local:8889/hall/whep")
    );
    assert_eq!(ok("wheps://cam.local/hall/whep").url, "https://cam.local/hall/whep");
}

#[test]
fn the_scheme_and_the_host_are_checked_before_anything_is_dialled() {
    for bad in [
        "webrtc:rtsp://cam/x",
        "webrtc:cam.local/x",
        "webrtc:",
        "webrtc:http://",
        "webrtc:http:///path",
        "webrtc:http://:8080/x",
        "webrtc:http://user@/x",
        "whep://",
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_known_vendor_format_without_its_dialect_is_refused_naming_the_step() {
    for (text, step) in [
        ("webrtc:ws://cam/#format=openipc", "WS5"),
        ("webrtc:ws://cam/#format=switchbot", "WS5"),
        ("webrtc:http://bridge/signaling/cam#format=wyze", "WS6"),
    ] {
        assert!(matches!(read(text), Err(SpecError::Unsupported(r)) if r.contains(step)), "{text}");
    }
}

#[test]
fn a_registered_vendor_dialect_is_the_one_a_format_picks() {
    let milestone = ok("webrtc:https://xprotect.local/api#format=milestone");
    assert_eq!(milestone.key, DialectKey::vendor(Signalling::Http, "milestone"));
    assert_eq!(milestone.dialect.name(), "scripted");
}

#[test]
fn a_format_on_the_wrong_transport_or_scheme_or_unknown_is_refused() {
    assert!(refused("webrtc:ws://cam/x#format=milestone").contains("http(s)"));
    assert!(refused("webrtc:http://cam/x#format=kinesis").contains("ws(s)"));
    assert!(refused("webrtc:http://cam/x#format=nonsense").contains("milestone"));
    assert!(refused("whep://cam/x#format=milestone").contains("whep"));
    assert!(refused("webrtc:http://cam/x#format=wyze#format=wyze").contains("once"));
}

#[test]
fn the_defaults_are_the_references_own() {
    let options = ok("webrtc:http://cam/x").options;
    assert_eq!(options.stall_timeout, DEFAULT_STALL);
    assert!(options.token.is_none() && options.headers.is_empty() && !options.insecure);
    assert_eq!((options.stun_timeout, options.handshake_timeout, options.tracks_timeout), (None, None, None));
    assert_eq!(
        (options.trickle, options.ice_policy, options.admission),
        (Trickle::Auto, IcePolicy::All, Admission::Strict)
    );
    assert!(options.codecs.is_none() && options.ice_servers.is_empty() && options.client_id.is_none());
}

#[test]
fn every_fragment_is_read() {
    let digest = "ab".repeat(32);
    let text = format!(
        "whep://cam/x#token=abc.def#header=X-Site: north#header=Accept-Language: fr#timeout=30#insecure\
         #dtls_fingerprint=sha256:{digest}#stun_timeout=3#handshake_timeout=20#tracks_timeout=4\
         #trickle=1#ice=relay#candidates=any#media=video#codecs=h264,h265\
         #ice_servers={{\"urls\":\"stun:s.example.net\"}}#client_id=viewer-7"
    );
    let options = ok(&text).options;
    assert_eq!(options.token.as_ref().map(oxrtc_core::Secret::expose), Some("abc.def"));
    assert_eq!(options.headers.len(), 2);
    assert_eq!(options.stall_timeout, Duration::from_secs(30));
    assert!(options.insecure && options.tls_pin.is_none());
    assert_eq!(options.dtls_pin.unwrap().to_string(), format!("sha256:{digest}"));
    assert_eq!(options.stun_timeout, Some(Duration::from_secs(3)));
    assert_eq!(options.handshake_timeout, Some(Duration::from_secs(20)));
    assert_eq!(options.tracks_timeout, Some(Duration::from_secs(4)));
    assert_eq!(
        (options.trickle, options.ice_policy, options.admission),
        (Trickle::On, IcePolicy::Relay, Admission::Any)
    );
    assert_eq!(options.media, MediaFilter { video: true, audio: false });
    assert_eq!(options.codecs, Some(vec![Codec::H264, Codec::H265]));
    assert_eq!(options.ice_servers.len(), 1);
    assert_eq!(options.client_id.as_deref(), Some("viewer-7"));
}

#[test]
fn the_certificate_pin_is_read_and_contradicts_insecure() {
    let digest = "cd".repeat(32);
    assert!(ok(&format!("wheps://cam/x#fingerprint=sha256:{digest}")).options.tls_pin.is_some());
    assert!(refused(&format!("wheps://cam/x#fingerprint=sha256:{digest}#insecure")).contains("contradict"));
}

#[test]
fn trickle_takes_auto_0_and_1() {
    let trickle = |v: &str| ok(&format!("whep://cam/x#trickle={v}")).options.trickle;
    assert_eq!((trickle("auto"), trickle("0"), trickle("1")), (Trickle::Auto, Trickle::Off, Trickle::On));
    assert!(refused("whep://cam/x#trickle=maybe").contains("auto, 0 or 1"));
}

#[test]
fn an_unknown_fragment_is_refused_naming_the_ones_that_are_read() {
    let reason = refused("whep://cam/x#tokn=abc");
    assert!(reason.contains("#tokn") && reason.contains("token") && reason.contains("handshake_timeout"), "{reason}");
    assert!(!reason.contains("abc"), "the value is never quoted: {reason}");
    let long = refused(&format!("whep://cam/x#{}=1", "k".repeat(500)));
    assert!(long.len() < 600, "a long key is cut");
}

#[test]
fn a_fragment_a_dialect_reads_is_accepted_only_for_it() {
    let mut registry = registry();
    registry.register(
        DialectKey::vendor(Signalling::Http, "milestone"),
        Arc::new(Scripted { fragments: &["cameraId"], ..Scripted::new() }),
    );
    let read = |text: &str| parse(&SourceSpec::parse(text).unwrap(), &registry);
    let parsed = read("webrtc:https://x/api#format=milestone#cameraId=7").unwrap();
    assert_eq!(parsed.options.spec().fragment("cameraId"), Some("7"));
    assert!(read("webrtc:https://x/api#cameraId=7").is_err(), "the plain dialect does not read it");
}

#[test]
fn a_repeated_single_valued_fragment_is_refused() {
    for key in ["token=a", "timeout=5", "ice=all", "trickle=1", "codecs=h264", "client_id=a", "stun_timeout=2"] {
        let reason = refused(&format!("whep://cam/x#{key}#{key}"));
        assert!(reason.contains("once"), "{key}: {reason}");
    }
}

#[test]
fn values_out_of_range_are_refused_with_their_bound() {
    for bad in ["0", "121", "x", "-1", "1.5", ""] {
        for key in ["stun_timeout", "handshake_timeout", "tracks_timeout"] {
            assert!(refused(&format!("whep://cam/x#{key}={bad}")).contains("1 to 120"), "{key}={bad}");
        }
    }
    assert!(read("whep://cam/x#timeout=0").is_err());
    assert!(read("whep://cam/x#timeout=3601").is_err());
    assert!(read(&format!("whep://cam/x#token={}", "t".repeat(MAX_TOKEN_BYTES + 1))).is_err());
    assert!(read("whep://cam/x#token=has space").is_err());
    assert!(read(&format!("whep://cam/x#client_id={}", "c".repeat(MAX_CLIENT_ID_BYTES + 1))).is_err());
    assert!(read("whep://cam/x#ice=public").is_err());
    assert!(read("whep://cam/x#candidates=all").is_err());
}

#[test]
fn headers_are_bounded_and_a_token_beside_an_authorization_header_is_refused() {
    let nine: String = (0..9).map(|i| format!("#header=X-N{i}: v")).collect();
    assert!(read(&format!("whep://cam/x{nine}")).is_err());
    assert!(read("whep://cam/x#header=Host: evil").is_err());
    assert!(read("whep://cam/x#header=Content-Length: 5").is_err());
    assert!(refused("whep://cam/x#token=a#header=Authorization: Bearer b").contains("one"));
    assert!(read("whep://cam/x#header=Authorization: Bearer b").is_ok());
}

#[test]
fn the_codec_list_names_what_webrtc_carries() {
    assert!(read("whep://cam/x#codecs=h264,opus,pcma,pcmu,hevc").is_ok());
    for bad in ["jpeg", "aac", "l16", "vp8", "h264,vp9", ""] {
        assert!(read(&format!("whep://cam/x#codecs={bad}")).is_err(), "{bad}");
    }
}

#[test]
fn the_offer_asks_for_video_then_audio_in_the_cores_order() {
    let lines = ok("whep://cam/x").options.offer_media();
    assert_eq!(lines.len(), 2);
    assert_eq!((lines[0].kind, lines[0].direction), (MediaKind::Video, PeerDirection::RecvOnly));
    assert_eq!(lines[0].codecs, vec![Codec::H265, Codec::H264]);
    assert_eq!(lines[1].codecs, vec![Codec::Opus, Codec::Pcma, Codec::Pcmu]);
}

#[test]
fn media_and_codecs_narrow_the_offer_and_may_not_empty_it() {
    let audio = ok("whep://cam/x#media=audio").options.offer_media();
    assert_eq!(audio.len(), 1);
    assert_eq!(audio[0].kind, MediaKind::Audio);
    let only = ok("whep://cam/x#codecs=h264,pcmu").options.offer_media();
    assert_eq!((only[0].codecs.clone(), only[1].codecs.clone()), (vec![Codec::H264], vec![Codec::Pcmu]));
    assert!(refused("whep://cam/x#media=audio#codecs=h264").contains("nothing to pull"));
    assert!(refused("whep://cam/x#media=video#codecs=opus").contains("nothing to pull"));
}

#[test]
fn no_refusal_quotes_a_value() {
    for text in [
        "whep://cam/x#token=SECRETVALUE1 2",
        "whep://cam/x#header=Authorization: SECRETVALUE#header=Host: SECRETVALUE",
        "whep://cam/x#ice_servers=[{\"urls\":\"stun:SECRETVALUE\",\"credential\":\"SECRETVALUE\"}]",
        "whep://cam/x#ice_servers=SECRETVALUE",
        "whep://cam/x#dtls_fingerprint=SECRETVALUE",
        "whep://cam/x#fingerprint=SECRETVALUE",
        "whep://cam/x#codecs=SECRETVALUE",
        "whep://cam/x#trickle=SECRETVALUE",
        "whep://cam/x#client_id=SECRETVALUE\u{e9}",
    ] {
        if let Err(error) = read(text) {
            assert!(!error.to_string().contains("SECRETVALUE"), "{text}: {error}");
        }
    }
}

#[test]
fn httpx_is_https_with_no_certificate_check_and_a_pin_still_holds() {
    let registry = DialectRegistry::standard();
    let read = |text: &str| parse(&SourceSpec::parse(text).unwrap(), &registry).unwrap();
    let milestone = "webrtc:httpx://xp.lan/api#format=milestone#username=u#password=p#cameraId=c";
    let parsed = read(milestone);
    assert_eq!(parsed.url, "https://xp.lan/api");
    assert!(parsed.options.insecure);
    let pinned = read(&format!("webrtc:httpx://h/p#fingerprint={}", "ab".repeat(32)));
    assert!(pinned.options.tls_pin.is_some() && !pinned.options.insecure);
}
