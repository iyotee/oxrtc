#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::fault::Side;
use crate::soap::{Envelope, EnvelopeBuilder, Version};

const NOW: i64 = 1_796_120_130; // 2026-12-01T10:15:30Z
const USER: &str = "admin";
const PASS: &str = "s3cret pass";

/// A known answer made by an independent implementation, Python's `hashlib`:
/// `base64(sha1(base64decode(nonce) + created + password))`. (The
/// vectors that count are the ones the real client library emits:
/// `tests/zeep_vectors.rs`.)
#[test]
fn a_known_answer_from_an_independent_implementation() {
    let nonce = STANDARD.decode("WScqanjCEAC4mQoBE07sAQ==").expect("base64");
    assert_eq!(password_digest(&nonce, "2003-07-16T01:24:32Z", "taadtaadpstcsm"), "AtYMdWClJo7PIuTpqmhmEEoEZyc=");
}

fn header(form: PasswordForm, nonce: [u8; 16], at: i64, clock: DeviceClock) -> String {
    build_header(USER, PASS, form, &nonce, at, clock)
}

fn token(form: PasswordForm, nonce: [u8; 16], at: i64) -> Token {
    Token::parse_bytes(header(form, nonce, at, DeviceClock::ZERO).as_bytes()).expect("parses")
}

fn check(t: &Token, now: i64, cache: &mut NonceCache) -> Result<(), AuthFault> {
    verify(t, USER, PASS, now, Window::default(), cache, true)
}

#[test]
fn a_built_digest_header_reads_back_and_verifies() {
    let h = header(PasswordForm::Digest, [7; 16], NOW, DeviceClock::ZERO);
    assert!(h.contains("2026-12-01T10:15:30Z"), "{h}");
    let t = Token::parse_bytes(h.as_bytes()).expect("parses");
    assert_eq!(t.username, USER);
    assert_eq!(t.created.as_deref(), Some("2026-12-01T10:15:30Z"));
    assert_eq!(t.nonce.as_ref().expect("nonce").bytes, vec![7u8; 16]);
    let Password::Digest(d) = &t.password else { panic!("not a digest: {t:?}") };
    assert_eq!(d, &password_digest(&[7; 16], "2026-12-01T10:15:30Z", PASS));
    assert_eq!(check(&t, NOW, &mut NonceCache::new()), Ok(()));
}

#[test]
fn a_built_text_header_reads_back_and_verifies() {
    let t = token(PasswordForm::Text, [0; 16], NOW);
    assert_eq!(t.password, Password::Text(PASS.to_string()));
    assert!(t.nonce.is_none() && t.created.is_none());
    assert_eq!(check(&t, NOW, &mut NonceCache::new()), Ok(()));
    assert_eq!(
        verify(&t, USER, PASS, NOW, Window::default(), &mut NonceCache::new(), false),
        Err(AuthFault::TextNotAllowed)
    );
}

#[test]
fn special_characters_in_the_credentials_survive_the_round_trip() {
    let h = build_header("a<b>&\"'", "p&ss<>", PasswordForm::Text, &[0; 16], NOW, DeviceClock::ZERO);
    let t = Token::parse_bytes(h.as_bytes()).expect("parses");
    assert_eq!(t.username, "a<b>&\"'");
    assert_eq!(t.password, Password::Text("p&ss<>".to_string()));
}

#[test]
fn created_is_shifted_by_the_device_clock() {
    // A camera whose clock reads 1970 gets a Created in 1970, not today's.
    let clock = DeviceClock::from_exchange(0, NOW * 1000, NOW * 1000 + 10);
    let h = header(PasswordForm::Digest, [1; 16], NOW, clock);
    let t = Token::parse_bytes(h.as_bytes()).expect("parses");
    assert_eq!(t.created.as_deref(), Some("1970-01-01T00:00:00Z"));
    // The camera, verifying at ITS time 0, accepts it; our time would refuse it.
    assert_eq!(check(&t, 0, &mut NonceCache::new()), Ok(()));
    assert_eq!(check(&t, NOW, &mut NonceCache::new()), Err(AuthFault::Skew));
}

#[test]
fn the_header_is_read_whatever_the_prefixes_and_the_form() {
    // Other prefixes, the profile's default Type (text), a nonce with no EncodingType, the 2003 namespace.
    let doc = r#"<sec:Security xmlns:sec="http://schemas.xmlsoap.org/ws/2003/06/secext" xmlns:u="urn:u">
        <sec:UsernameToken><sec:Username> admin </sec:Username><sec:Password>pw</sec:Password>
        <sec:Nonce>WScqanjCEAC4mQoBE07sAQ==</sec:Nonce><u:Created>2003-07-16T01:24:32Z</u:Created></sec:UsernameToken>
        <u:Timestamp><u:Created>2003-07-16T01:24:30Z</u:Created><u:Expires>2003-07-16T01:29:30Z</u:Expires></u:Timestamp>
    </sec:Security>"#;
    let t = Token::parse_bytes(doc.as_bytes()).expect("parses");
    assert_eq!(t.username, "admin");
    assert_eq!(t.password, Password::Text("pw".to_string()));
    assert_eq!(t.nonce.expect("nonce").bytes.len(), 16);
    assert_eq!(t.timestamp.expect("timestamp").expires.as_deref(), Some("2003-07-16T01:29:30Z"));
}

#[test]
fn a_nonce_with_no_encoding_that_is_not_base64_is_digested_as_its_own_text() {
    let doc = r#"<wsse:Security xmlns:wsse="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">
        <wsse:UsernameToken><wsse:Username>admin</wsse:Username><wsse:Nonce>not base64!</wsse:Nonce></wsse:UsernameToken></wsse:Security>"#;
    let t = Token::parse_bytes(doc.as_bytes()).expect("parses");
    assert_eq!(t.nonce.expect("nonce").bytes, b"not base64!");
    assert_eq!(t.password, Password::Absent);
}

#[test]
fn an_unpadded_base64_nonce_is_read() {
    let doc = r#"<wsse:Security xmlns:wsse="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">
        <wsse:UsernameToken><wsse:Username>a</wsse:Username>
        <wsse:Nonce EncodingType="x#Base64Binary">WScqanjCEAC4mQoBE07sAQ</wsse:Nonce></wsse:UsernameToken></wsse:Security>"#;
    assert_eq!(Token::parse_bytes(doc.as_bytes()).expect("parses").nonce.expect("nonce").bytes.len(), 16);
}

#[test]
fn unreadable_headers_are_named_errors() {
    let sec = |inner: &str| format!(r#"<wsse:Security xmlns:wsse="{}">{inner}</wsse:Security>"#, ns::WSSE);
    let cases: Vec<(String, ParseError)> = vec![
        ("<a/>".to_string(), ParseError::NotSecurity),
        (sec(""), ParseError::NoUsernameToken),
        (sec("<wsse:UsernameToken/>"), ParseError::NoUsername),
        (
            sec(&format!(
                "<wsse:UsernameToken><wsse:Username>{}</wsse:Username></wsse:UsernameToken>",
                "u".repeat(300)
            )),
            ParseError::TooLong("Username"),
        ),
        (
            sec(
                r#"<wsse:UsernameToken><wsse:Username>a</wsse:Username><wsse:Nonce EncodingType="x#HexBinary">00</wsse:Nonce></wsse:UsernameToken>"#,
            ),
            ParseError::BadNonce,
        ),
        (
            sec(
                r#"<wsse:UsernameToken><wsse:Username>a</wsse:Username><wsse:Nonce EncodingType="x#Base64Binary">!!!</wsse:Nonce></wsse:UsernameToken>"#,
            ),
            ParseError::BadNonce,
        ),
    ];
    for (doc, want) in cases {
        assert_eq!(Token::parse_bytes(doc.as_bytes()), Err(want), "{doc}");
    }
    assert!(matches!(Token::parse_bytes(b"<wsse:Security"), Err(ParseError::Xml(_))));
    let big = vec![b' '; MAX_HEADER_BYTES + 1];
    assert_eq!(Token::parse_bytes(&big), Err(ParseError::TooLarge(MAX_HEADER_BYTES + 1)));
    // Exactly at the limit is read (and then fails for what it is, not its size).
    let at_limit = vec![b' '; MAX_HEADER_BYTES];
    assert!(matches!(Token::parse_bytes(&at_limit), Err(ParseError::Xml(_))));
}

#[test]
fn the_header_of_a_whole_envelope_is_found() {
    let h = header(PasswordForm::Digest, [3; 16], NOW, DeviceClock::ZERO);
    let doc = EnvelopeBuilder::new(Version::V12)
        .header_fragment(r#"<other xmlns="urn:o"/>"#)
        .header_fragment(h)
        .body_fragment(r#"<tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/>"#)
        .build();
    let env = Envelope::parse(doc.as_bytes(), Limits::DEFAULT).expect("envelope");
    let t = Token::from_header(&env.header).expect("has a Security block").expect("parses");
    assert_eq!(check(&t, NOW, &mut NonceCache::new()), Ok(()));
    let bare = EnvelopeBuilder::new(Version::V11).body_fragment("<a/>").build();
    let env = Envelope::parse(bare.as_bytes(), Limits::DEFAULT).expect("envelope");
    assert!(Token::from_header(&env.header).is_none());
}

#[test]
fn a_wrong_user_and_a_wrong_password_are_the_same_refusal() {
    let t = token(PasswordForm::Digest, [4; 16], NOW);
    let mut c = NonceCache::new();
    assert_eq!(verify(&t, "root", PASS, NOW, Window::default(), &mut c, true), Err(AuthFault::BadCredentials));
    assert_eq!(verify(&t, USER, "other", NOW, Window::default(), &mut c, true), Err(AuthFault::BadCredentials));
    assert_eq!(verify(&t, "root", "other", NOW, Window::default(), &mut c, true), Err(AuthFault::BadCredentials));
    let text = token(PasswordForm::Text, [4; 16], NOW);
    assert_eq!(verify(&text, USER, "other", NOW, Window::default(), &mut c, true), Err(AuthFault::BadCredentials));
    assert_eq!(verify(&text, "root", PASS, NOW, Window::default(), &mut c, true), Err(AuthFault::BadCredentials));
    assert!(c.is_empty(), "a refused token leaves nothing in the cache");
}

#[test]
fn a_digest_of_another_password_or_garbage_is_refused() {
    let mut t = token(PasswordForm::Digest, [4; 16], NOW);
    for bad in ["", "!!!", "AAAA", &password_digest(&[4; 16], "2026-12-01T10:15:30Z", "wrong")] {
        t.password = Password::Digest(bad.to_string());
        assert_eq!(check(&t, NOW, &mut NonceCache::new()), Err(AuthFault::BadCredentials), "{bad}");
    }
}

#[test]
fn the_created_window_edges() {
    let w = Window { past: 300, future: 120 };
    let at = |created: i64| {
        let t = token(PasswordForm::Digest, [5; 16], created);
        verify(&t, USER, PASS, NOW, w, &mut NonceCache::new(), true)
    };
    assert_eq!(at(NOW - 300), Ok(()));
    assert_eq!(at(NOW - 301), Err(AuthFault::Skew));
    assert_eq!(at(NOW + 120), Ok(()));
    assert_eq!(at(NOW + 121), Err(AuthFault::Skew));
    assert_eq!(at(0), Err(AuthFault::Skew));
}

#[test]
fn a_replayed_nonce_is_refused_and_a_new_one_is_not() {
    let t = token(PasswordForm::Digest, [6; 16], NOW);
    let mut c = NonceCache::new();
    assert_eq!(check(&t, NOW, &mut c), Ok(()));
    assert_eq!(check(&t, NOW + 1, &mut c), Err(AuthFault::Replay));
    assert_eq!(c.len(), 1);
    assert_eq!(check(&token(PasswordForm::Digest, [8; 16], NOW), NOW, &mut c), Ok(()));
    assert_eq!(c.len(), 2);
}

#[test]
fn a_replay_is_refused_until_its_created_leaves_the_window_and_then_by_skew() {
    let t = token(PasswordForm::Digest, [6; 16], NOW);
    let mut c = NonceCache::new();
    assert_eq!(check(&t, NOW, &mut c), Ok(()));
    assert_eq!(check(&t, NOW + 300, &mut c), Err(AuthFault::Replay), "still inside the window");
    assert_eq!(
        check(&t, NOW + 301, &mut c),
        Err(AuthFault::Skew),
        "outside it, the age refuses it before the cache is asked"
    );
}

#[test]
fn a_full_cache_takes_the_new_nonce_and_still_refuses_every_recorded_token() {
    let mut c = NonceCache::with_capacity(3);
    let tokens: Vec<Token> = (0..6u8).map(|i| token(PasswordForm::Digest, [i; 16], NOW + i64::from(i))).collect();
    for (i, t) in tokens.iter().enumerate() {
        // A client that knows the password is never refused for being busy.
        assert_eq!(check(t, NOW + 6, &mut c), Ok(()), "token {i}");
    }
    assert_eq!(c.len(), 3);
    for (i, t) in tokens.iter().enumerate() {
        assert_eq!(check(t, NOW + 7, &mut c), Err(AuthFault::Replay), "recorded token {i} is not taken twice");
    }
    // A token never seen but as old as one the cache had to forget cannot be
    // told from a recorded one.
    let old = token(PasswordForm::Digest, [77; 16], NOW + 2);
    assert_eq!(check(&old, NOW + 7, &mut c), Err(AuthFault::Replay));
    let new = token(PasswordForm::Digest, [78; 16], NOW + 7);
    assert_eq!(check(&new, NOW + 7, &mut c), Ok(()));
}

#[test]
fn a_client_that_calls_all_the_time_is_never_refused() {
    // ONVIF load: more requests inside one window than the cache holds.
    let mut c = NonceCache::new();
    for i in 0..(3 * NONCE_CACHE_MAX as u64) {
        let now = NOW + (i / 2000) as i64;
        assert_eq!(c.insert(&i.to_le_bytes(), now + WINDOW_SECS, now), Ok(()), "request {i}");
    }
    assert!(c.len() <= NONCE_CACHE_MAX);
}

#[test]
fn entries_age_out_after_the_window_and_make_room() {
    let mut c = NonceCache::with_capacity(2);
    assert_eq!(check(&token(PasswordForm::Digest, [1; 16], NOW), NOW, &mut c), Ok(()));
    assert_eq!(check(&token(PasswordForm::Digest, [2; 16], NOW), NOW, &mut c), Ok(()));
    let later = NOW + 301;
    assert_eq!(check(&token(PasswordForm::Digest, [3; 16], later), later, &mut c), Ok(()));
    assert_eq!(c.len(), 1, "the two old ones were purged to make room");
    let mut d = NonceCache::new();
    d.insert(b"x", NOW, NOW).expect("insert");
    d.purge(NOW + 1);
    assert!(d.is_empty());
}

#[test]
fn a_flood_of_wrong_passwords_cannot_fill_the_cache() {
    let mut c = NonceCache::with_capacity(4);
    for i in 0..50u8 {
        let t = Token::parse_bytes(
            build_header(USER, "guess", PasswordForm::Digest, &[i; 16], NOW, DeviceClock::ZERO).as_bytes(),
        )
        .expect("parses");
        assert_eq!(check(&t, NOW, &mut c), Err(AuthFault::BadCredentials));
    }
    assert!(c.is_empty());
    assert_eq!(check(&token(PasswordForm::Digest, [1; 16], NOW), NOW, &mut c), Ok(()), "the real client still gets in");
}

#[test]
fn text_with_no_created_has_no_window_and_text_with_one_has() {
    let t = token(PasswordForm::Text, [0; 16], NOW);
    assert_eq!(check(&t, NOW + 100_000, &mut NonceCache::new()), Ok(()), "no Created: nothing to age");
    let mut t = t;
    t.created = Some(format_utc(NOW - 1000));
    assert_eq!(check(&t, NOW, &mut NonceCache::new()), Err(AuthFault::Skew));
}

#[test]
fn malformed_tokens_are_refused_by_name() {
    let mut c = NonceCache::new();
    let mut t = token(PasswordForm::Digest, [1; 16], NOW);
    t.nonce = None;
    assert!(matches!(check(&t, NOW, &mut c), Err(AuthFault::Malformed(_))));
    let mut t = token(PasswordForm::Digest, [1; 16], NOW);
    t.created = None;
    assert!(matches!(check(&t, NOW, &mut c), Err(AuthFault::Malformed(_))));
    let mut t = token(PasswordForm::Text, [1; 16], NOW);
    t.created = Some("yesterday".to_string());
    assert!(matches!(check(&t, NOW, &mut c), Err(AuthFault::Malformed(_))));
    let mut t = token(PasswordForm::Text, [1; 16], NOW);
    t.password = Password::Absent;
    assert_eq!(check(&t, NOW, &mut c), Err(AuthFault::NoPassword));
}

#[test]
fn the_timestamp_is_checked_when_present() {
    let mut c = NonceCache::new();
    let base = token(PasswordForm::Text, [0; 16], NOW);
    let with = |created: Option<String>, expires: Option<String>| Token {
        timestamp: Some(Timestamp { created, expires }),
        ..base.clone()
    };
    assert_eq!(check(&with(Some(format_utc(NOW)), Some(format_utc(NOW + 300))), NOW, &mut c), Ok(()));
    assert_eq!(check(&with(None, Some(format_utc(NOW - 301))), NOW, &mut c), Err(AuthFault::Expired));
    assert_eq!(check(&with(None, Some(format_utc(NOW - 300))), NOW, &mut c), Ok(()));
    assert_eq!(check(&with(Some(format_utc(NOW + 301)), None), NOW, &mut c), Err(AuthFault::Skew));
    assert!(matches!(check(&with(Some("x".to_string()), None), NOW, &mut c), Err(AuthFault::Malformed(_))));
}

#[test]
fn faults_say_only_the_class() {
    let f = AuthFault::NoToken.fault();
    assert_eq!((f.side, f.subcode.as_deref(), f.http_status()), (Side::Sender, Some("ter:NotAuthorized"), 400));
    for e in [
        AuthFault::BadCredentials,
        AuthFault::Skew,
        AuthFault::Replay,
        AuthFault::TextNotAllowed,
        AuthFault::Expired,
        AuthFault::NoPassword,
    ] {
        let f = e.fault();
        assert_eq!(f.subcode.as_deref(), Some("wsse:FailedAuthentication"), "{e}");
        assert_eq!(f.reason, AuthFault::BadCredentials.fault().reason, "{e} says no more than a wrong password does");
    }
    assert_eq!(AuthFault::Malformed("x").fault().subcode.as_deref(), Some("wsse:InvalidSecurity"));
    assert_eq!(AuthFault::Replay.fault().side, Side::Sender);
}
