//! The pair `AUTH_SECRET` makes: fixed values computed apart (Python's hmac
//! and base64 modules), the shape MediaMTX gives, and what a TURN server
//! that checks it would see.

use super::*;

#[test]
fn base64_is_rfc_4648_section_10() {
    for (input, expected) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(input.as_bytes()), expected, "{input:?}");
    }
}

#[test]
fn the_password_is_the_base64_of_the_hmac_sha1_of_the_user_name() {
    // RFC 2202 test case 2, and a pair computed with Python's hmac module.
    assert_eq!(password_for("Jefe", "what do ya want for nothing?"), "7/zfauXrL6LSdBbV8YTfnCWafHk=");
    let pair = mint("shared-secret", 1_893_456_000, "abcdefghij0123456789");
    assert_eq!(pair.username, "1893456000:abcdefghij0123456789");
    assert_eq!(pair.password, "Gf9YixfwIbfVYIOSvgaOPI7yPJE=");
}

#[test]
fn a_generated_pair_has_mediamtxs_shape() {
    let now = 1_800_000_000;
    let pair = mint_now("s3cret", now).expect("the system has a random source");
    let (expiry, random) = pair.username.split_once(':').expect("expiry:random");
    assert_eq!(expiry.parse::<u64>().ok(), Some(now + 24 * 3600), "24 hours ahead, Unix seconds");
    assert_eq!(random.len(), 20);
    assert!(random.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()), "{random}");
    assert_eq!(pair.password.len(), 28, "base64 of 20 bytes");
    assert!(pair.password.ends_with('='));
}

#[test]
fn two_pairs_differ_and_each_is_checked_by_its_own_secret_only() {
    let (a, b) = (mint_now("s", 100).unwrap(), mint_now("s", 100).unwrap());
    assert_ne!(a.username, b.username, "20 random characters each");
    assert_eq!(expiry_under("s", &a), Some(100 + 24 * 3600));
    assert_eq!(expiry_under("other", &a), None, "another secret does not verify it");
    let tampered = Credentials { username: format!("{}x", a.username), password: a.password.clone() };
    assert_eq!(expiry_under("s", &tampered), None);
}

#[test]
fn an_ordinary_user_name_is_not_a_generated_one() {
    for name in ["alice", ":x", "12a:x", "-5:x", "99999999999999999999999:x", ""] {
        assert_eq!(expiry_of(name), None, "{name:?}");
    }
    assert_eq!(expiry_of("1700000000:whoever"), Some(1_700_000_000));
    assert_eq!(expiry_of("1700000000:"), Some(1_700_000_000), "coturn does not need the part after the colon");
}

#[test]
fn the_random_characters_are_unbiased_and_fail_closed() {
    // A byte of 252 or more is thrown away: 255 first, then a counter.
    let mut next = 0u8;
    let mut source = |buffer: &mut [u8]| {
        for byte in buffer.iter_mut() {
            *byte = if next.is_multiple_of(7) { 255 } else { next };
            next = next.wrapping_add(1);
        }
        true
    };
    let text = random_chars(&mut source).expect("filled");
    assert_eq!(text.len(), 20);
    assert!(text.bytes().all(|b| CHARSET.contains(&b)));
    assert_eq!(random_chars(&mut |_| false), None, "no random source, no credential");
}

#[test]
fn a_pair_is_renewed_half_way() {
    assert_eq!(renew_at(100_000), 100_000 - 12 * 3600);
    assert_eq!(renew_at(10), 0, "never underflows");
}
