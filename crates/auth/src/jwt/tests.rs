//! The verifier, end to end: the PyJWT-minted corpus of
//! `tests/fixtures/jwt/` (every algorithm, every refusal), then the rules that
//! need a token written for the case.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::mint::{self, Ed25519};
use super::*;

const TOKENS: &str = include_str!("../../tests/fixtures/jwt/tokens.json");
const SECRET: &str = include_str!("../../tests/fixtures/jwt/hs_secret.txt");

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/jwt/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).expect("the fixture exists")
}

/// 2026-12-15: the fixtures' good tokens end in 2100, their expired ones in 2020.
fn today() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_797_292_800)
}

fn fixture_keys() -> Vec<Key> {
    let mut keys = Vec::new();
    for (file, kid) in [
        ("rsa2048.pem", "rsa-1"),
        ("p256.pem", "p256-1"),
        ("p384.pem", "p384-1"),
        ("p521.pem", "p521-1"),
        ("ed25519.pem", "ed-1"),
    ] {
        keys.extend(Key::from_pem(&fixture(file)).unwrap().into_iter().map(|key| key.with_kid(kid)));
    }
    keys.push(Key::from_secret(SECRET.trim().as_bytes()).unwrap());
    keys
}

fn fixture_config() -> Config {
    let policy = Policy {
        issuer: Some("https://idp.example".into()),
        audience: Some("oxrtc".into()),
        ..Config::default().policy
    };
    Config { algorithms: alg::ALL.to_vec(), policy, ..Config::default() }
}

fn corpus() -> Vec<serde_json::Value> {
    let all: serde_json::Value = serde_json::from_str(TOKENS).unwrap();
    all["cases"].as_array().unwrap().clone()
}

#[test]
fn the_corpus_has_what_the_plan_names() {
    let names: Vec<String> = corpus().iter().map(|c| c["name"].as_str().unwrap().to_owned()).collect();
    for needed in [
        "good_RS256",
        "good_RS384",
        "good_RS512",
        "good_PS256",
        "good_PS384",
        "good_PS512",
        "good_ES256",
        "good_ES384",
        "good_ES512",
        "good_EdDSA",
        "good_HS256",
        "good_HS384",
        "good_HS512",
        "alg_none",
        "hs256_with_rsa_public_key",
        "es256_der_signature",
        "truncated_signature",
        "kid_mismatch",
        "huge_kid",
        "dup_exp_first_wins_valid",
        "aud_array",
        "not_yet",
        "perms_as_string",
        "path_other",
    ] {
        assert!(names.iter().any(|n| n == needed), "{needed} is missing from tokens.json");
    }
}

#[test]
fn every_token_of_the_corpus_gets_its_verdict() {
    let verifier = Verifier::new(fixture_config(), fixture_keys()).unwrap();
    let strict = Verifier::new(
        Config { policy: Policy { require_exp: true, ..fixture_config().policy }, ..fixture_config() },
        fixture_keys(),
    )
    .unwrap();
    for case in corpus() {
        let (name, token) = (case["name"].as_str().unwrap(), case["token"].as_str().unwrap());
        let got = verifier.verify(token, today());
        match case["expect"].as_str().unwrap() {
            "ok" => {
                let who = got.unwrap_or_else(|e| panic!("{name} should verify: {e}"));
                if case.get("by_permission").is_some() {
                    assert_eq!(who.permissions[0].paths, ["cam2"], "{name}");
                } else if name != "no_sub" {
                    assert_eq!(who.user, "alice", "{name}");
                }
                if case.get("variant").and_then(|v| v.as_str()) == Some("require_exp") {
                    assert_eq!(
                        strict.verify(token, today()).unwrap_err(),
                        JwtError::Claims(ClaimsError::ExpMissing),
                        "{name}"
                    );
                }
            }
            "refuse" => assert!(got.is_err(), "{name} should be refused: {got:?}"),
            other => panic!("{name}: unknown expectation {other}"),
        }
    }
}

#[test]
fn the_token_signed_by_a_1024_bit_key_never_gets_a_key() {
    assert_eq!(Key::from_pem(&fixture("rsa1024.pem")).unwrap_err(), KeyError::RsaSize(1024));
}

#[test]
fn the_refusals_say_why_in_golang_jwts_words_where_it_has_them() {
    let verifier = Verifier::new(fixture_config(), fixture_keys()).unwrap();
    let why = |name: &str| {
        let case = corpus().into_iter().find(|c| c["name"] == name).unwrap();
        verifier.verify(case["token"].as_str().unwrap(), today()).unwrap_err().to_string()
    };
    assert_eq!(why("expired"), "token has invalid claims: token is expired");
    assert_eq!(why("not_yet"), "token has invalid claims: token is not valid yet");
    assert_eq!(why("wrong_iss"), "token has invalid claims: token has invalid issuer");
    assert_eq!(why("wrong_aud"), "token has invalid claims: token has invalid audience");
    assert_eq!(why("kid_mismatch"), "key not found: kid");
    assert_eq!(why("flipped_signature"), "token signature is invalid");
    assert_eq!(why("alg_none"), "token signing method is invalid");
    assert_eq!(why("no_permissions"), "token has invalid claims: claim 'oxrtc_permissions' not found inside JWT");
}

#[test]
fn a_signature_on_another_key_family_is_never_tried() {
    // the HS256 token whose "secret" is the RSA key's PEM: refused because the
    // key under that kid is an RSA key, whatever the allow-list says
    let verifier = Verifier::new(fixture_config(), fixture_keys()).unwrap();
    let case = corpus().into_iter().find(|c| c["name"] == "hs256_with_rsa_public_key").unwrap();
    assert!(verifier.verify(case["token"].as_str().unwrap(), today()).is_err());
    // and with the RSA key alone (no HMAC key at all) the family is what refuses it
    let rsa_only = Verifier::new(fixture_config(), Key::from_pem(&fixture("rsa2048.pem")).unwrap()).unwrap();
    assert_eq!(rsa_only.verify(case["token"].as_str().unwrap(), today()).unwrap_err(), JwtError::KeyFamily);
    assert_eq!(rsa_only.stats().signatures_checked, 0, "no primitive ran");
}

#[test]
fn an_rs256_token_cannot_be_verified_by_a_secret_or_an_ec_key() {
    let good = corpus().into_iter().find(|c| c["name"] == "good_RS256").unwrap();
    let token = good["token"].as_str().unwrap();
    let wrong_kind =
        Verifier::new(fixture_config(), vec![Key::from_secret(SECRET.trim().as_bytes()).unwrap()]).unwrap();
    assert_eq!(wrong_kind.verify(token, today()).unwrap_err(), JwtError::KeyFamily);
    let ec = Verifier::new(fixture_config(), Key::from_pem(&fixture("p256.pem")).unwrap()).unwrap();
    assert_eq!(ec.verify(token, today()).unwrap_err(), JwtError::KeyFamily);
}

#[test]
fn an_algorithm_off_the_list_is_refused_before_any_key_is_looked_at() {
    let keys = fixture_keys();
    let default_families = [Family::Rsa, Family::Ec(Curve::P256), Family::Ed25519];
    let defaults = Verifier::new(
        Config::default(),
        keys.iter().filter(|k| default_families.contains(&k.family())).cloned().collect(),
    )
    .unwrap();
    assert!(keys.iter().any(|key| !defaults.usable(key)), "the corpus has keys the defaults cannot use");
    let hs = corpus().into_iter().find(|c| c["name"] == "good_HS256").unwrap();
    assert_eq!(defaults.verify(hs["token"].as_str().unwrap(), today()).unwrap_err(), JwtError::Algorithm);
    let rs512 = corpus().into_iter().find(|c| c["name"] == "good_RS512").unwrap();
    assert_eq!(defaults.verify(rs512["token"].as_str().unwrap(), today()).unwrap_err(), JwtError::Algorithm);
    assert_eq!(defaults.stats().signatures_checked, 0);
}

#[test]
fn a_key_no_algorithm_can_use_is_a_configuration_error() {
    let secret = Key::from_secret(SECRET.trim().as_bytes()).unwrap();
    assert_eq!(
        Verifier::new(Config::default(), vec![secret]).err(),
        Some(ConfigError::KeyWithoutAlgorithm { index: 0, family: Family::Hmac })
    );
    assert_eq!(
        Verifier::new(Config { algorithms: vec![], ..Config::default() }, vec![]).err(),
        Some(ConfigError::NoAlgorithms)
    );
    let none = Policy { claim_keys: vec![String::new()], ..Config::default().policy };
    assert_eq!(
        Verifier::new(Config { policy: none, ..Config::default() }, vec![]).err(),
        Some(ConfigError::NoClaimKey)
    );
    let many: Vec<Key> = (0..=MAX_KEYS).map(|_| Key::from_ed25519(&[7; 32]).unwrap()).collect();
    assert_eq!(Verifier::new(Config::default(), many).err(), Some(ConfigError::TooManyKeys));
}

fn ed_token(pair: &Ed25519, payload: &str) -> String {
    pair.token(r#"{"alg":"EdDSA","typ":"JWT"}"#, payload)
}

const PAYLOAD: &str = r#"{"sub":"bob","exp":4102444800,"oxrtc_permissions":[{"action":"read","path":"cam1"}]}"#;

#[test]
fn a_key_without_a_kid_serves_a_token_with_any_kid_and_one_without() {
    let pair = Ed25519::generate();
    let verifier = Verifier::new(Config::default(), vec![Key::from_ed25519(&pair.public()).unwrap()]).unwrap();
    assert_eq!(verifier.verify(&ed_token(&pair, PAYLOAD), today()).unwrap().user, "bob");
    let with_kid = pair.token(r#"{"alg":"EdDSA","kid":"whatever"}"#, PAYLOAD);
    assert_eq!(verifier.verify(&with_kid, today()).unwrap().user, "bob");
}

#[test]
fn a_token_without_a_kid_is_tried_against_every_key_of_its_family() {
    let (one, two) = (Ed25519::generate(), Ed25519::generate());
    let verifier = Verifier::new(
        Config::default(),
        vec![
            Key::from_ed25519(&one.public()).unwrap().with_kid("a"),
            Key::from_ed25519(&two.public()).unwrap().with_kid("b"),
        ],
    )
    .unwrap();
    assert!(verifier.verify(&ed_token(&one, PAYLOAD), today()).is_ok());
    assert!(verifier.verify(&ed_token(&two, PAYLOAD), today()).is_ok());
    // with a kid only that key is tried
    let wrong = two.token(r#"{"alg":"EdDSA","kid":"a"}"#, PAYLOAD);
    assert_eq!(verifier.verify(&wrong, today()).unwrap_err(), JwtError::Signature);
    let unknown = one.token(r#"{"alg":"EdDSA","kid":"c"}"#, PAYLOAD);
    assert_eq!(verifier.verify(&unknown, today()).unwrap_err(), JwtError::UnknownKey);
}

#[test]
fn a_verifier_with_no_keys_says_unknown_key_not_signature() {
    let pair = Ed25519::generate();
    let verifier = Verifier::new(Config::default(), vec![]).unwrap();
    assert_eq!(verifier.verify(&ed_token(&pair, PAYLOAD), today()).unwrap_err(), JwtError::UnknownKey);
}

#[test]
fn a_verified_token_costs_one_signature_check_until_it_ends_or_the_ttl_does() {
    let pair = Ed25519::generate();
    let verifier = Verifier::new(Config::default(), vec![Key::from_ed25519(&pair.public()).unwrap()]).unwrap();
    let token = ed_token(&pair, PAYLOAD);
    for _ in 0..50 {
        assert_eq!(verifier.verify(&token, today()).unwrap().user, "bob");
    }
    assert_eq!(verifier.stats(), Stats { signatures_checked: 1, cache_hits: 49 });
    // past the ttl (60 s) it is checked again
    verifier.verify(&token, today() + Duration::from_secs(61)).unwrap();
    assert_eq!(verifier.stats().signatures_checked, 2);
}

#[test]
fn a_remembered_token_is_forgotten_at_its_exp() {
    let pair = Ed25519::generate();
    let exp = 1_797_292_800 + 10;
    let payload = format!(r#"{{"sub":"bob","exp":{exp},"oxrtc_permissions":[{{"action":"read"}}]}}"#);
    let config = Config { policy: Policy { leeway: Duration::ZERO, ..Config::default().policy }, ..Config::default() };
    let verifier = Verifier::new(config, vec![Key::from_ed25519(&pair.public()).unwrap()]).unwrap();
    let token = ed_token(&pair, &payload);
    assert!(verifier.verify(&token, today()).is_ok());
    assert!(verifier.verify(&token, today() + Duration::from_secs(9)).is_ok());
    assert_eq!(verifier.stats().signatures_checked, 1);
    let late = verifier.verify(&token, today() + Duration::from_secs(10)).unwrap_err();
    assert_eq!(late, JwtError::Claims(ClaimsError::Expired));
}

#[test]
fn a_refused_token_is_not_remembered() {
    let pair = Ed25519::generate();
    let verifier = Verifier::new(Config::default(), vec![Key::from_ed25519(&pair.public()).unwrap()]).unwrap();
    let wrong_audience = Verifier::new(
        Config { policy: Policy { audience: Some("x".into()), ..Config::default().policy }, ..Config::default() },
        vec![Key::from_ed25519(&pair.public()).unwrap()],
    )
    .unwrap();
    let token = ed_token(&pair, PAYLOAD);
    assert!(verifier.verify(&token, today()).is_ok());
    for _ in 0..3 {
        assert!(wrong_audience.verify(&token, today()).is_err());
    }
    assert_eq!(wrong_audience.stats(), Stats { signatures_checked: 3, cache_hits: 0 });
}

#[test]
fn a_ttl_of_zero_turns_the_memory_off() {
    let pair = Ed25519::generate();
    let verifier = Verifier::new(
        Config { cache_ttl: Duration::ZERO, ..Config::default() },
        vec![Key::from_ed25519(&pair.public()).unwrap()],
    )
    .unwrap();
    let token = ed_token(&pair, PAYLOAD);
    for _ in 0..3 {
        verifier.verify(&token, today()).unwrap();
    }
    assert_eq!(verifier.stats(), Stats { signatures_checked: 3, cache_hits: 0 });
}

#[test]
fn replacing_the_keys_forgets_what_the_old_ones_vouched_for() {
    let (old, new) = (Ed25519::generate(), Ed25519::generate());
    let verifier = Verifier::new(Config::default(), vec![Key::from_ed25519(&old.public()).unwrap()]).unwrap();
    let token = ed_token(&old, PAYLOAD);
    assert!(verifier.verify(&token, today()).is_ok());
    verifier.set_keys(vec![Key::from_ed25519(&new.public()).unwrap()]).unwrap();
    assert_eq!(verifier.verify(&token, today()).unwrap_err(), JwtError::Signature);
    assert!(verifier.verify(&ed_token(&new, PAYLOAD), today()).is_ok());
    assert_eq!(
        verifier.set_keys(vec![Key::from_secret(&[b'k'; 32]).unwrap()]),
        Err(ConfigError::KeyWithoutAlgorithm { index: 0, family: Family::Hmac })
    );
}

#[test]
fn a_verdict_reached_on_the_old_keys_is_not_remembered_once_the_keys_were_replaced() {
    let (old, new) = (Ed25519::generate(), Ed25519::generate());
    let verifier = Verifier::new(Config::default(), vec![Key::from_ed25519(&old.public()).unwrap()]).unwrap();
    let token = ed_token(&old, PAYLOAD);
    let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    // a request that took its keys, then the identity server rotated, then the request finished
    let started = verifier.snapshot();
    verifier.set_keys(vec![Key::from_ed25519(&new.public()).unwrap()]).unwrap();
    assert!(verifier.verify_in(&started, &token, digest, today()).is_ok(), "it was valid when it started");
    assert_eq!(verifier.verify(&token, today()).unwrap_err(), JwtError::Signature, "the revoked key vouches no more");
    assert_eq!(verifier.stats().cache_hits, 0);
}

#[test]
fn the_memory_is_bounded() {
    let verifier = Verifier::new(
        Config { algorithms: vec![Algorithm::Hs256], ..Config::default() },
        vec![Key::from_secret(&[b'k'; 32]).unwrap()],
    )
    .unwrap();
    for n in 0..(MAX_CACHE_ENTRIES + 10) {
        let payload = format!(r#"{{"sub":"u{n}","exp":4102444800,"oxrtc_permissions":[{{"action":"read"}}]}}"#);
        verifier.verify(&mint::hs256(&[b'k'; 32], r#"{"alg":"HS256"}"#, &payload), today()).unwrap();
    }
    assert!(verifier.cache.lock().unwrap().len() <= MAX_CACHE_ENTRIES);
}

#[test]
fn a_token_is_one_part_of_the_fixed_work_not_of_the_attackers_choosing() {
    let verifier = Verifier::new(fixture_config(), fixture_keys()).unwrap();
    let big = format!("{}.{}.{}", mint::b64(br#"{"alg":"RS256"}"#), "a".repeat(token::MAX_TOKEN_BYTES), "b");
    assert_eq!(verifier.verify(&big, today()).unwrap_err(), JwtError::Token(TokenError::TooLarge));
    assert_eq!(verifier.stats().signatures_checked, 0);
}

#[test]
fn a_token_that_names_its_own_key_is_not_believed() {
    // jwk, jku, x5u and x5c in the header are never read: the key set is the operator's
    let pair = Ed25519::generate();
    let verifier =
        Verifier::new(Config::default(), vec![Key::from_ed25519(&Ed25519::generate().public()).unwrap()]).unwrap();
    let header = format!(
        r#"{{"alg":"EdDSA","jku":"https://evil.example/jwks","jwk":{{"kty":"OKP","crv":"Ed25519","x":"{}"}}}}"#,
        mint::b64(&pair.public())
    );
    assert_eq!(verifier.verify(&pair.token(&header, PAYLOAD), today()).unwrap_err(), JwtError::Signature);
}

const GOLDEN: &str = include_str!("../../tests/golden/mediamtx_jwt.json");

/// MediaMTX 1.21.3's verdict on every token of the corpus (`scripts/auth_jwt_golden_mtx.py`)
/// against oxrtc's: equal, except where the fixtures say oxrtc is stricter on purpose
/// ("better": MediaMTX lets it through), where MediaMTX cannot be asked (a shared secret
/// cannot be given to it) and where the verdict is the permission's (a path).
#[test]
fn golden() {
    let golden: serde_json::Value = serde_json::from_str(GOLDEN).unwrap();
    assert_eq!(golden["mediamtx"], "1.21.3");
    let verifier = Verifier::new(fixture_config(), fixture_keys()).unwrap();
    let (mut equal, mut better, mut skipped) = (0, 0, 0);
    for case in corpus() {
        let name = case["name"].as_str().unwrap();
        let theirs =
            golden["cases"][name]["verdict"].as_str().unwrap_or_else(|| panic!("{name} has no golden verdict"));
        let ours = verifier.verify(case["token"].as_str().unwrap(), today());
        let marked = |key: &str| case.get(key).is_some_and(|v| v == &serde_json::Value::Bool(true));
        if marked("mtx_na") {
            assert_eq!(theirs, "deny", "{name}: MediaMTX cannot hold a shared secret");
            assert!(ours.is_ok(), "{name}");
            skipped += 1;
        } else if marked("by_permission") {
            // MediaMTX refuses at the permission (cam2 is not cam1); the token itself verifies
            assert_eq!(theirs, "deny", "{name}");
            assert!(ours.is_ok(), "{name}");
            skipped += 1;
        } else if marked("better") {
            assert_eq!(theirs, "allow", "{name}: marked better, so MediaMTX must be the lenient one");
            assert!(ours.is_err(), "{name}: oxrtc must refuse what MediaMTX lets through");
            better += 1;
        } else {
            assert_eq!(theirs == "allow", ours.is_ok(), "{name}: MediaMTX says {theirs}, oxrtc says {ours:?}");
            equal += 1;
        }
    }
    assert_eq!((equal, better, skipped), (35, 4, 4), "the corpus changed: update the counts and the decision's table");
}
