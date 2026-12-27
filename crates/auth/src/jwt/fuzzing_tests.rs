use proptest::prelude::*;

use super::*;

#[test]
fn the_harness_accepts_its_own_valid_token_and_nothing_else() {
    assert_eq!(token(&[]), Ok(()));
    assert_eq!(token(b"a.b.c"), Ok(()));
    assert_eq!(
        token(&mint::hs256(SECRET, HEADER, PAYLOAD).into_bytes()),
        Err("a token made of arbitrary bytes was accepted".to_owned())
    );
}

#[test]
fn every_byte_of_a_valid_token_changed_is_refused() {
    let length = mint::hs256(SECRET, HEADER, PAYLOAD).len();
    for position in 0..length {
        let high = u8::try_from(position >> 8).unwrap();
        let low = u8::try_from(position & 0xff).unwrap();
        for change in [1u8, 0x20, 0x80, 0xff] {
            assert_eq!(token(&[high, low, change]), Ok(()), "byte {position} xor {change:#x}");
        }
    }
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/jwt_token");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(token(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 40, "only {replayed} seeds under {}", dir.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn arbitrary_bytes_never_panic_and_are_never_accepted(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        prop_assert_eq!(token(&data), Ok(()));
    }

    #[test]
    fn text_shaped_like_a_token_is_refused(
        a in "[A-Za-z0-9_-]{0,200}", b in "[A-Za-z0-9_-]{0,200}", c in "[A-Za-z0-9_-]{0,200}"
    ) {
        prop_assert_eq!(token(format!("{a}.{b}.{c}").as_bytes()), Ok(()));
    }
}

mod jwks {
    use proptest::prelude::*;

    use super::super::jwks_doc;

    #[test]
    fn the_harness_passes_what_it_is_built_for() {
        assert_eq!(jwks_doc(&[]), Ok(()));
        assert_eq!(jwks_doc(include_bytes!("../../tests/fixtures/jwt/jwks.json")), Ok(()));
        assert_eq!(jwks_doc(br#"{"keys":[{"kty":"oct","k":"AAAA"}]}"#), Ok(()));
        let doc = br#"{"issuer":"https://idp.example/realms/main","jwks_uri":"https://evil.example/k"}"#;
        assert_eq!(jwks_doc(doc), Ok(()));
    }

    #[test]
    fn the_committed_seeds_pass() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/jwks_doc");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(jwks_doc(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
            replayed += 1;
        }
        assert!(replayed >= 8, "only {replayed} seeds under {}", dir.display());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn arbitrary_bytes_break_nothing(data in proptest::collection::vec(any::<u8>(), 0..4096)) {
            prop_assert_eq!(jwks_doc(&data), Ok(()));
        }

        #[test]
        fn json_shaped_documents_break_nothing(
            kty in "(RSA|EC|OKP|oct|x)", crv in "(P-256|Ed25519|x)", a in "[A-Za-z0-9_-]{0,90}", b in "[A-Za-z0-9_-]{0,90}",
            usage in "(sig|enc)", extra in "(,\"d\":\"AAAA\"|)"
        ) {
            let doc = format!(r#"{{"keys":[{{"kty":"{kty}","crv":"{crv}","x":"{a}","y":"{b}","n":"{a}","e":"{b}","k":"{a}","use":"{usage}"{extra}}}]}}"#);
            prop_assert_eq!(jwks_doc(doc.as_bytes()), Ok(()));
        }
    }
}
