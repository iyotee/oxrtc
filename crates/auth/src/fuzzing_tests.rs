//! The fuzz target's harness on stable, under proptest: random bytes, lines
//! near the real forms, and the committed seeds.

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes.
    #[test]
    fn any_bytes_keep_the_credential_invariants(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(credential(&data), Ok(()));
    }

    /// A prefix of the real forms and text that looks like what follows it.
    #[test]
    fn lines_near_the_real_forms_keep_them_too(
        prefix in prop::sample::select(vec![
            "", "plain:", "sha256:", "argon2:", "bcrypt:", "ha1:", "ha1-sha256:", "$argon2id$v=19$m=", "$argon2i$v=16$m=64,t=1,p=1$", "$2y$05$", "$2b$04$", "file:",
        ]),
        rest in "[A-Za-z0-9+/=$,.\\-]{0,100}",
        password in "[ -~]{0,30}",
    ) {
        let data = format!("{prefix}{rest}\0{password}");
        prop_assert_eq!(credential(data.as_bytes()), Ok(()));
    }
}

/// The committed seeds pass, and each of them reaches past the first check:
/// the hashed ones are read as their kind.
#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/auth_credential");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(credential(&data), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 10, "only {replayed} seeds under {}", dir.display());
    let kind = |name: &str| {
        let data = std::fs::read(dir.join(name)).unwrap();
        let line = data.split(|&b| b == 0).next().unwrap_or_default();
        Secret::parse_text(std::str::from_utf8(line).unwrap(), &options()).map(|s| s.kind())
    };
    assert_eq!(kind("sha256"), Ok(SecretKind::Sha256));
    assert_eq!(kind("argon2_small").ok(), Some(SecretKind::Argon2));
    assert_eq!(kind("bcrypt_2y_cost5"), Ok(SecretKind::Bcrypt));
    assert_eq!(kind("ha1_md5"), Ok(SecretKind::Ha1));
    assert_eq!(kind("ha1_sha256"), Ok(SecretKind::Ha1Sha256));
}
