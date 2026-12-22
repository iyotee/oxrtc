use sha2::{Digest, Sha256};

use super::*;
use crate::credential::Options;

fn response(user: &str, algorithm: DigestAlgorithm, qop: bool, proof: &str) -> DigestResponse {
    DigestResponse {
        username: user.into(),
        realm: REALM.into(),
        nonce: "dcd98b7102dd2f0e8b11d0f600bfb0c093".into(),
        uri: "/dir/index.html".into(),
        method: "GET".into(),
        response: proof.into(),
        qop: qop.then(|| "auth".to_owned()),
        nc: qop.then(|| "00000001".to_owned()),
        cnonce: qop.then(|| "0a4f113b".to_owned()),
        algorithm,
    }
}

#[test]
fn rfc_2617_s_example_is_reproduced() {
    // Section 3.5: Mufasa / Circle Of Life at testrealm@host.com.
    let mut sent = response("Mufasa", DigestAlgorithm::Md5, true, "");
    sent.realm = "testrealm@host.com".into();
    let ha1 = "939e7578ed9e3c518a452acee763bce9";
    assert_eq!(expected_response(ha1, &sent).as_deref(), Some("6629fae49393a05397450978507c4ef1"));
}

#[test]
fn rfc_7616_s_sha256_example_is_reproduced() {
    let mut sent = response("Mufasa", DigestAlgorithm::Sha256, true, "");
    sent.nonce = "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v".into();
    sent.cnonce = Some("f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ".into());
    let ha1 = hex_encode(&Sha256::digest(b"Mufasa:http-auth@example.org:Circle of Life"));
    assert_eq!(
        expected_response(&ha1, &sent).as_deref(),
        Some("753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1")
    );
}

#[test]
fn a_plain_password_and_its_ha1_line_answer_alike() {
    let options = Options::default();
    let plain = Secret::parse("pw", &options).unwrap();
    let key = Secret::parse(&crate::hashing::ha1_line("bob", "pw", Ha1Algorithm::Md5).unwrap(), &options).unwrap();
    let ha1 = hex_encode(&Ha1Algorithm::Md5.key("bob", REALM, b"pw"));
    for qop in [false, true] {
        let proof = expected_response(&ha1, &response("bob", DigestAlgorithm::Md5, qop, "")).unwrap();
        let sent = response("bob", DigestAlgorithm::Md5, qop, &proof);
        assert!(matches(&plain, &sent) && matches(&key, &sent), "qop {qop}");
        assert!(matches(&plain, &response("bob", DigestAlgorithm::Md5, qop, &proof.to_uppercase())), "hex case");
        let wrong = response("bob", DigestAlgorithm::Md5, qop, &"0".repeat(32));
        assert!(!matches(&plain, &wrong) && !matches(&key, &wrong));
    }
}

#[test]
fn the_user_the_realm_and_the_algorithm_are_part_of_the_proof() {
    let options = Options::default();
    let plain = Secret::parse("pw", &options).unwrap();
    let ha1 = hex_encode(&Ha1Algorithm::Md5.key("bob", REALM, b"pw"));
    let proof = expected_response(&ha1, &response("bob", DigestAlgorithm::Md5, true, "")).unwrap();
    assert!(matches(&plain, &response("bob", DigestAlgorithm::Md5, true, &proof)));
    assert!(!matches(&plain, &response("eve", DigestAlgorithm::Md5, true, &proof)), "another user's key differs");
    let mut elsewhere = response("bob", DigestAlgorithm::Md5, true, &proof);
    elsewhere.realm = "other".into();
    assert!(!matches(&plain, &elsewhere));
    assert!(!matches(&plain, &response("bob", DigestAlgorithm::Sha256, true, &proof)));
    let mut tampered = response("bob", DigestAlgorithm::Md5, true, &proof);
    tampered.uri.push('x');
    assert!(!matches(&plain, &tampered));
}

#[test]
fn a_hashed_password_cannot_answer_a_digest_challenge() {
    let options = Options::default();
    let hashed = Secret::parse(&crate::hashing::sha256_line("pw").unwrap(), &options).unwrap();
    assert!(!can_answer(&hashed));
    assert!(!matches(&hashed, &response("bob", DigestAlgorithm::Md5, false, &"0".repeat(32))));
    assert!(can_answer(&Secret::parse("pw", &options).unwrap()));
}

#[test]
fn a_qop_the_server_never_offers_or_one_without_its_parts_is_refused() {
    let ha1 = "939e7578ed9e3c518a452acee763bce9";
    let mut sent = response("bob", DigestAlgorithm::Md5, true, "");
    sent.qop = Some("auth-int".into());
    assert_eq!(expected_response(ha1, &sent), None);
    sent.qop = Some("auth".into());
    sent.cnonce = None;
    assert_eq!(expected_response(ha1, &sent), None);
}
