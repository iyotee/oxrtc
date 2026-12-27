use std::time::Duration;

use oxrtc_core::{NameRefusal, PublishRefusal};
use rtsp_types::StatusCode;

use super::*;

#[test]
fn timeout_is_read_from_the_query_and_held_to_its_bounds() {
    assert_eq!(timeout_of("timeout=30"), Some(Duration::from_secs(30)));
    assert_eq!(timeout_of("a=b&timeout=5&c=d"), Some(Duration::from_secs(5)));
    assert_eq!(timeout_of("timeout=0"), Some(Duration::from_secs(MIN_TIMEOUT_SECONDS)));
    assert_eq!(timeout_of("timeout=99999999"), Some(Duration::from_secs(MAX_TIMEOUT_SECONDS)));
    assert_eq!(timeout_of("timeout=-3"), None);
    assert_eq!(timeout_of("timeout=abc"), None);
    assert_eq!(timeout_of("mytimeout=5"), None);
    assert_eq!(timeout_of(""), None);
}

#[test]
fn every_refusal_has_an_answer_that_tells_no_more_than_it_must() {
    assert_eq!(status_of(&PublishRefusal::Disabled), StatusCode::Forbidden);
    assert_eq!(status_of(&PublishRefusal::Forbidden), StatusCode::Forbidden);
    assert_eq!(status_of(&PublishRefusal::NoSuchStream), StatusCode::NotFound);
    assert_eq!(status_of(&PublishRefusal::AlreadyPublishing), StatusCode::BadRequest);
    assert_eq!(status_of(&PublishRefusal::BadName(NameRefusal::Invalid)), StatusCode::BadRequest);
    for full in [
        PublishRefusal::TooManyPublishers,
        PublishRefusal::TooManyFromAddress,
        PublishRefusal::TooManyStreams,
        PublishRefusal::TooManySources,
        PublishRefusal::Unavailable,
    ] {
        assert_eq!(status_of(&full), StatusCode::ServiceUnavailable, "{full}");
    }
}
