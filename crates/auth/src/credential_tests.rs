use proptest::prelude::*;

use super::*;
use crate::hashing::{Ha1Algorithm, argon2id_line, bcrypt_line, ha1_line, sha256_line};

const REFERENCE_ARGON2: &str = "$argon2id$v=19$m=65536,t=2,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
const BCRYPT_2A: &str = "$2a$04$QpCWmBJ.Uj9e55zcQGULCuefCvsBj2oEJw0/scRN2wW8jqNG3xu6W";
const BCRYPT_2B: &str = "$2b$04$MQOpTia3EdDL2yChvJc.guQ4dedak7lfViJK2YmJcXBPSIDBt0mUi";
const BCRYPT_2Y: &str = "$2y$05$klExO/7HvufgPR/yR5dlw.kphYCAnL8N1P1CRoreg475k8CFgX0dm";
const SHA256: &str = "QQTTb42iwlQ0n4WDZ5Pr4CngyVcGOjTJHC6SAxh7VjE=";
const HA1_MD5: &str = "26542b8cc2d427d1a5d9305e0538f69c";
const HA1_SHA256: &str = "a4b4308e3113fc19a09ea6e023fe6fac69a0255cd6245d4680c5195360f03165";

fn kind(line: &str) -> Result<SecretKind, SecretError> {
    Secret::parse_text(line, &Options::default()).map(|secret| secret.kind())
}

#[test]
fn every_written_form_is_read_as_its_kind() {
    let table = [
        ("hunter2", SecretKind::Plain),
        ("p@ss w0rd with spaces", SecretKind::Plain),
        ("pass\u{e9}", SecretKind::Plain),
        ("$ecret", SecretKind::Plain),
        ("$2z$04$nothing", SecretKind::Plain),
        ("$2x$04$nothing", SecretKind::Plain),
        ("$argon", SecretKind::Plain),
        ("plain:sha256:abc", SecretKind::Plain),
        ("plain:plain:x", SecretKind::Plain),
    ];
    for (line, expected) in table {
        assert_eq!(kind(line), Ok(expected), "{line}");
    }
    assert_eq!(kind(&format!("sha256:{SHA256}")), Ok(SecretKind::Sha256));
    assert_eq!(kind(&format!("sha256:{}", SHA256.trim_end_matches('='))), Ok(SecretKind::Sha256), "unpadded");
    assert_eq!(kind(&format!("argon2:{REFERENCE_ARGON2}")), Ok(SecretKind::Argon2));
    assert_eq!(kind(REFERENCE_ARGON2), Ok(SecretKind::Argon2), "bare");
    assert_eq!(kind(&REFERENCE_ARGON2.replace("argon2id", "argon2i")), Ok(SecretKind::Argon2));
    for bcrypt in [BCRYPT_2A, BCRYPT_2B, BCRYPT_2Y] {
        assert_eq!(kind(bcrypt), Ok(SecretKind::Bcrypt), "bare {bcrypt}");
        assert_eq!(kind(&format!("bcrypt:{bcrypt}")), Ok(SecretKind::Bcrypt));
    }
    assert_eq!(kind(&format!("ha1:{HA1_MD5}")), Ok(SecretKind::Ha1));
    assert_eq!(kind(&format!("ha1:{}", HA1_MD5.to_uppercase())), Ok(SecretKind::Ha1), "upper case");
    assert_eq!(kind(&format!("ha1-sha256:{HA1_SHA256}")), Ok(SecretKind::Ha1Sha256));
}

#[test]
fn every_refused_form_is_refused_for_its_reason() {
    let long = "x".repeat(MAX_SECRET_BYTES + 1);
    let argon2d = REFERENCE_ARGON2.replace("argon2id", "argon2d");
    let short_salt = "$argon2id$v=19$m=4096,t=2,p=1$c2FsdA$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
    let no_hash = "$argon2id$v=19$m=4096,t=2,p=1$c29tZXNhbHQ";
    let wrong_version = "$argon2id$v=18$m=4096,t=2,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
    let unknown_variant = "$argon2x$v=19$m=4096,t=2,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
    let table: Vec<(String, SecretError)> = vec![
        (String::new(), SecretError::Empty),
        (long, SecretError::TooLong),
        ("tab\there".into(), SecretError::Control),
        ("line\nbreak".into(), SecretError::Control),
        ("nul\0".into(), SecretError::Control),
        ("del\u{7f}".into(), SecretError::Control),
        ("plain:".into(), SecretError::Empty),
        ("sha256:".into(), SecretError::BadSha256),
        ("sha256:not base64!".into(), SecretError::BadSha256),
        ("sha256:QQ==".into(), SecretError::BadSha256),
        (format!("sha256:{SHA256}{SHA256}"), SecretError::BadSha256),
        ("argon2:".into(), SecretError::BadArgon2),
        ("argon2:hunter2".into(), SecretError::BadArgon2),
        ("$argon2id$garbage".into(), SecretError::BadArgon2),
        (argon2d, SecretError::Argon2d),
        (short_salt.into(), SecretError::BadArgon2),
        (no_hash.into(), SecretError::BadArgon2),
        (wrong_version.into(), SecretError::BadArgon2),
        (unknown_variant.into(), SecretError::BadArgon2),
        ("bcrypt:".into(), SecretError::BadBcrypt),
        ("bcrypt:hunter2".into(), SecretError::BadBcrypt),
        (BCRYPT_2Y[..59].to_owned(), SecretError::BadBcrypt),
        (BCRYPT_2Y.replace("$05$", "$xx$"), SecretError::BadBcrypt),
        (BCRYPT_2Y.replace("$05$", "$03$"), SecretError::BadBcrypt),
        (BCRYPT_2Y.replace("klExO/", "kl!xO/"), SecretError::BadBcrypt),
        ("$2y$05$short".into(), SecretError::BadBcrypt),
        ("ha1:abc".into(), SecretError::BadHa1),
        (format!("ha1:{HA1_SHA256}"), SecretError::BadHa1),
        (format!("ha1-sha256:{HA1_MD5}"), SecretError::BadHa1),
        (format!("ha1:{}", HA1_MD5.replace('2', "g")), SecretError::BadHa1),
        ("file:/x".into(), SecretError::FileNested),
    ];
    for (line, expected) in table {
        let got = kind(&line).err();
        assert_eq!(got, Some(expected), "{}", line.chars().take(40).collect::<String>());
    }
}

#[test]
fn a_hash_asking_for_more_than_the_limits_is_refused_when_read() {
    let options = Options::default();
    // only the parameters matter: make the cheapest line and write the numbers in
    let cheapest = argon2id_line("pw", Argon2Cost { memory_kib: 8, passes: 1, lanes: 1 }, &options).unwrap();
    let with = |m: u32, t: u32, p: u32, options: &Options| {
        Secret::parse_text(&cheapest.replace("m=8,t=1,p=1", &format!("m={m},t={t},p={p}")), options)
    };
    assert!(with(65536, 10, 8, &options).is_ok(), "the limits themselves pass");
    assert_eq!(with(65537, 2, 1, &options).err(), Some(SecretError::Argon2Memory));
    assert_eq!(with(4096, 11, 1, &options).err(), Some(SecretError::Argon2Passes));
    assert_eq!(with(4096, 2, 9, &options).err(), Some(SecretError::Argon2Lanes));
    let tight = Options { argon2_max_memory_kib: 1024, ..Options::default() };
    assert_eq!(Secret::parse_text(REFERENCE_ARGON2, &tight).err(), Some(SecretError::Argon2Memory));
    let cheap = Options { bcrypt_max_cost: 4, ..Options::default() };
    assert_eq!(Secret::parse_text(BCRYPT_2Y, &cheap).err(), Some(SecretError::BcryptCost));
    assert!(Secret::parse_text(BCRYPT_2A, &cheap).is_ok());
    let cost_31 = format!("$2y$31${}", &BCRYPT_2Y[7..]);
    assert_eq!(kind(&cost_31), Err(SecretError::BcryptCost));
}

#[test]
fn an_argon2_line_that_asks_for_absurd_parameters_is_refused_without_the_work() {
    // m = 4 GiB, t = 4 billion: refused by reading the numbers, never by trying
    let line =
        "$argon2id$v=19$m=4294967295,t=4294967295,p=16777215$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
    assert_eq!(kind(line), Err(SecretError::Argon2Memory));
    let line = "$argon2id$v=19$m=65536,t=4294967295,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
    assert_eq!(kind(line), Err(SecretError::Argon2Passes));
}

#[test]
fn the_password_limit_is_1024_bytes_counted_in_bytes() {
    assert_eq!(kind(&"x".repeat(MAX_SECRET_BYTES)), Ok(SecretKind::Plain));
    assert_eq!(kind(&"x".repeat(MAX_SECRET_BYTES + 1)), Err(SecretError::TooLong));
    // 513 two-byte characters are 1026 bytes
    assert_eq!(kind(&"\u{e9}".repeat(513)), Err(SecretError::TooLong));
    assert_eq!(kind(&"\u{e9}".repeat(512)), Ok(SecretKind::Plain));
}

#[test]
fn debug_and_errors_never_show_a_secret() {
    let options = Options::default();
    let lines = [
        "correct horse battery staple".to_owned(),
        format!("sha256:{SHA256}"),
        format!("argon2:{REFERENCE_ARGON2}"),
        format!("bcrypt:{BCRYPT_2Y}"),
        format!("ha1:{HA1_MD5}"),
        format!("ha1-sha256:{HA1_SHA256}"),
    ];
    for line in &lines {
        let shown = format!("{:?}", Secret::parse_text(line, &options));
        let secret_part = line.split_once(':').map_or(line.as_str(), |(_, rest)| rest);
        assert!(!shown.contains(secret_part), "Debug shows {secret_part}");
        assert!(!shown.contains("horse"), "{shown}");
    }
    for bad in
        ["sha256:secretsecretsecret", "argon2:secretsecretsecret", "bcrypt:secretsecretsecret", "ha1:secretsecret"]
    {
        let error = Secret::parse_text(bad, &options).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!error.contains("secretsecret"), "{error}");
    }
}

#[test]
fn a_file_is_read_once_trimmed_and_never_named() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path.display().to_string()
    };
    let options = Options::default();
    let read = |path: &str| Secret::parse(&format!("file:{path}"), &options);
    assert_eq!(read(&write("lf", b"hunter2\n")).map(|s| s.kind()), Ok(SecretKind::Plain));
    let secret = read(&write("crlf", b"hunter2\r\n")).unwrap();
    assert!(secret.matches("u", b"hunter2"), "CRLF trimmed");
    let secret = read(&write("spaces", b" hunter2 ")).unwrap();
    assert!(secret.matches("u", b" hunter2 ") && !secret.matches("u", b"hunter2"), "only the line end is trimmed");
    let hash = format!("sha256:{SHA256}\n");
    assert_eq!(read(&write("hash", hash.as_bytes())).map(|s| s.kind()), Ok(SecretKind::Sha256));
    assert_eq!(read(&write("empty", b"")).err(), Some(SecretError::Empty));
    assert_eq!(read(&write("only-newline", b"\n")).err(), Some(SecretError::Empty));
    assert_eq!(read(&write("two-lines", b"a\nb\n")).err(), Some(SecretError::Control));
    assert_eq!(read(&write("nested", b"file:/etc/passwd\n")).err(), Some(SecretError::FileNested));
    assert_eq!(read(&write("binary", &[0xff, 0xfe, b'a'])).err(), Some(SecretError::FileInvalid));
    assert_eq!(read(&write("big", &[b'a'; 1025])).err(), Some(SecretError::FileInvalid));
    assert_eq!(read(&write("edge", &[b'a'; 1024])).map(|s| s.kind()), Ok(SecretKind::Plain));
    let missing = dir.path().join("absent").display().to_string();
    let error = read(&missing).err();
    assert_eq!(error, Some(SecretError::FileUnreadable));
    assert!(!error.map(|e| e.to_string()).unwrap_or_default().contains("absent"), "the path is never shown");
    assert_eq!(read(&dir.path().display().to_string()).err(), Some(SecretError::FileUnreadable), "a directory");
    assert_eq!(Secret::parse("file:", &options).err(), Some(SecretError::NoPath));
}

#[test]
fn a_relative_path_starts_at_the_configured_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("alice.secret"), "from the file\n").unwrap();
    let options = Options { base_dir: Some(dir.path().to_path_buf()), ..Options::default() };
    let secret = Secret::parse("file:alice.secret", &options).unwrap();
    assert!(secret.matches("alice", b"from the file"));
    assert_eq!(Secret::parse("file:alice.secret", &Options::default()).err(), Some(SecretError::FileUnreadable));
}

#[test]
fn the_lines_this_crate_makes_are_read_back() {
    let options = Options::default();
    let argon2 = argon2id_line("pw", Argon2Cost { memory_kib: 64, passes: 1, lanes: 1 }, &options).unwrap();
    assert_eq!(kind(&argon2), Ok(SecretKind::Argon2));
    assert_eq!(kind(&bcrypt_line("pw", 4, &options).unwrap()), Ok(SecretKind::Bcrypt));
    assert_eq!(kind(&sha256_line("pw").unwrap()), Ok(SecretKind::Sha256));
    assert_eq!(kind(&ha1_line("alice", "pw", Ha1Algorithm::Md5).unwrap()), Ok(SecretKind::Ha1));
    assert_eq!(kind(&ha1_line("alice", "pw", Ha1Algorithm::Sha256).unwrap()), Ok(SecretKind::Ha1Sha256));
}

#[test]
fn the_cost_estimate_orders_the_kinds() {
    let options = Options::default();
    let cheap = Secret::parse_text("pw", &options).unwrap().cost_estimate_us();
    let argon2 = Secret::parse_text(REFERENCE_ARGON2, &options).unwrap().cost_estimate_us();
    let bcrypt_low = Secret::parse_text(BCRYPT_2A, &options).unwrap().cost_estimate_us();
    assert!(cheap < bcrypt_low && bcrypt_low < argon2, "{cheap} {bcrypt_low} {argon2}");
    assert!(Secret::parse_text(REFERENCE_ARGON2, &options).unwrap().is_slow());
    assert!(!Secret::parse_text("pw", &options).unwrap().is_slow());
}

proptest! {
    #[test]
    fn any_text_is_a_secret_or_a_refusal_that_quotes_nothing(text in "\\PC{0,200}") {
        if let Err(error) = Secret::parse_text(&text, &Options::default()) {
            let shown = error.to_string();
            if text.len() > 4 {
                prop_assert!(!shown.contains(&text), "{shown}");
            }
        }
    }

    #[test]
    fn any_prefix_and_noise_never_panics(
        prefix in prop::sample::select(vec!["", "plain:", "sha256:", "argon2:", "bcrypt:", "ha1:", "ha1-sha256:", "$argon2id$", "$2y$", "file:"]),
        rest in "[ -~]{0,150}",
    ) {
        let _ = Secret::parse_text(&format!("{prefix}{rest}"), &Options::default());
    }

    #[test]
    fn a_plain_password_is_read_as_itself(text in "[a-zA-Z0-9 .,;!?@#%^&*()_+=-]{1,100}") {
        prop_assume!(!text.starts_with("sha256:") && !text.starts_with("plain:"));
        let secret = Secret::parse_text(&text, &Options::default()).unwrap();
        prop_assert!(secret.matches("u", text.as_bytes()));
        let longer = format!("{text}x");
        prop_assert!(!secret.matches("u", longer.as_bytes()));
    }
}
