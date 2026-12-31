//! go2rtc's WHIP, `POST /api/webrtc?dst=` (`internal/webrtc/server.go`
//! `syncHandler`, `inputWebRTC`), here because the publisher it goes to is the
//! fake of `/<name>/whip`. The pages of both layouts publish to it.

use super::*;

#[tokio::test]
async fn an_offer_on_dst_publishes_and_is_answered_201_with_the_session() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let reply = post(&api, "/api/webrtc?dst=cam", &[SDP, (header::USER_AGENT, b"OBS-Studio/32")], OFFER).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!(reply.text(), ANSWER);
    assert_eq!(reply.content_type(), "application/sdp");
    assert_eq!(reply.headers[header::LOCATION], format!("/api/webrtc/{RESOURCE}").as_str());
    assert_eq!(reply.headers["accept-patch"], "application/trickle-ice-sdpfrag");
    let seen = publisher.seen.lock().unwrap();
    assert_eq!(seen[0], ("cam".into(), OFFER.into(), Some("OBS-Studio/32".into()), PublishVia::Http));
    assert!(viewers.seen.lock().unwrap().is_empty(), "a publisher's offer never reaches the viewer backend");
}

/// go2rtc reads the body raw: `curl --data-binary` names it a form.
#[tokio::test]
async fn the_offer_is_the_body_whatever_its_media_type_says() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    for kind in [&b"application/x-www-form-urlencoded"[..], b"text/plain"] {
        let reply = post(&api, "/api/webrtc?dst=cam", &[(header::CONTENT_TYPE, kind)], OFFER).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    }
    let described = json!({"type": "offer", "sdp": OFFER}).to_string();
    let json_kind = [(header::CONTENT_TYPE, &b"application/json"[..])];
    let reply = post(&api, "/api/webrtc?dst=cam", &json_kind, &described).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json(), json!({"type": "answer", "sdp": ANSWER}));
    assert!(publisher.seen.lock().unwrap().iter().all(|seen| seen.1 == OFFER));
}

#[tokio::test]
async fn src_is_a_viewer_first_and_an_empty_src_is_none() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let reply = post(&api, "/api/webrtc?src=&dst=cam", &[SDP], OFFER).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!(publisher.seen.lock().unwrap().len(), 1);
    let reply = post(&api, "/api/webrtc?src=cam&dst=cam", &[SDP], OFFER).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!((viewers.seen.lock().unwrap().len(), publisher.seen.lock().unwrap().len()), (1, 1));
    let neither = post(&api, "/api/webrtc?dst=", &[SDP], OFFER).await;
    assert_eq!(neither.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_publisher_is_refused_in_plain_text_with_the_statuses_of_the_layout() {
    let (viewers, publisher) = fakes();
    let served = api(&viewers, &publisher);
    let reply = post(&served, "/api/webrtc?dst=nostream", &[SDP], OFFER).await;
    assert_eq!((reply.status, reply.text().as_str()), (StatusCode::NOT_FOUND, "stream not found"));
    assert!(publisher.seen.lock().unwrap().is_empty());
    let large = "a".repeat(70 * 1024);
    let reply = post(&served, "/api/webrtc?dst=cam", &[SDP], &large).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", reply.text());

    for (error, status, words) in [
        (PublishError::BadOffer("sdp: no".into()), StatusCode::BAD_REQUEST, "sdp: no"),
        (PublishError::NoUsableTrack("nothing".into()), StatusCode::NOT_ACCEPTABLE, "nothing"),
        (PublishError::Unsupported("not here".into()), StatusCode::NOT_IMPLEMENTED, "not here"),
    ] {
        let api = api(&viewers, &FakePublisher::new(Err(error)));
        let reply = post(&api, "/api/webrtc?dst=cam", &[SDP], OFFER).await;
        assert_eq!((reply.status, reply.text().as_str()), (status, words));
    }
    for (error, status) in
        [(PublishError::AlreadyPublishing, StatusCode::CONFLICT), (PublishError::Busy, StatusCode::SERVICE_UNAVAILABLE)]
    {
        let api = api(&viewers, &FakePublisher::new(Err(error)));
        let reply = post(&api, "/api/webrtc?dst=cam", &[SDP], OFFER).await;
        assert_eq!(reply.status, status, "{}", reply.text());
        assert_eq!(reply.headers.contains_key(header::RETRY_AFTER), status == StatusCode::SERVICE_UNAVAILABLE);
    }
}

#[tokio::test]
async fn a_publisher_needs_the_credential() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let reply = api.send_with(Method::POST, "/api/webrtc?dst=cam", OFFER.into(), None, &[SDP]).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(publisher.seen.lock().unwrap().is_empty());
}

/// go2rtc's other two methods: `DELETE ?id=` (200, 404, 400 without an id) and
/// `OPTIONS` (204).
#[tokio::test]
async fn the_session_ends_by_go2rtcs_delete_and_options_answers_204() {
    let (viewers, publisher) = fakes();
    let api = api(&viewers, &publisher);
    let reply = api.call(Method::DELETE, &format!("/api/webrtc?id={RESOURCE}")).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(viewers.closed.lock().unwrap().as_slice(), [RESOURCE]);
    assert_eq!(api.call(Method::DELETE, "/api/webrtc?id=nobody").await.status, StatusCode::NOT_FOUND);
    for none in ["/api/webrtc", "/api/webrtc?id="] {
        assert_eq!(api.call(Method::DELETE, none).await.status, StatusCode::BAD_REQUEST, "{none}");
    }
    let reply = api.call(Method::OPTIONS, "/api/webrtc").await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
}
