//! The headers onvif-zeep-async 4.3.0 (zeep 4.3.3), the client Home Assistant
//! uses, really emits, against this crate (F18 OVA2). The fixtures under
//! `tests/fixtures/zeep_onvif_zeep_async_4.3.0/` were written by that library
//! itself, with fixed nonces and times, in a scratch virtualenv
//! (`pip install onvif-zeep-async`; `UsernameDigestTokenDtDiff`, which is the
//! class its camera sessions use, and zeep's own `UsernameToken` for the text
//! form); `cases.txt` records, one per line, `name|user|password|digest|nonce
//! as sent|created as sent|form`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oxrtc_onvif::clock::{DeviceClock, parse_xs_datetime};
use oxrtc_onvif::wsse::{NonceCache, Password, PasswordForm, Token, Window, build_header, password_digest, verify};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/zeep_onvif_zeep_async_4.3.0");

struct Case {
    name: String,
    user: String,
    password: String,
    digest: String,
    nonce: String,
    created: String,
    digest_form: bool,
}

fn cases() -> Vec<Case> {
    let text = std::fs::read_to_string(format!("{DIR}/cases.txt")).expect("cases.txt");
    text.lines()
        .map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            assert_eq!(f.len(), 7, "{l}");
            Case {
                name: f[0].into(),
                user: f[1].into(),
                password: f[2].into(),
                digest: f[3].into(),
                nonce: f[4].into(),
                created: f[5].into(),
                digest_form: f[6] == "digest",
            }
        })
        .collect()
}

fn token_of(c: &Case) -> Token {
    let xml = std::fs::read(format!("{DIR}/{}.xml", c.name)).expect("fixture");
    Token::parse_bytes(&xml).unwrap_or_else(|e| panic!("{}: {e}", c.name))
}

#[test]
fn the_real_librarys_headers_are_read_field_for_field() {
    let all = cases();
    assert_eq!(all.len(), 5);
    for c in &all {
        let t = token_of(c);
        assert_eq!(t.username, c.user, "{}", c.name);
        if c.digest_form {
            assert_eq!(t.password, Password::Digest(c.digest.clone()), "{}", c.name);
            assert_eq!(t.created.as_deref(), Some(c.created.as_str()), "{}", c.name);
            assert_eq!(t.nonce.as_ref().expect("nonce").text, c.nonce, "{}", c.name);
        } else {
            assert_eq!(t.password, Password::Text(c.password.clone()), "{}", c.name);
            assert!(t.nonce.is_none() && t.created.is_none(), "{}", c.name);
        }
    }
}

#[test]
fn our_digest_is_the_real_librarys_digest_byte_for_byte() {
    for c in cases().iter().filter(|c| c.digest_form) {
        let nonce = STANDARD.decode(&c.nonce).expect("base64 nonce");
        assert_eq!(password_digest(&nonce, &c.created, &c.password), c.digest, "{}", c.name);
    }
}

#[test]
fn the_verifier_accepts_what_the_real_library_sends_at_its_own_time() {
    for c in cases() {
        let t = token_of(&c);
        let now = if c.digest_form { parse_xs_datetime(&c.created).expect("created") } else { 1_796_120_130 };
        let mut cache = NonceCache::new();
        assert_eq!(verify(&t, &c.user, &c.password, now, Window::default(), &mut cache, true), Ok(()), "{}", c.name);
        if c.digest_form {
            assert!(
                verify(&t, &c.user, "wrong", now, Window::default(), &mut NonceCache::new(), true).is_err(),
                "{}",
                c.name
            );
            assert!(
                verify(&t, &c.user, &c.password, now, Window::default(), &mut cache, true).is_err(),
                "{} replay",
                c.name
            );
        }
    }
}

#[test]
fn a_header_we_build_has_the_digest_the_real_library_makes_for_the_same_nonce_and_time() {
    const T: i64 = 1_796_120_130; // 2026-12-01T10:15:30Z
    for c in cases().iter().filter(|c| c.digest_form) {
        let nonce: [u8; 16] = STANDARD.decode(&c.nonce).expect("base64").try_into().expect("16 bytes");
        // The library's own dt_diff is our DeviceClock offset: Created minus the local time.
        let created = parse_xs_datetime(&c.created).expect("created");
        let built = build_header(&c.user, &c.password, PasswordForm::Digest, &nonce, T, DeviceClock::new(created - T));
        let ours = Token::parse_bytes(built.as_bytes()).expect("our header reads");
        assert_eq!(ours, token_of(c), "{}: the two headers read as the same token", c.name);
    }
}
