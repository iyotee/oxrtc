use super::*;
use crate::jwt::mint::{b64, signing_input};

fn token(header: &str) -> String {
    format!("{}.{}.{}", b64(header.as_bytes()), b64(b"{}"), b64(b"sig"))
}

#[test]
fn a_token_is_cut_into_its_parts() {
    let text = token(r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#);
    let parts = split(&text).unwrap();
    assert_eq!(parts.header, Header { alg: "RS256".into(), kid: Some("k1".into()), typ: Some("JWT".into()) });
    assert_eq!(parts.payload, b"{}");
    assert_eq!(parts.signature, b"sig");
    assert_eq!(parts.signing_input, signing_input(r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#, "{}"));
}

#[test]
fn the_wrong_number_of_parts_is_malformed() {
    for text in ["", ".", "..", "a", "a.b", "a.b.c.d", ".b.c", "a..c"] {
        assert!(split(text).is_err(), "{text:?}");
    }
    assert_eq!(split("a.b").unwrap_err(), TokenError::Malformed);
}

#[test]
fn base64_with_padding_or_another_alphabet_is_refused() {
    let good = token(r#"{"alg":"HS256"}"#);
    let (head, rest) = good.split_once('.').unwrap();
    assert_eq!(split(&format!("{head}=.{rest}")).unwrap_err(), TokenError::Malformed);
    assert_eq!(
        split(&format!("{}.{rest}", head.replace('-', "+").replace('_', "/") + "+")).unwrap_err(),
        TokenError::Malformed
    );
    assert_eq!(split(&format!("{head} .{rest}")).unwrap_err(), TokenError::Malformed);
}

#[test]
fn the_size_bounds_hold() {
    let at_the_limit = format!("{}.{}.{}", b64(br#"{"alg":"HS256"}"#), "a".repeat(MAX_TOKEN_BYTES - 40), "b");
    assert!(!matches!(split(&at_the_limit), Err(TokenError::TooLarge)));
    assert_eq!(split(&"a".repeat(MAX_TOKEN_BYTES + 1)).unwrap_err(), TokenError::TooLarge);
    let big = format!(r#"{{"alg":"HS256","kid":"{}"}}"#, "k".repeat(MAX_HEADER_BYTES));
    assert_eq!(split(&token(&big)).unwrap_err(), TokenError::HeaderTooLarge);
    // the header's base64 text is over the bound before it is decoded
    assert_eq!(split(&format!("{}.e30.c2ln", "A".repeat(2000))).unwrap_err(), TokenError::HeaderTooLarge);
}

#[test]
fn a_header_that_is_not_an_object_with_an_alg_is_refused() {
    assert_eq!(split(&token("[]")).unwrap_err(), TokenError::HeaderInvalid);
    assert_eq!(split(&token("nope")).unwrap_err(), TokenError::HeaderInvalid);
    assert_eq!(split(&token("{}")).unwrap_err(), TokenError::NoAlg);
    assert_eq!(split(&token(r#"{"alg":5}"#)).unwrap_err(), TokenError::NoAlg);
    assert_eq!(split(&token(r#"{"alg":"A","alg":"B"}"#)).unwrap_err(), TokenError::HeaderInvalid);
    assert_eq!(split(&token(r#"{"alg":"A","kid":5}"#)).unwrap_err(), TokenError::HeaderField);
    assert_eq!(split(&token(r#"{"alg":"A","typ":["JWT"]}"#)).unwrap_err(), TokenError::HeaderField);
    assert_eq!(split(&token("{\"alg\":\"A\",\"kid\":\"a\\nb\"}")).unwrap_err(), TokenError::HeaderField);
    assert_eq!(split(&token(r#"{"alg":"A","crit":["b64"]}"#)).unwrap_err(), TokenError::Critical);
}

#[test]
fn a_header_may_carry_what_this_reader_ignores() {
    let text =
        token(r#"{"alg":"RS256","jku":"https://evil.example/keys","jwk":{"kty":"RSA"},"x5u":"https://x","cty":"x"}"#);
    let parts = split(&text).unwrap();
    assert_eq!(parts.header.alg, "RS256");
    assert_eq!(parts.header.kid, None);
}
