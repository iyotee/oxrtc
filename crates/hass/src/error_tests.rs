use super::*;

#[test]
fn a_wrong_token_and_a_ban_are_auth_and_so_get_the_slow_backoff() {
    for status in [401, 403] {
        let e = HassError::from(WsError::Status(status));
        assert_eq!(e, HassError::AuthInvalid);
        assert_eq!(SourceError::from(e), SourceError::Auth);
    }
}

#[test]
fn a_starting_home_assistant_is_busy_and_a_refused_connection_is_retryable() {
    let busy = SourceError::from(HassError::from(WsError::Status(503)));
    assert!(matches!(busy, SourceError::Busy(_)), "{busy:?}");
    let down = SourceError::from(HassError::from(WsError::Connect("refused".into())));
    assert!(matches!(down, SourceError::Unreachable(_)), "{down:?}");
    assert!(down.is_retryable());
}

#[test]
fn not_found_is_declined_and_a_redirect_is_not_retried_as_is() {
    let gone = SourceError::from(HassError::NotFound("camera.x".into()));
    assert!(matches!(gone, SourceError::Declined(_)), "{gone:?}");
    let moved = SourceError::from(HassError::from(WsError::Status(301)));
    assert!(matches!(moved, SourceError::Unsupported(_)), "{moved:?}");
    assert!(!moved.is_retryable());
}

#[test]
fn what_home_assistant_says_is_cut_and_stripped() {
    let said = tidy(&format!("bad\u{1b}[31m{}", "x".repeat(500)));
    assert!(said.chars().count() <= MAX_MESSAGE_CHARS);
    assert!(!said.contains('\u{1b}'));
}
