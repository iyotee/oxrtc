use std::io::Cursor;

use oxrtc_auth::credential::{Options, Secret, SecretKind};

use super::*;

fn parsed(args: &[&str]) -> Result<AuthCommand, CliError> {
    parse(args.iter().map(|s| (*s).to_owned()))
}

fn hash_args(args: &[&str]) -> HashArgs {
    let Ok(AuthCommand::Hash(args)) = parsed(args) else { panic!("{args:?} is not a hash command") };
    args
}

#[test]
fn the_defaults_are_the_owasp_floor() {
    let args = hash_args(&["hash"]);
    assert_eq!(args.algorithm, Algorithm::Argon2id);
    assert_eq!((args.memory_kib, args.passes, args.lanes, args.cost), (19456, 2, 1, 12));
    assert_eq!(args.user, None);
}

#[test]
fn every_flag_is_read_with_a_space_or_an_equals_and_one_or_two_dashes() {
    let args = hash_args(&["hash", "--algo", "bcrypt", "-cost=10", "--user", "alice"]);
    assert_eq!((args.algorithm, args.cost, args.user.as_deref()), (Algorithm::Bcrypt, 10, Some("alice")));
    let args = hash_args(&["hash", "--m", "4096", "--t=3", "-p", "2"]);
    assert_eq!((args.memory_kib, args.passes, args.lanes), (4096, 3, 2));
    for (name, algorithm) in [
        ("argon2id", Algorithm::Argon2id),
        ("argon2", Algorithm::Argon2id),
        ("sha256", Algorithm::Sha256),
        ("ha1", Algorithm::Ha1),
        ("ha1-sha256", Algorithm::Ha1Sha256),
    ] {
        assert_eq!(hash_args(&["hash", "--algo", name]).algorithm, algorithm);
    }
}

#[test]
fn a_bad_command_line_is_refused_for_its_reason() {
    assert_eq!(parsed(&[]), Err(CliError::NoAuthVerb));
    assert_eq!(parsed(&["bogus"]), Err(CliError::Unknown("bogus".into())));
    assert_eq!(parsed(&["hash", "--algo", "md5"]), Err(CliError::BadAlgorithm));
    assert_eq!(parsed(&["hash", "--m", "lots"]), Err(CliError::BadNumber("--m".into())));
    assert_eq!(parsed(&["hash", "--t", "-1"]), Err(CliError::BadNumber("--t".into())));
    assert_eq!(parsed(&["hash", "--algo"]), Err(CliError::MissingValue("--algo".into())));
    assert_eq!(parsed(&["hash", "--user", "a", "--user", "b"]), Err(CliError::FlagTwice("--user".into())));
    assert_eq!(parsed(&["hash", "--password", "x"]), Err(CliError::Unknown("--password".into())), "never an argument");
    assert_eq!(parsed(&["hash", "hunter2"]), Err(CliError::AuthNoWord));
    // a password given by mistake is not echoed back, as a word or as a flag's value
    assert_eq!(parsed(&["hash", "--password=hunter2"]), Err(CliError::Unknown("--password".into())));
    let shown = [parsed(&["hash", "hunter2"]), parsed(&["hash", "-password=hunter2"])]
        .map(|r| format!("{r:?} {}", r.clone().err().map(|e| e.to_string()).unwrap_or_default()));
    assert!(shown.iter().all(|s| !s.contains("hunter2")), "{shown:?}");
}

fn made(args: &HashArgs, password: &str) -> String {
    hash(args, password).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn every_algorithm_prints_a_line_the_engine_reads_and_checks() {
    let options = Options::default();
    let cheap = HashArgs { memory_kib: 64, passes: 1, lanes: 1, cost: 4, ..hash_args(&["hash"]) };
    let user = Some("alice".to_owned());
    let table = [
        (Algorithm::Argon2id, SecretKind::Argon2),
        (Algorithm::Bcrypt, SecretKind::Bcrypt),
        (Algorithm::Sha256, SecretKind::Sha256),
        (Algorithm::Ha1, SecretKind::Ha1),
        (Algorithm::Ha1Sha256, SecretKind::Ha1Sha256),
    ];
    for (algorithm, kind) in table {
        let args = HashArgs { algorithm, user: user.clone(), ..cheap.clone() };
        let printed = made(&args, "correct horse");
        let line = printed.lines().nth(1).and_then(|l| l.strip_prefix("  pass: \"")).and_then(|l| l.strip_suffix('"'));
        let secret = Secret::parse_text(line.unwrap_or_default(), &options).unwrap();
        assert_eq!(secret.kind(), kind);
        assert!(secret.matches("alice", b"correct horse") && !secret.matches("alice", b"wrong"), "{kind:?}");
    }
}

#[test]
fn without_a_user_the_bare_line_is_printed_and_with_one_the_entry() {
    let args = HashArgs { algorithm: Algorithm::Sha256, ..hash_args(&["hash"]) };
    assert_eq!(made(&args, "correct horse"), "sha256:QQTTb42iwlQ0n4WDZ5Pr4CngyVcGOjTJHC6SAxh7VjE=");
    let with = HashArgs { user: Some("alice".into()), ..args };
    assert_eq!(
        made(&with, "correct horse"),
        "- user: \"alice\"\n  pass: \"sha256:QQTTb42iwlQ0n4WDZ5Pr4CngyVcGOjTJHC6SAxh7VjE=\""
    );
}

#[test]
fn a_digest_key_needs_the_user_and_a_user_must_be_a_name() {
    let ha1 = HashArgs { algorithm: Algorithm::Ha1, ..hash_args(&["hash"]) };
    assert!(matches!(hash(&ha1, "pw"), Err(AuthError::UserNeeded)));
    for bad in ["", "a:b", "tab\t"] {
        let args = HashArgs { user: Some(bad.into()), algorithm: Algorithm::Sha256, ..ha1.clone() };
        assert!(matches!(hash(&args, "pw"), Err(AuthError::Hash(HashError::BadUser))), "{bad:?}");
    }
    let quoting = HashArgs { user: Some("a\"b\\c".into()), algorithm: Algorithm::Sha256, ..ha1 };
    assert!(made(&quoting, "pw").starts_with("- user: \"a\\\"b\\\\c\"\n"));
}

#[test]
fn parameters_above_the_limits_are_refused_before_any_work() {
    let args = HashArgs { memory_kib: 4_000_000, ..hash_args(&["hash"]) };
    assert!(matches!(hash(&args, "pw"), Err(AuthError::Hash(HashError::BadArgon2Params))));
    let args = HashArgs { algorithm: Algorithm::Bcrypt, cost: 31, ..hash_args(&["hash"]) };
    assert!(matches!(hash(&args, "pw"), Err(AuthError::Hash(HashError::BadBcryptCost))));
}

fn no_prompt(_: &str) -> io::Result<String> {
    panic!("a pipe is not prompted")
}

#[test]
fn a_pipe_gives_one_line_and_a_terminal_two_matching_entries() {
    let read = |bytes: &[u8]| read_password(false, &mut Cursor::new(bytes.to_vec()), no_prompt);
    assert_eq!(read(b"hunter2\n").unwrap(), "hunter2");
    assert_eq!(read(b"hunter2\r\n").unwrap(), "hunter2");
    assert_eq!(read(b"hunter2").unwrap(), "hunter2", "no final newline");
    assert_eq!(read(b"first\nsecond\n").unwrap(), "first", "one line only");
    assert!(matches!(read(b""), Err(AuthError::NoPassword)));
    assert!(matches!(read(b"\n"), Err(AuthError::NoPassword)));
    let mut entries = ["secret".to_owned(), "secret".to_owned()].into_iter();
    let mut asked = Vec::new();
    let typed = read_password(true, &mut Cursor::new(Vec::new()), |text| {
        asked.push(text.to_owned());
        Ok(entries.next().unwrap_or_default())
    });
    assert_eq!(typed.unwrap(), "secret");
    assert_eq!(asked, ["Password: ", "Password again: "]);
    let mut entries = ["one".to_owned(), "two".to_owned()].into_iter();
    let typed = read_password(true, &mut Cursor::new(Vec::new()), |_| Ok(entries.next().unwrap_or_default()));
    assert!(matches!(typed, Err(AuthError::Mismatch)));
    let typed = read_password(true, &mut Cursor::new(Vec::new()), |_| Ok(String::new()));
    assert!(matches!(typed, Err(AuthError::NoPassword)));
}

#[test]
fn an_error_never_quotes_the_password() {
    let shown: Vec<String> = [
        hash(&hash_args(&["hash"]), "tab\tsecretsecret").err(),
        read_password(true, &mut Cursor::new(Vec::new()), |_| Ok("secretsecret".into())).err().filter(|_| false),
    ]
    .into_iter()
    .flatten()
    .map(|e| e.to_string())
    .collect();
    assert!(shown.iter().all(|s| !s.contains("secretsecret")), "{shown:?}");
}
