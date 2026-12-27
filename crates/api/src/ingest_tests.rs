use super::*;
use oxrtc_core::ingest_names::NameRefusal;

#[test]
fn each_refusal_is_told_as_the_status_a_sender_can_act_on() {
    let expected = [
        (PublishRefusal::Disabled, StatusCode::FORBIDDEN),
        (PublishRefusal::NeedCredentials, StatusCode::FORBIDDEN),
        (PublishRefusal::BadCredentials, StatusCode::FORBIDDEN),
        (PublishRefusal::Forbidden, StatusCode::FORBIDDEN),
        (PublishRefusal::BadName(NameRefusal::Invalid), StatusCode::BAD_REQUEST),
        (PublishRefusal::NoSuchStream, StatusCode::NOT_FOUND),
        (PublishRefusal::AlreadyPublishing, StatusCode::CONFLICT),
        (PublishRefusal::TooManyPublishers, StatusCode::SERVICE_UNAVAILABLE),
        (PublishRefusal::TooManyFromAddress, StatusCode::SERVICE_UNAVAILABLE),
        (PublishRefusal::TooManyStreams, StatusCode::SERVICE_UNAVAILABLE),
        (PublishRefusal::TooManySources, StatusCode::SERVICE_UNAVAILABLE),
        (PublishRefusal::Unavailable, StatusCode::SERVICE_UNAVAILABLE),
    ];
    for (refusal, status) in expected {
        assert_eq!(refused(&refusal).status(), status, "{refusal:?}");
    }
}

#[test]
fn a_missing_stream_is_go2rtcs_words() {
    assert_eq!(refused(&PublishRefusal::NoSuchStream).message(), "stream not found");
}

#[test]
fn the_end_of_the_body_is_a_success_and_a_foreign_body_is_not() {
    assert_eq!(outcome(&Ok(()), "stream.ts", "cam").unwrap().status(), StatusCode::OK);
    assert_eq!(outcome(&Err(SourceError::Ended), "stream.ts", "cam").unwrap().status(), StatusCode::OK);
    let bad = outcome(&Err(SourceError::Protocol("no supported format".into())), "stream", "cam").unwrap_err();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let other = outcome(&Err(SourceError::Unsupported("flv".into())), "stream", "cam").unwrap_err();
    assert_eq!(other.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let quiet = outcome(&Err(SourceError::Stalled), "stream", "cam").unwrap_err();
    assert_eq!(quiet.status(), StatusCode::REQUEST_TIMEOUT);
}

#[test]
fn the_readers_take_transport_streams_and_bitstreams() {
    let registry = readers();
    assert!(registry.has(&Format::MpegTs { stride: 188 }));
    assert!(registry.has(&Format::H264));
    assert!(registry.has(&Format::Adts));
}
