#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

const USER: &str = "admin";
const PASS: &str = "s3cret";

fn peer(last: u8) -> Option<IpAddr> {
    Some(IpAddr::from([192, 168, 1, last]))
}

fn table() -> DigestTable {
    DigestTable::new("oxrtc", &Limits::DEFAULT)
}

fn nonce_of(challenge: &str) -> String {
    let at = challenge.find("nonce=\"").unwrap() + 7;
    challenge[at..].split('"').next().unwrap().to_string()
}

/// What a client sends for `nonce`.
fn answer(alg: Algorithm, nonce: &str, nc: &str, uri: &str, password: &str) -> String {
    let ha1 = alg.hex(&format!("{USER}:oxrtc:{password}"));
    let ha2 = alg.hex(&format!("POST:{uri}"));
    let response = alg.hex(&format!("{ha1}:{nonce}:{nc}:abcdef:auth:{ha2}"));
    format!(
        "Digest username=\"{USER}\", realm=\"oxrtc\", nonce=\"{nonce}\", uri=\"{uri}\", algorithm={}, \
         qop=auth, nc={nc}, cnonce=\"abcdef\", response=\"{response}\"",
        alg.name()
    )
}

fn check(t: &DigestTable, header: &str, peer: Option<IpAddr>, now: i64) -> Outcome {
    t.verify(&Request { header, method: "POST", target: "/onvif/device_service", peer, now }, USER, PASS)
}

#[test]
fn the_hashes_match_the_vectors_of_rfc_7616() {
    let nonce = "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v";
    let cnonce = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
    for (alg, want) in [
        (Algorithm::Sha256, "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1"),
        (Algorithm::Md5, "8ca523f5e9506fed4657c9700eebdbec"),
    ] {
        let ha1 = alg.hex("Mufasa:http-auth@example.org:Circle of Life");
        let ha2 = alg.hex("GET:/dir/index.html");
        assert_eq!(alg.hex(&format!("{ha1}:{nonce}:00000001:{cnonce}:auth:{ha2}")), want, "{alg:?}");
    }
}

#[test]
fn a_challenge_offers_md5_then_sha256_over_one_nonce() {
    let t = table();
    let c = t.challenge(peer(1), 100, false);
    assert_eq!(c.len(), 2);
    assert!(c[0].contains("algorithm=MD5") && c[1].contains("algorithm=SHA-256"), "{c:?}");
    assert_eq!(nonce_of(&c[0]), nonce_of(&c[1]));
    assert!(c.iter().all(|h| h.contains("qop=\"auth\"") && h.contains("realm=\"oxrtc\"") && !h.contains("stale")));
    assert!(t.challenge(peer(1), 100, true)[0].contains("stale=true"));
}

#[test]
fn a_right_answer_is_granted_with_either_algorithm_and_nc_must_grow() {
    for alg in [Algorithm::Sha256, Algorithm::Md5] {
        let t = table();
        let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
        let uri = "/onvif/device_service";
        assert_eq!(check(&t, &answer(alg, &nonce, "00000001", uri, PASS), peer(1), 101), Outcome::Granted, "{alg:?}");
        assert_eq!(
            check(&t, &answer(alg, &nonce, "00000001", uri, PASS), peer(1), 102),
            Outcome::Rejected,
            "a replayed nc is a guess"
        );
        assert_eq!(check(&t, &answer(alg, &nonce, "00000002", uri, PASS), peer(1), 103), Outcome::Granted);
        assert_eq!(
            check(&t, &answer(alg, &nonce, "00000001", uri, PASS), peer(1), 104),
            Outcome::Rejected,
            "the first nc again, after a newer one"
        );
    }
}

/// One client, several connections: the requests of one nonce arrive in any
/// order (78 % of 640 were refused on the live listener when `nc` had to rise).
#[test]
fn requests_of_one_nonce_that_overtake_each_other_are_each_granted_once() {
    let t = table();
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let nc = |n: u32| answer(Algorithm::Md5, &nonce, &format!("{n:08x}"), "/onvif/device_service", PASS);
    for n in [3, 1, 2, 70, 7] {
        assert_eq!(check(&t, &nc(n), peer(1), 101), Outcome::Granted, "nc {n}");
    }
    for n in [3, 1, 2, 70, 7] {
        assert_eq!(check(&t, &nc(n), peer(1), 102), Outcome::Rejected, "nc {n} replayed");
    }
    assert_eq!(check(&t, &nc(6), peer(1), 103), Outcome::Rejected, "64 behind the newest: no longer remembered");
    assert_eq!(check(&t, &nc(1_000_000), peer(1), 104), Outcome::Granted);
    assert_eq!(check(&t, &nc(70), peer(1), 105), Outcome::Rejected);
}

/// An NVR opens all its channels at once from one address: every challenge it
/// was just given must still be good, and the nonces it is already using must
/// outlive a burst of new challenges.
#[test]
fn a_burst_of_clients_behind_one_address_keeps_its_nonces() {
    let t = table();
    let request = |nonce: &str, nc: &str| answer(Algorithm::Md5, nonce, nc, "/onvif/device_service", PASS);
    let nonces: Vec<String> = (0..128).map(|_| nonce_of(&t.challenge(peer(1), 100, false)[0])).collect();
    for nonce in &nonces {
        assert_eq!(check(&t, &request(nonce, "00000001"), peer(1), 101), Outcome::Granted);
    }
    for _ in 0..1000 {
        let _ = t.challenge(peer(1), 102, false);
    }
    assert_eq!(check(&t, &request(&nonces[0], "00000002"), peer(1), 103), Outcome::Granted, "a session in use");
}

#[test]
fn a_wrong_password_user_realm_or_algorithm_is_rejected() {
    let t = table();
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let uri = "/onvif/device_service";
    assert_eq!(check(&t, &answer(Algorithm::Md5, &nonce, "00000001", uri, "nope"), peer(1), 101), Outcome::Rejected);
    let good = answer(Algorithm::Md5, &nonce, "00000001", uri, PASS);
    assert_eq!(check(&t, &good.replace("username=\"admin\"", "username=\"root\""), peer(1), 101), Outcome::Rejected);
    assert_eq!(check(&t, &good.replace("realm=\"oxrtc\"", "realm=\"other\""), peer(1), 101), Outcome::Rejected);
    assert_eq!(check(&t, &good.replace("algorithm=MD5", "algorithm=MD5-sess"), peer(1), 101), Outcome::Rejected);
    assert_eq!(check(&t, &good.replace("qop=auth", "qop=auth-int"), peer(1), 101), Outcome::Rejected);
    assert_eq!(check(&t, &good.replace("userhash", "x"), peer(1), 101), Outcome::Granted);
    assert_eq!(check(&t, &format!("{good}, userhash=true"), peer(1), 101), Outcome::Rejected);
}

#[test]
fn a_right_answer_on_an_unknown_or_old_nonce_is_stale_not_a_failure() {
    let t = table();
    let uri = "/onvif/device_service";
    assert_eq!(check(&t, &answer(Algorithm::Md5, "deadbeef", "00000001", uri, PASS), peer(1), 100), Outcome::Stale);
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let a = answer(Algorithm::Md5, &nonce, "00000001", uri, PASS);
    assert_eq!(check(&t, &a, peer(1), 100 + 299), Outcome::Granted);
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let a = answer(Algorithm::Md5, &nonce, "00000001", uri, PASS);
    assert_eq!(check(&t, &a, peer(1), 100 + 300), Outcome::Stale, "aged 300 s");
}

#[test]
fn a_nonce_is_bound_to_the_address_it_was_issued_to() {
    let t = table();
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let a = answer(Algorithm::Md5, &nonce, "00000001", "/onvif/device_service", PASS);
    assert_eq!(check(&t, &a, peer(2), 101), Outcome::Rejected);
    assert_eq!(check(&t, &a, peer(1), 101), Outcome::Granted, "the owner of the nonce still can");
}

#[test]
fn the_uri_must_name_the_request_target_and_an_absolute_form_is_read_by_its_path() {
    let t = table();
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let other = answer(Algorithm::Md5, &nonce, "00000001", "/onvif/other", PASS);
    assert_eq!(check(&t, &other, peer(1), 101), Outcome::Rejected, "signed for another URL");
    let absolute = answer(Algorithm::Md5, &nonce, "00000001", "http://cam.local:1984/onvif/device_service", PASS);
    assert_eq!(check(&t, &absolute, peer(1), 101), Outcome::Granted);
}

#[test]
fn a_client_without_qop_uses_a_nonce_once() {
    let t = table();
    let nonce = nonce_of(&t.challenge(peer(1), 100, false)[0]);
    let uri = "/onvif/device_service";
    let ha1 = Algorithm::Md5.hex(&format!("{USER}:oxrtc:{PASS}"));
    let ha2 = Algorithm::Md5.hex(&format!("POST:{uri}"));
    let response = Algorithm::Md5.hex(&format!("{ha1}:{nonce}:{ha2}"));
    let header = format!(
        "Digest username=\"{USER}\", realm=\"oxrtc\", nonce=\"{nonce}\", uri=\"{uri}\", response=\"{response}\""
    );
    assert_eq!(check(&t, &header, peer(1), 101), Outcome::Granted);
    assert_eq!(check(&t, &header, peer(1), 102), Outcome::Rejected, "no nc to count: the nonce is spent");
}

#[test]
fn the_table_is_bounded_in_all_and_per_address() {
    let limits = Limits { max_digest_nonces: 16, max_digest_nonces_per_address: 3, ..Limits::DEFAULT };
    let t = DigestTable::new("oxrtc", &limits);
    for _ in 0..50 {
        let _ = t.challenge(peer(1), 100, false);
    }
    assert_eq!(t.len(), 3, "one address holds three");
    for last in 2..60 {
        let _ = t.challenge(peer(last), 100, false);
    }
    assert!(t.len() <= 16);
    // An address that floods does not take another's nonce.
    let t = DigestTable::new("oxrtc", &Limits { max_digest_nonces: 64, ..limits });
    let mine = nonce_of(&t.challenge(peer(200), 100, false)[0]);
    for _ in 0..20 {
        let _ = t.challenge(peer(201), 100, false);
    }
    let a = answer(Algorithm::Md5, &mine, "00000001", "/onvif/device_service", PASS);
    assert_eq!(check(&t, &a, peer(200), 101), Outcome::Granted);
}

#[test]
fn old_nonces_are_dropped_when_a_new_one_is_made() {
    let t = table();
    let _ = t.challenge(peer(1), 0, false);
    let _ = t.challenge(peer(2), 1000, false);
    assert_eq!(t.len(), 1);
}

#[test]
fn the_parameters_are_read_with_quotes_escapes_and_bounds() {
    let p = parse_params("Digest a=\"x, y\", b=2 ,c=\"q\\\"r\"").unwrap();
    assert_eq!(p, vec![("a".into(), "x, y".into()), ("b".into(), "2".into()), ("c".into(), "q\"r".into())]);
    assert!(parse_params("Basic YTpi").is_none());
    assert!(parse_params("Digest").is_none());
    let many: String = (0..17).map(|i| format!("p{i}=1")).collect::<Vec<_>>().join(",");
    assert!(parse_params(&format!("Digest {many}")).is_none(), "17 parameters");
    let fifteen: String = (0..16).map(|i| format!("p{i}=1")).collect::<Vec<_>>().join(",");
    assert_eq!(parse_params(&format!("Digest {fifteen}")).unwrap().len(), 16);
    assert!(parse_params(&format!("Digest a=\"{}\"", "x".repeat(300))).is_none(), "a long value");
    assert!(parse_params(&format!("Digest a=\"{}\"", "x".repeat(1100))).is_none(), "a long header");
    assert!(parse_params("Digest a=\"unterminated").is_none());
    assert!(parse_params("Digest =1").is_none());
    assert!(parse_params("Digest a b=1").is_none(), "a name with a space");
}

proptest::proptest! {
    #[test]
    fn no_header_makes_the_parser_panic_or_grow(header in "\\PC{0,1200}") {
        let _ = parse_params(&header);
        let t = table();
        let _ = t.verify(&Request { header: &header, method: "POST", target: "/", peer: None, now: 0 }, USER, PASS);
    }
}
