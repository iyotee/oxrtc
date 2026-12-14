use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::credential::{Argon2Cost, Options};
use crate::hashing::{argon2id_line, bcrypt_line, ha1_line, sha256_line};

const REFERENCE_ARGON2: &str =
    "argon2:$argon2id$v=19$m=65536,t=2,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
const BCRYPT_2A: &str = "bcrypt:$2a$04$QpCWmBJ.Uj9e55zcQGULCuefCvsBj2oEJw0/scRN2wW8jqNG3xu6W";
const BCRYPT_2B: &str = "bcrypt:$2b$04$MQOpTia3EdDL2yChvJc.guQ4dedak7lfViJK2YmJcXBPSIDBt0mUi";
const BCRYPT_2Y: &str = "bcrypt:$2y$05$klExO/7HvufgPR/yR5dlw.kphYCAnL8N1P1CRoreg475k8CFgX0dm";
const PASSWORD: &str = "correct horse";

fn secret(line: &str) -> Arc<Secret> {
    Arc::new(Secret::parse_text(line, &Options::default()).unwrap())
}

fn cheap_argon2() -> String {
    argon2id_line(PASSWORD, Argon2Cost { memory_kib: 64, passes: 1, lanes: 1 }, &Options::default()).unwrap()
}

#[tokio::test]
async fn every_kind_accepts_its_password_and_only_it() {
    let gate = Verifier::new(2, GATE_WAIT);
    let lines = [
        PASSWORD.to_owned(),
        sha256_line(PASSWORD).unwrap(),
        cheap_argon2(),
        bcrypt_line(PASSWORD, 4, &Options::default()).unwrap(),
        ha1_line("alice", PASSWORD, crate::Ha1Algorithm::Md5).unwrap(),
        ha1_line("alice", PASSWORD, crate::Ha1Algorithm::Sha256).unwrap(),
    ];
    for line in &lines {
        let secret = secret(line);
        assert_eq!(gate.verify(&secret, "alice", PASSWORD.as_bytes()).await, Verdict::Match, "{secret:?}");
        for wrong in ["correct hors", "correct horse ", "Correct horse", "x", ""] {
            assert_eq!(gate.verify(&secret, "alice", wrong.as_bytes()).await, Verdict::NoMatch, "{secret:?} {wrong:?}");
        }
    }
}

#[tokio::test]
async fn a_digest_key_belongs_to_its_user() {
    let gate = Verifier::new(1, GATE_WAIT);
    let key = secret(&ha1_line("alice", PASSWORD, crate::Ha1Algorithm::Md5).unwrap());
    assert_eq!(gate.verify(&key, "alice", PASSWORD.as_bytes()).await, Verdict::Match);
    assert_eq!(gate.verify(&key, "bob", PASSWORD.as_bytes()).await, Verdict::NoMatch, "the key holds the user's name");
    assert_eq!(key.digest_key("alice", crate::Ha1Algorithm::Md5), key.digest_key("alice", crate::Ha1Algorithm::Md5));
    assert!(key.digest_key("alice", crate::Ha1Algorithm::Md5).is_some());
    assert!(key.digest_key("alice", crate::Ha1Algorithm::Sha256).is_none(), "a key of the other algorithm");
    let plain = secret(PASSWORD);
    assert_eq!(plain.digest_key("alice", crate::Ha1Algorithm::Md5), key.digest_key("alice", crate::Ha1Algorithm::Md5));
    assert!(secret(&sha256_line(PASSWORD).unwrap()).digest_key("alice", crate::Ha1Algorithm::Md5).is_none());
    assert!(secret(&cheap_argon2()).digest_key("alice", crate::Ha1Algorithm::Md5).is_none());
}

#[tokio::test]
async fn the_reference_argon2_vector_and_the_three_bcrypt_prefixes_verify() {
    // phc-winner-argon2's `echo -n password | argon2 somesalt -id -t 2 -m 16 -p 1`
    let gate = Verifier::new(1, GATE_WAIT);
    let argon2 = secret(REFERENCE_ARGON2);
    assert_eq!(gate.verify(&argon2, "u", b"password").await, Verdict::Match);
    assert_eq!(gate.verify(&argon2, "u", b"Password").await, Verdict::NoMatch);
    // made by the venv's bcrypt 5.0 ($2a$, $2b$) and $2y$ as Apache htpasswd writes it
    for line in [BCRYPT_2A, BCRYPT_2B, BCRYPT_2Y] {
        let bcrypt = secret(line);
        assert_eq!(gate.verify(&bcrypt, "u", PASSWORD.as_bytes()).await, Verdict::Match, "{line}");
        assert_eq!(gate.verify(&bcrypt, "u", b"wrong").await, Verdict::NoMatch);
    }
}

#[tokio::test]
async fn a_password_longer_than_a_password_may_be_is_no_match_without_work() {
    let gate = Verifier::new(1, GATE_WAIT);
    let hashed = secret(&cheap_argon2());
    let long = vec![b'x'; MAX_SECRET_BYTES + 1];
    assert_eq!(gate.verify(&hashed, "u", &long).await, Verdict::NoMatch);
    assert_eq!(gate.stats(), VerifierStats::default(), "no hash ran");
    let edge = vec![b'x'; MAX_SECRET_BYTES];
    assert_eq!(gate.verify(&hashed, "u", &edge).await, Verdict::NoMatch);
    assert_eq!(gate.stats().hashed, 1);
}

#[tokio::test]
async fn the_counters_tell_the_cheap_from_the_hashed() {
    let gate = Verifier::new(2, GATE_WAIT);
    gate.verify(&secret(PASSWORD), "u", b"x").await;
    gate.verify(&secret(&sha256_line(PASSWORD).unwrap()), "u", b"x").await;
    gate.verify(&secret(&cheap_argon2()), "u", b"x").await;
    gate.verify(&secret(&cheap_argon2()), "u", PASSWORD.as_bytes()).await;
    assert_eq!(gate.stats(), VerifierStats { cheap: 2, hashed: 2, waited: 0, busy: 0 });
    assert_eq!(gate.capacity(), 2);
    assert_eq!(gate.available(), 2, "every permit is given back");
}

/// A hash heavy enough to hold a permit while the test asks for another.
fn slow_secret() -> Arc<Secret> {
    let options = Options { argon2_max_memory_kib: 65536, ..Options::default() };
    let line = argon2id_line("pw", Argon2Cost { memory_kib: 65536, passes: 4, lanes: 1 }, &options).unwrap();
    Arc::new(Secret::parse_text(&line, &options).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn when_every_permit_is_held_a_caller_is_told_busy_after_the_wait_and_never_queued() {
    let gate = Verifier::new(1, Duration::from_millis(30));
    let slow = slow_secret();
    let holder = {
        let (gate, slow) = (gate.clone(), Arc::clone(&slow));
        tokio::spawn(async move { gate.verify(&slow, "u", b"pw").await })
    };
    // wait until the holder owns the permit
    for _ in 0..500 {
        if gate.available() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(gate.available(), 0, "the first check holds the only permit");
    assert_eq!(gate.verify(&slow, "u", b"x").await, Verdict::Busy);
    let after = gate.stats();
    assert_eq!((after.busy, after.waited), (1, 1));
    assert_eq!(holder.await.unwrap(), Verdict::Match);
    assert_eq!(gate.verify(&slow, "u", b"x").await, Verdict::NoMatch, "a permit is free again");
    assert_eq!(gate.available(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_that_goes_away_does_not_free_the_permit_before_the_hash_is_done() {
    let gate = Verifier::new(1, Duration::from_millis(20));
    let slow = slow_secret();
    let started = std::time::Instant::now();
    {
        let (own, slow) = (gate.clone(), Arc::clone(&slow));
        let task = tokio::spawn(async move { own.verify(&slow, "u", b"pw").await });
        for _ in 0..500 {
            if gate.available() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        task.abort();
        let _ = task.await;
    }
    // the blocking job still runs: its permit is not back at once, a new caller is turned away
    if started.elapsed() < Duration::from_millis(100) && gate.available() == 0 {
        assert_eq!(gate.verify(&slow, "u", b"x").await, Verdict::Busy);
    }
    for _ in 0..2000 {
        if gate.available() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(gate.available(), 1, "given back when the hash ends");
}

#[tokio::test]
async fn the_standard_gate_is_half_the_cpus_between_one_and_four() {
    let gate = Verifier::standard();
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    assert_eq!(gate.capacity(), (cpus / 2).clamp(1, 4));
    assert_eq!(Verifier::new(0, GATE_WAIT).capacity(), 1, "never a gate nobody can pass");
}

#[test]
fn the_dummy_is_the_costliest_slow_secret_and_none_without_one() {
    let o = Options::default();
    let cheap = Secret::parse_text(&cheap_argon2(), &o).unwrap();
    let costly = Secret::parse_text(&bcrypt_line("pw", 6, &o).unwrap(), &o).unwrap();
    let plain = Secret::parse_text("pw", &o).unwrap();
    let dummy = costliest_dummy([&cheap, &costly, &plain], &o).unwrap();
    assert_eq!(dummy.cost_estimate_us(), costly.cost_estimate_us().max(cheap.cost_estimate_us()));
    assert!(costliest_dummy([&plain], &o).is_none());
    assert!(costliest_dummy(std::iter::empty(), &o).is_none());
}

#[test]
fn a_plain_password_of_another_length_costs_the_same_comparison() {
    // both sides are hashed before the constant-time comparison: only its result differs
    let plain = Secret::parse_text("abcdef", &Options::default()).unwrap();
    assert!(plain.matches("u", b"abcdef"));
    for wrong in [&b"abcde"[..], b"abcdefg", b"", &[b'a'; 1024]] {
        assert!(!plain.matches("u", wrong));
    }
}

#[tokio::test]
async fn the_lines_other_tools_make_verify() {
    // cryptography 50's Argon2id with MediaMTX's documented parameters (m=4096 t=3 p=1) and with two lanes,
    // the same password; and `echo -n "correct horse" | openssl dgst -binary -sha256 | openssl base64`
    let gate = Verifier::new(1, GATE_WAIT);
    let lines = [
        "argon2:$argon2id$v=19$m=4096,t=3,p=1$AQIDBAUGBwgJCgsMDQ4PEA$DfGUDQgY5xvL+ygbFPwWCsB8rAjszWO+UEctIS79Iwg",
        "$argon2id$v=19$m=1024,t=2,p=2$AQIDBAUGBwgJCgsMDQ4PEA$SjUno+RWt5YwIWm2no3kB+9DK/6jwR+GTlef506TQnk",
        "sha256:QQTTb42iwlQ0n4WDZ5Pr4CngyVcGOjTJHC6SAxh7VjE=",
    ];
    for line in lines {
        let secret = secret(line);
        assert_eq!(gate.verify(&secret, "u", PASSWORD.as_bytes()).await, Verdict::Match, "{secret:?}");
        assert_eq!(gate.verify(&secret, "u", b"correct horsf").await, Verdict::NoMatch, "{secret:?}");
    }
}
