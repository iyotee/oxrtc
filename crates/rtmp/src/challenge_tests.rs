use super::*;

// The values below were captured from FFmpeg 8.0.1 reading
// `rtmp://alice:secretpw@127.0.0.1:<port>/live/stream1` from a stand-in server
// that rejected `connect` with the descriptions used here (CLI2, D92): FFmpeg's
// second `connect` carried the application and the query asserted.
const SALT: &str = "c2FsdHNhbHQ=";
const CHALLENGE: &str = "Y2hhbGxlbmdl";
const OPAQUE: &str = "b3BhcXVl";

fn adobe_description(user: &str, salt: &str, challenge: &str, opaque: &str) -> String {
    format!(
        "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=needauth&user={user}&salt={salt}&challenge={challenge}&opaque={opaque}"
    )
}

fn alice<'a>() -> Credentials<'a> {
    Credentials { user: "alice", password: "secretpw", app: "live", publishing: true }
}

fn answer(description: &str, who: &Credentials<'_>, nonce: &str) -> String {
    let Rejection::NeedAuth(challenge) = parse_rejection(description) else { panic!("not a challenge: {description}") };
    challenge.answer(who, nonce).unwrap()
}

#[test]
fn adobe_matches_what_ffmpeg_sent() {
    let description = adobe_description("alice", SALT, CHALLENGE, OPAQUE);
    assert_eq!(
        answer(&description, &alice(), "9c93c1be"),
        "?authmod=adobe&user=alice&challenge=9c93c1be&response=J6neik/0X1Z8ySOaJNe+Yw==&opaque=b3BhcXVl"
    );
}

#[test]
fn adobe_answers_for_the_user_the_server_names() {
    let description = adobe_description("bob", SALT, CHALLENGE, OPAQUE);
    assert_eq!(
        answer(&description, &alice(), "7b736468"),
        "?authmod=adobe&user=bob&challenge=7b736468&response=I9JggpkUtWE+GnmJY/nHeg==&opaque=b3BhcXVl"
    );
}

#[test]
fn adobe_with_no_challenge_and_no_opaque_matches_ffmpeg() {
    let description = adobe_description("alice", SALT, "", "");
    assert_eq!(
        answer(&description, &alice(), "82b4bcdf"),
        "?authmod=adobe&user=alice&challenge=82b4bcdf&response=eYpi5w+9jFfL0UgpRw8GAA==&opaque="
    );
}

/// The one place the answer differs from FFmpeg's, on purpose: a server that
/// sends a challenge and an empty opaque value. FFmpeg mixes the empty opaque
/// (captured: `UKVEIhtdA4Db3rLSygteDg==`); Adobe's scheme, and rtmpdump, mix the
/// challenge when there is no opaque value.
#[test]
fn adobe_mixes_the_challenge_when_the_opaque_value_is_empty() {
    let description = adobe_description("alice", SALT, CHALLENGE, "");
    let query = answer(&description, &alice(), "7027d15f");
    assert_eq!(query, "?authmod=adobe&user=alice&challenge=7027d15f&response=x3L/FX2180+GWRCtkPhiLQ==&opaque=");
    assert_ne!(query, "?authmod=adobe&user=alice&challenge=7027d15f&response=UKVEIhtdA4Db3rLSygteDg==&opaque=");
}

#[test]
fn an_empty_adobe_challenge_asks_for_the_user_first() {
    let description = adobe_description("", "", "", "");
    let Rejection::NeedAuth(Challenge::Adobe(adobe)) = parse_rejection(&description) else { panic!() };
    assert!(adobe.asks_for_user());
    assert_eq!(Challenge::Adobe(adobe).answer(&alice(), "9c93c1be").unwrap(), "?authmod=adobe&user=alice");
}

#[test]
fn llnw_user_step_matches_what_ffmpeg_sent() {
    let description = "[ AccessManager.Reject ] : [ code=403 need auth; authmod=llnw ] : ?reason=needauth&user=&nonce=";
    assert_eq!(answer(description, &alice(), "0a1b2c3d"), "?authmod=llnw&user=alice");
}

/// The digest is HTTP-digest shaped (realm `live`, qop `auth`, the verb and the
/// application as the URI); the expected values were computed apart, with
/// Python's `hashlib`, not by this code. FFmpeg's own step three was not
/// reached against the stand-in (see D92), so this one is not captured.
#[test]
fn llnw_digest_is_the_documented_one() {
    let description = "[ AccessManager.Reject ] : [ code=403 need auth; authmod=llnw ] : ?reason=needauth&user=alice&nonce=nonce123456";
    assert_eq!(
        answer(description, &alice(), "0a1b2c3d"),
        "?authmod=llnw&user=alice&nonce=nonce123456&cnonce=0a1b2c3d&nc=00000001&response=e17a96b61c74f5f0918b0099d057f610"
    );
    let playing = Credentials { publishing: false, ..alice() };
    assert!(answer(description, &playing, "0a1b2c3d").ends_with("&response=2c095e94eb716621fb89162415d8c6ed"));
}

#[test]
fn a_refusal_of_the_credentials_is_final() {
    let bad = "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=authfailed&user=alice";
    assert_eq!(parse_rejection(bad), Rejection::Failed(Failure::BadCredentials));
    let nobody = "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=nosuchuser&user=zed";
    assert_eq!(parse_rejection(nobody), Rejection::Failed(Failure::NoSuchUser));
    let other = "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=expired&user=zed";
    assert_eq!(parse_rejection(other), Rejection::Failed(Failure::Other("expired".to_owned())));
}

#[test]
fn what_is_not_a_challenge_is_unsupported() {
    for text in [
        "",
        "Connection failed",
        "[ AccessManager.Reject ] : [ authmod=basic ] : ?reason=needauth&user=a",
        "[ AccessManager.Reject ] : [ authmod=adobe ] : no query",
        "[ authmod=adobe ] : ?reason=needauth&salt=with space",
        "[ authmod=adobe ] : ?reason=needauth&salt=a?b",
        "[ authmod=adobe ] : ?reason=needauth&salt=a#b",
        "[ authmod=adobe ] : ?reason=",
    ] {
        assert_eq!(parse_rejection(text), Rejection::Unsupported, "{text:?}");
    }
}

#[test]
fn a_hostile_description_is_bounded() {
    let huge = "x".repeat(MAX_FIELD + 1);
    assert_eq!(parse_rejection(&adobe_description("alice", &huge, "", "")), Rejection::Unsupported);
    // Text past the bound is not read: the challenge sits after 2 KiB of filler.
    let late = format!("{}{}", "é".repeat(MAX_DESCRIPTION), adobe_description("alice", SALT, CHALLENGE, OPAQUE));
    assert_eq!(parse_rejection(&late), Rejection::Unsupported);
}

#[test]
fn a_user_that_would_break_the_query_is_refused() {
    let description = adobe_description("", SALT, CHALLENGE, OPAQUE);
    let Rejection::NeedAuth(challenge) = parse_rejection(&description) else { panic!() };
    for user in ["", "a&b", "a?b", "a#b", "a b", "a\u{0}b"] {
        let who = Credentials { user, ..alice() };
        assert_eq!(challenge.answer(&who, "9c93c1be"), Err(AuthError::InvalidUser), "{user:?}");
    }
    for nonce in ["", "xyz", "0123456789abcdef0123456789abcdef0"] {
        assert_eq!(challenge.answer(&alice(), nonce), Err(AuthError::InvalidNonce), "{nonce:?}");
    }
}

#[test]
fn the_password_is_hidden_from_debug_and_from_the_answer() {
    assert!(!format!("{:?}", alice()).contains("secretpw"));
    let query = answer(&adobe_description("alice", SALT, CHALLENGE, OPAQUE), &alice(), "9c93c1be");
    assert!(!query.contains("secretpw"));
}

#[test]
fn the_query_joins_the_application() {
    assert_eq!(with_query("live", "?authmod=adobe&user=a"), "live?authmod=adobe&user=a");
    assert_eq!(with_query("live?x=1", "?authmod=adobe&user=a"), "live?x=1&authmod=adobe&user=a");
    assert_eq!(with_query("", "?authmod=llnw&user=a"), "?authmod=llnw&user=a");
}

#[test]
fn client_challenges_are_eight_hex_digits_and_differ() {
    let (a, b) = (client_challenge().unwrap(), client_challenge().unwrap());
    assert_eq!(a.len(), 8);
    assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}

#[test]
fn the_first_answer_of_a_media_server_asks_who_the_client_is() {
    let who = Credentials { user: "alice", password: "secret", app: "live", publishing: false };
    for scheme in ["adobe", "llnw"] {
        let text = format!("[ AccessManager.Reject ] : [ code=403 need auth; authmod={scheme} ] : ");
        let Rejection::NeedAuth(challenge) = parse_rejection(&text) else { panic!("{text}") };
        let answer = challenge.answer(&who, "0123abcd").unwrap();
        assert_eq!(answer, format!("?authmod={scheme}&user=alice"));
    }
    assert_eq!(parse_rejection("code=403 need auth; authmod=other"), Rejection::Unsupported);
    assert_eq!(parse_rejection("authmod=adobe"), Rejection::Unsupported);
}
