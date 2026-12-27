use serde_json::{Value, json};

use super::super::alg::Family;
use super::*;

const FIXTURE: &str = include_str!("../../tests/fixtures/jwt/jwks.json");

fn document() -> Value {
    serde_json::from_str(FIXTURE).expect("the fixture is JSON")
}

fn entry(kid: &str) -> Value {
    document()["keys"]
        .as_array()
        .and_then(|keys| keys.iter().find(|key| key["kid"] == kid))
        .cloned()
        .expect("the fixture holds the key")
}

fn read(value: &Value) -> Result<Parsed, JwksError> {
    parse(value.to_string().as_bytes(), false)
}

fn keys_of(entries: Vec<Value>) -> Value {
    json!({ "keys": entries })
}

fn only_skip(entries: Vec<Value>) -> Skip {
    // a second key that is good, so that the document is not refused as a whole
    let mut all = vec![entry("p256-1")];
    all.extend(entries);
    let parsed = read(&keys_of(all)).expect("one good key");
    assert_eq!(parsed.keys.len(), 1);
    assert_eq!(parsed.skipped.len(), 1);
    parsed.skipped[0].reason
}

#[test]
fn the_fixture_gives_five_keys_and_refuses_the_small_one_by_name() {
    let parsed = read(&document()).expect("a document");
    let families: Vec<Family> = parsed.keys.iter().map(Key::family).collect();
    assert_eq!(
        families,
        [Family::Rsa, Family::Ec(Curve::P256), Family::Ec(Curve::P384), Family::Ec(Curve::P521), Family::Ed25519]
    );
    let kids: Vec<_> = parsed.keys.iter().filter_map(Key::kid).collect();
    assert_eq!(kids, ["rsa-1", "p256-1", "p384-1", "p521-1", "ed-1"]);
    assert_eq!(parsed.skipped, [Skipped { index: 5, kid: Some("small-1".into()), reason: Skip::Rsa }]);
}

#[test]
fn a_key_for_encryption_or_without_verify_is_skipped_not_an_error() {
    let mut encryption = entry("rsa-1");
    encryption["use"] = json!("enc");
    assert_eq!(only_skip(vec![encryption]), Skip::Encryption);
    let mut wrapping = entry("rsa-1");
    wrapping["key_ops"] = json!(["encrypt", "wrapKey"]);
    assert_eq!(only_skip(vec![wrapping]), Skip::NotForVerify);
    let mut both = entry("rsa-1");
    both["key_ops"] = json!(["sign", "verify"]);
    let parsed = read(&keys_of(vec![both])).expect("verify is among the operations");
    assert_eq!(parsed.keys.len(), 1);
}

#[test]
fn x5c_and_unknown_members_are_ignored() {
    let mut key = entry("p256-1");
    key["x5c"] = json!(["bm90IGEgY2VydGlmaWNhdGU="]);
    key["x5t#S256"] = json!("whatever");
    key["a-member-nobody-defined"] = json!({"nested": [1, 2]});
    assert_eq!(read(&keys_of(vec![key])).expect("read").keys.len(), 1);
}

#[test]
fn a_key_that_carries_private_material_is_skipped() {
    let mut key = entry("p256-1");
    key["d"] = json!("AAAA");
    assert_eq!(only_skip(vec![key]), Skip::Private);
    let mut rsa = entry("rsa-1");
    rsa["p"] = json!("AAAA");
    assert_eq!(only_skip(vec![rsa]), Skip::Private);
}

#[test]
fn an_alg_that_names_another_family_is_skipped() {
    let mut rsa_as_hmac = entry("rsa-1");
    rsa_as_hmac["alg"] = json!("HS256");
    assert_eq!(only_skip(vec![rsa_as_hmac]), Skip::AlgorithmMismatch);
    let mut wrong_curve = entry("p256-1");
    wrong_curve["alg"] = json!("ES384");
    assert_eq!(only_skip(vec![wrong_curve]), Skip::AlgorithmMismatch);
    let mut none = entry("p256-1");
    none["alg"] = json!("none");
    assert_eq!(only_skip(vec![none]), Skip::AlgorithmMismatch);
    let mut encryption_alg = entry("rsa-1");
    encryption_alg["alg"] = json!("RSA-OAEP");
    assert_eq!(only_skip(vec![encryption_alg]), Skip::AlgorithmMismatch);
    let mut right = entry("rsa-1");
    right["alg"] = json!("PS256");
    assert_eq!(read(&keys_of(vec![right])).expect("a matching alg").keys.len(), 1);
}

#[test]
fn unsupported_kinds_and_curves_are_skipped() {
    let mut k256 = entry("p256-1");
    k256["crv"] = json!("secp256k1");
    assert_eq!(only_skip(vec![k256]), Skip::Unsupported);
    let mut ed448 = entry("ed-1");
    ed448["crv"] = json!("Ed448");
    assert_eq!(only_skip(vec![ed448]), Skip::Unsupported);
    let mut dsa = entry("ed-1");
    dsa["kty"] = json!("DSA");
    assert_eq!(only_skip(vec![dsa]), Skip::Unsupported);
}

#[test]
fn malformed_members_are_skipped() {
    let mut padded = entry("p256-1");
    let x = padded["x"].as_str().expect("x").to_owned();
    padded["x"] = json!(format!("{x}="));
    assert_eq!(only_skip(vec![padded]), Skip::Malformed);
    let mut short = entry("p256-1");
    short["y"] = json!("AAAA");
    assert_eq!(only_skip(vec![short]), Skip::Malformed);
    let mut number = entry("p256-1");
    number["x"] = json!(5);
    assert_eq!(only_skip(vec![number]), Skip::Malformed);
    let mut bad_kid = entry("p256-1");
    bad_kid["kid"] = json!(7);
    assert_eq!(only_skip(vec![bad_kid]), Skip::Malformed);
    let mut long_kid = entry("p256-1");
    long_kid["kid"] = json!("k".repeat(MAX_KID_BYTES + 1));
    assert_eq!(only_skip(vec![long_kid]), Skip::Malformed);
    assert_eq!(only_skip(vec![json!("a string")]), Skip::Malformed);
    assert_eq!(only_skip(vec![json!({"kid": "no-kty"})]), Skip::Malformed);
}

#[test]
fn a_shared_secret_is_taken_only_from_a_trusted_source() {
    let secret = URL_SAFE_NO_PAD.encode([7u8; 32]);
    let doc = keys_of(vec![entry("p256-1"), json!({"kty": "oct", "kid": "hs-1", "k": secret})]);
    let open = parse(doc.to_string().as_bytes(), false).expect("the EC key");
    assert_eq!(open.keys.len(), 1);
    assert_eq!(open.skipped[0].reason, Skip::SecretFromOpenSource);
    let trusted = parse(doc.to_string().as_bytes(), true).expect("both");
    assert_eq!(trusted.keys.len(), 2);
    assert_eq!(trusted.keys[1].family(), Family::Hmac);
    let short = keys_of(vec![entry("p256-1"), json!({"kty": "oct", "k": URL_SAFE_NO_PAD.encode([7u8; 16])})]);
    let parsed = parse(short.to_string().as_bytes(), true).expect("the EC key");
    assert_eq!(parsed.skipped[0].reason, Skip::ShortSecret);
}

#[test]
fn the_document_is_bounded_and_strict() {
    assert_eq!(parse(&vec![b' '; MAX_DOCUMENT_BYTES + 1], false).unwrap_err(), JwksError::TooLarge);
    assert_eq!(parse(b"[1]", false).unwrap_err(), JwksError::NotJson);
    assert_eq!(parse(b"{", false).unwrap_err(), JwksError::NotJson);
    assert_eq!(parse(br#"{"keys": [], "keys": []}"#, false).unwrap_err(), JwksError::DuplicateMember);
    assert_eq!(parse(br#"{"other": []}"#, false).unwrap_err(), JwksError::NoKeysMember);
    assert_eq!(parse(br#"{"keys": {}}"#, false).unwrap_err(), JwksError::NoKeysMember);
    assert_eq!(parse(br#"{"keys": []}"#, false).unwrap_err(), JwksError::NoUsableKey);
    let many = keys_of(vec![entry("p256-1"); MAX_KEYS + 1]);
    assert_eq!(read(&many).unwrap_err(), JwksError::TooManyKeys);
    let exact = keys_of(vec![entry("p256-1"); MAX_KEYS]);
    assert_eq!(read(&exact).expect("64 keys").keys.len(), MAX_KEYS);
    // a repeated member inside a key is as ambiguous as one at the top
    let repeated = br#"{"keys":[{"kty":"OKP","kty":"RSA"}]}"#;
    assert_eq!(parse(repeated, false).unwrap_err(), JwksError::DuplicateMember);
    // only skipped keys: refused whole, so a refresh never empties a working set
    let mut enc = entry("rsa-1");
    enc["use"] = json!("enc");
    assert_eq!(read(&keys_of(vec![enc])).unwrap_err(), JwksError::NoUsableKey);
}

#[test]
fn an_error_never_quotes_the_document() {
    let secret = "SECRET-MEMBER-VALUE";
    let doc = format!(r#"{{"keys":[{{"kty":"RSA","n":"{secret}","e":"AQAB","kid":"{secret}"}}]}}"#);
    let error = parse(doc.as_bytes(), false).unwrap_err();
    assert!(!format!("{error} {error:?}").contains(secret));
}

#[test]
fn the_keys_of_the_document_verify_the_tokens_pyjwt_signed_with_them() {
    use std::time::{Duration, UNIX_EPOCH};

    use super::super::{Config, Policy, Verifier, alg};

    let corpus: Value = serde_json::from_str(include_str!("../../tests/fixtures/jwt/tokens.json")).expect("corpus");
    let policy = Policy {
        issuer: corpus["issuer"].as_str().map(str::to_owned),
        audience: corpus["audience"].as_str().map(str::to_owned),
        ..Config::default().policy
    };
    let config = Config { algorithms: alg::ALL.to_vec(), policy, ..Config::default() };
    let verifier = Verifier::new(config, read(&document()).expect("a document").keys).expect("a verifier");
    let now = UNIX_EPOCH + Duration::from_secs(1_797_292_800);
    let mut verified = 0;
    for case in corpus["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        // the shared-secret tokens have no key in a document read from an open source
        if name.starts_with("good_") && !name.starts_with("good_HS") {
            verifier
                .verify(case["token"].as_str().expect("token"), now)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            verified += 1;
        }
    }
    assert_eq!(verified, 10, "RS256/384/512, PS256/384/512, ES256/384/512 and EdDSA");
}
