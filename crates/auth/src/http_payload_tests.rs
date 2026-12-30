#![allow(clippy::expect_used)]

use std::net::IpAddr;

use oxrtc_core::auth::{Action, AuthRequest, Credentials, DigestAlgorithm, DigestResponse, Protocol};

use super::*;

fn request<'a>(action: Action, protocol: Protocol, credentials: Credentials) -> AuthRequest<'a> {
    let ip: IpAddr = "::ffff:192.0.2.7".parse().expect("address");
    AuthRequest::new(action, "cam1", protocol, ip).with_credentials(credentials)
}

fn password(user: &str, pass: &str) -> Credentials {
    Credentials::Password { user: user.into(), pass: pass.into() }
}

fn triple(credentials: Credentials) -> (String, String, String) {
    let request = request(Action::Read, Protocol::Hls, credentials);
    let payload = of(&request, false).expect("sendable");
    (payload.user, payload.password, payload.token)
}

#[test]
fn the_ten_keys_are_mediamtx_s_and_nothing_more() {
    let mut request = request(Action::Read, Protocol::Rtsp, password("alice", "pw"));
    request.query = "a=1";
    request.user_agent = "Lavf/62";
    request.session = Some("s1");
    let json = serde_json::to_string(&of(&request, false).expect("sendable")).expect("json");
    assert_eq!(
        json,
        r#"{"ip":"192.0.2.7","user":"alice","password":"pw","token":"pw","action":"read","path":"cam1","protocol":"rtsp","id":"s1","query":"a=1","userAgent":"Lavf/62"}"#
    );
}

#[test]
fn an_absent_session_is_null_and_extended_adds_four_keys() {
    let mut request = request(Action::Read, Protocol::Hls, Credentials::None);
    request.secure = true;
    request.host = Some("cam.lan");
    let value = serde_json::to_value(of(&request, true).expect("sendable")).expect("json");
    let map = value.as_object().expect("object");
    assert_eq!(map.len(), 14);
    assert!(map["id"].is_null());
    assert_eq!(map["listener"], "hls");
    assert_eq!(map["secure"], true);
    assert_eq!(map["host"], "cam.lan");
    assert!(map["forwardedFor"].is_null());
}

#[test]
fn the_token_is_the_bearer_else_the_password() {
    assert_eq!(triple(Credentials::Token("abc".into())), (String::new(), String::new(), "abc".into()));
    assert_eq!(triple(Credentials::Token("a:b".into())), ("a".into(), "b".into(), "b".into()));
    assert_eq!(triple(Credentials::Token("a:b:c".into())), (String::new(), String::new(), "a:b:c".into()));
    assert_eq!(triple(password("u", "p")), ("u".into(), "p".into(), "p".into()));
}

#[test]
fn the_query_token_is_read_for_rtsp_and_rtmp_only() {
    let token = |protocol, query| {
        let mut request = request(Action::Read, protocol, Credentials::None);
        request.query = query;
        of(&request, false).expect("sendable").token
    };
    assert_eq!(token(Protocol::Rtsp, "token=t%3D1+x"), "t=1 x");
    assert_eq!(token(Protocol::Rtmp, "jwt=old"), "old");
    assert_eq!(token(Protocol::Rtsp, "jwt=old&token=new"), "new");
    assert_eq!(token(Protocol::Rtsp, "token=a&token=b"), "");
    assert_eq!(token(Protocol::Rtsp, "token=a;x=1"), "");
    assert_eq!(token(Protocol::Rtsp, "token=%zz"), "");
    for protocol in [Protocol::Hls, Protocol::Webrtc, Protocol::Http, Protocol::Srt, Protocol::Moq] {
        assert_eq!(token(protocol, "token=tok1"), "", "{protocol:?}");
    }
}

#[test]
fn the_control_actions_have_no_protocol() {
    for action in [Action::Api, Action::Metrics, Action::Pprof, Action::Config] {
        let request = request(action, Protocol::Http, Credentials::None);
        assert_eq!(of(&request, false).expect("sendable").protocol, "", "{action:?}");
    }
    let request = request(Action::Streams, Protocol::Http, Credentials::None);
    assert_eq!(of(&request, false).expect("sendable").protocol, "http");
}

#[test]
fn a_proof_a_backend_cannot_check_is_never_sent() {
    let digest = DigestResponse {
        username: "alice".into(),
        realm: "oxrtc".into(),
        nonce: "n".into(),
        uri: "rtsp://h/cam1".into(),
        method: "DESCRIBE".into(),
        response: "0".repeat(32),
        qop: None,
        nc: None,
        cnonce: None,
        algorithm: DigestAlgorithm::Md5,
    };
    for credentials in [Credentials::Digest(Box::new(digest)), Credentials::ProxyUser("alice".into())] {
        let request = request(Action::Read, Protocol::Rtsp, credentials);
        assert!(of(&request, false).is_err());
    }
}
