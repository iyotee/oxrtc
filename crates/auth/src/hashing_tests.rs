use super::*;
use crate::credential::{SecretError, SecretKind};

fn options() -> Options {
    Options::default()
}

fn cheap_argon2() -> Argon2Cost {
    Argon2Cost { memory_kib: 64, passes: 1, lanes: 1 }
}

#[test]
fn the_sha256_line_is_the_one_mediamtx_reads() {
    // MediaMTX: "sha256:" + base64(sha256(password)), computed here by Python's hashlib
    assert_eq!(sha256_line("correct horse").as_deref(), Ok("sha256:QQTTb42iwlQ0n4WDZ5Pr4CngyVcGOjTJHC6SAxh7VjE="));
}

#[test]
fn the_digest_keys_are_the_ones_rfc_7616_defines() {
    // hashlib.md5(b"alice:oxrtc:correct horse") and hashlib.sha256 of the same bytes
    assert_eq!(
        ha1_line("alice", "correct horse", Ha1Algorithm::Md5).as_deref(),
        Ok("ha1:26542b8cc2d427d1a5d9305e0538f69c")
    );
    assert_eq!(
        ha1_line("alice", "correct horse", Ha1Algorithm::Sha256).as_deref(),
        Ok("ha1-sha256:a4b4308e3113fc19a09ea6e023fe6fac69a0255cd6245d4680c5195360f03165")
    );
    // RFC 2617's own example: Mufasa:testrealm@host.com:Circle Of Life
    let key = Ha1Algorithm::Md5.key("Mufasa", "testrealm@host.com", b"Circle Of Life");
    assert_eq!(hex_encode(&key), "939e7578ed9e3c518a452acee763bce9");
    assert_eq!(Ha1Algorithm::Md5.len(), 16);
    assert_eq!(Ha1Algorithm::Sha256.len(), 32);
}

#[test]
fn a_made_line_is_salted_and_reads_back() {
    let a = argon2id_line("pw", cheap_argon2(), &options()).unwrap();
    let b = argon2id_line("pw", cheap_argon2(), &options()).unwrap();
    assert_ne!(a, b, "a fresh salt each time");
    assert!(a.starts_with("argon2:$argon2id$v=19$m=64,t=1,p=1$"), "{a}");
    let c = bcrypt_line("pw", 4, &options()).unwrap();
    assert!(c.starts_with("bcrypt:$2y$04$") && c.len() == 7 + 60, "{c}");
    assert_ne!(c, bcrypt_line("pw", 4, &options()).unwrap());
    let secret = Secret::parse_text(&a, &options()).unwrap();
    assert!(secret.matches("u", b"pw") && !secret.matches("u", b"pW"));
}

#[test]
fn the_defaults_are_the_owasp_floor_and_inside_the_limits() {
    let cost = Argon2Cost {
        memory_kib: DEFAULT_ARGON2_MEMORY_KIB,
        passes: DEFAULT_ARGON2_PASSES,
        lanes: DEFAULT_ARGON2_LANES,
    };
    assert_eq!((cost.memory_kib, cost.passes, cost.lanes), (19456, 2, 1));
    let line = argon2id_line("pw", cost, &options()).unwrap();
    assert!(line.contains("m=19456,t=2,p=1"), "{line}");
    assert!(Secret::parse_text(&line, &options()).is_ok());
    assert_eq!(DEFAULT_BCRYPT_COST, 12);
}

#[test]
fn a_line_is_refused_for_a_bad_password_user_or_parameter() {
    let o = options();
    for bad in ["", "tab\t", "new\nline", &"x".repeat(1025)] {
        assert_eq!(sha256_line(bad), Err(HashError::BadPassword));
        assert_eq!(argon2id_line(bad, cheap_argon2(), &o), Err(HashError::BadPassword));
        assert_eq!(bcrypt_line(bad, 4, &o), Err(HashError::BadPassword));
        assert_eq!(ha1_line("alice", bad, Ha1Algorithm::Md5), Err(HashError::BadPassword));
    }
    for bad in ["", "a:b", "tab\t", &"u".repeat(257)] {
        assert_eq!(ha1_line(bad, "pw", Ha1Algorithm::Md5), Err(HashError::BadUser));
    }
    let over = |m, t, p| argon2id_line("pw", Argon2Cost { memory_kib: m, passes: t, lanes: p }, &o);
    assert_eq!(over(65537, 1, 1), Err(HashError::BadArgon2Params), "memory above the limit");
    assert_eq!(over(64, 11, 1), Err(HashError::BadArgon2Params), "passes above the limit");
    assert_eq!(over(64, 1, 9), Err(HashError::BadArgon2Params), "lanes above the limit");
    assert_eq!(over(0, 1, 1), Err(HashError::BadArgon2Params));
    assert_eq!(over(64, 0, 1), Err(HashError::BadArgon2Params));
    assert_eq!(over(64, 1, 0), Err(HashError::BadArgon2Params));
    assert_eq!(over(7, 1, 1), Err(HashError::BadArgon2Params), "under 8 KiB a lane");
    assert_eq!(bcrypt_line("pw", 3, &o), Err(HashError::BadBcryptCost));
    assert_eq!(bcrypt_line("pw", 15, &o), Err(HashError::BadBcryptCost));
    assert!(bcrypt_line("pw", 4, &o).is_ok());
}

#[test]
fn an_error_never_quotes_the_password_or_the_user() {
    let shown = [
        sha256_line("tab\tsecretsecret").unwrap_err().to_string(),
        ha1_line("us:ersecret", "pw", Ha1Algorithm::Md5).unwrap_err().to_string(),
    ];
    assert!(shown.iter().all(|s| !s.contains("secretsecret") && !s.contains("ersecret")), "{shown:?}");
}

#[test]
fn a_dummy_has_the_work_factor_of_what_it_stands_for() {
    let o = options();
    let argon2 = Secret::parse_text(&argon2id_line("pw", cheap_argon2(), &o).unwrap(), &o).unwrap();
    let dummy = dummy_like(&argon2, &o).unwrap();
    assert_eq!(dummy.kind(), SecretKind::Argon2);
    assert_eq!(dummy.cost_estimate_us(), argon2.cost_estimate_us());
    assert!(!dummy.matches("u", b"pw"), "the dummy's password is nobody's");
    let bcrypt = Secret::parse_text(&bcrypt_line("pw", 5, &o).unwrap(), &o).unwrap();
    let dummy = dummy_like(&bcrypt, &o).unwrap();
    assert_eq!(dummy.kind(), SecretKind::Bcrypt);
    assert_eq!(dummy.cost_estimate_us(), bcrypt.cost_estimate_us());
    assert!(dummy_like(&Secret::parse_text("pw", &o).unwrap(), &o).is_none(), "nothing to equalize");
    assert_eq!(Secret::parse_text("argon2:", &o).err(), Some(SecretError::BadArgon2));
}

#[test]
fn hex_round_trips_and_refuses_what_is_not_hex() {
    assert_eq!(hex_encode(&[0, 1, 0xab, 0xff]), "0001abff");
    assert_eq!(hex_decode("0001ABff"), Some(vec![0, 1, 0xab, 0xff]));
    assert_eq!(hex_decode(""), Some(vec![]));
    for bad in ["0", "abc", "zz", "0x", "\u{e9}\u{e9}", "+1"] {
        assert_eq!(hex_decode(bad), None, "{bad}");
    }
}
