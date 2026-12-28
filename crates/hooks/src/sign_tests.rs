#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

#[test]
fn base64_matches_the_rfc_4648_vectors() {
    for (plain, coded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64_encode(plain.as_bytes()), coded);
    }
}

/// The example of the Standard Webhooks and Svix documentation: the secret,
/// the message id, the timestamp and the payload give this signature.
#[test]
fn the_published_example_signs_to_the_published_signature() {
    let secret = Secret::parse("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").unwrap();
    let got = sign(&secret, "msg_p5jXN8AQM9LWM0D4loKWxJek", 1_614_265_330, br#"{"test": 2432232314}"#);
    assert_eq!(got, "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=");
}

#[test]
fn a_rotation_signs_once_per_secret_and_no_secret_signs_nothing() {
    let (a, b) = (Secret::parse("0123456789abcdef").unwrap(), Secret::parse("fedcba9876543210").unwrap());
    let header = signature_header(&[a.clone(), b.clone()], "id", 7, b"{}").unwrap();
    let parts: Vec<&str> = header.split(' ').collect();
    assert_eq!(parts, [sign(&a, "id", 7, b"{}"), sign(&b, "id", 7, b"{}")]);
    assert_ne!(parts[0], parts[1]);
    assert_eq!(signature_header(&[], "id", 7, b"{}"), None);
}

#[test]
fn the_signature_covers_the_id_the_time_and_the_body() {
    let secret = Secret::parse("0123456789abcdef").unwrap();
    let base = sign(&secret, "id", 7, b"x");
    assert_ne!(base, sign(&secret, "id2", 7, b"x"));
    assert_ne!(base, sign(&secret, "id", 8, b"x"));
    assert_ne!(base, sign(&secret, "id", 7, b"y"));
}
