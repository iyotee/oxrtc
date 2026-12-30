//! The proptest twins of the fuzz targets of this crate: the same harness on
//! generated input, so that the invariants are held on every run of the tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use crate::fuzzing::{endpoints_hold, hook_command, hook_template};
use crate::translate::{Translated, translate_command};

fn hostile() -> impl Strategy<Value = String> {
    prop_oneof![
        "\\PC{0,60}",
        Just("a\r\nX-Injected: 1".to_owned()),
        Just("evil.example/@host".to_owned()),
        Just("\"},{\"x\":\"".to_owned()),
        Just("a&b=c#d?e".to_owned()),
        Just("\u{85}\u{2028}\u{0}".to_owned()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn any_bytes_hold_the_template_invariants(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(hook_template(&data), Ok(()));
    }

    #[test]
    fn a_template_with_hostile_values_holds_them(
        template in "(https?://[a-z.]{1,12}(:[0-9]{2,4})?/)?[a-z/?=&{}$|_A-Z0-9]{0,80}",
        a in hostile(), b in hostile(), c in hostile(),
    ) {
        let data = format!("{template}\0{a}\0{b}\0{c}");
        prop_assert_eq!(hook_template(data.as_bytes()), Ok(()));
    }
}

#[test]
fn the_seeds_hold() {
    for seed in [
        "http://h:81/p/{stream}?q={query}&e={error}\0a/../b\0x\r\ny\0\"",
        "http://h/{stream|raw}\0a",
        "{\"text\": \"{event} {stream}\"}\0a\"b\\\0c",
        "http://{stream}.example.net/\0evil",
        "$MTX_PATH ${MTX_QUERY} $G1\0\u{0}",
    ] {
        assert_eq!(hook_template(seed.as_bytes()), Ok(()), "{seed:?}");
    }
}

#[test]
fn a_parsed_section_holds_its_endpoints() {
    use crate::config::{Endpoint, RawEndpoint};
    let mut hooks = crate::section::HooksConfig::default();
    let raw = RawEndpoint { url: Some("https://h.example/hook?token=SECRET".into()), ..RawEndpoint::default() };
    hooks.endpoints.push(Endpoint::build("a", raw).unwrap());
    assert_eq!(endpoints_hold(&hooks), Ok(()));
}

/// Pieces of real command lines, and what breaks them.
fn words() -> impl Strategy<Value = String> {
    let pieces = [
        "curl",
        "wget",
        "-s",
        "-X",
        "POST",
        "-H",
        "-d",
        "-m",
        "5",
        "-qO-",
        "--header=",
        "--json",
        "http://h/x",
        "a:",
        "$MTX_PATH",
        "${G1}",
        "$HOME",
        "${",
        "'",
        "\"",
        "\\",
        " ",
        "|",
        "&&",
        ";",
        "`",
        "$(",
        "{",
        "}",
        "[",
        "]",
        "#",
        "@",
        "é",
        "\n",
        "\t",
    ];
    proptest::collection::vec((proptest::sample::select(pieces.to_vec()), any::<bool>()), 0..24).prop_map(|list| {
        list.into_iter().map(|(word, space)| if space { format!("{word} ") } else { word.to_owned() }).collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn any_bytes_hold_the_command_invariants(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(hook_command(&data), Ok(()));
    }

    #[test]
    fn a_line_of_real_pieces_holds_them(line in words()) {
        prop_assert_eq!(hook_command(format!("curl {line}").as_bytes()), Ok(()));
        prop_assert_eq!(hook_command(line.as_bytes()), Ok(()));
    }

    #[test]
    fn a_refusal_never_quotes_an_argument(line in words()) {
        // The secret stands where a password, a header or a path would.
        let line = format!("curl -H 'A: Zq9SECRETzq' {line} -u Zq9SECRETzq http://h/Zq9SECRETzq {line}");
        if let Translated::Unsupported(reason) = translate_command("runOnRead", &line) {
            prop_assert!(!reason.contains("SECRET"), "{line:?}: {reason}");
        }
    }
}

#[test]
fn the_command_seeds_hold() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hook_command");
    let mut read = 0;
    for entry in std::fs::read_dir(seeds).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(hook_command(&bytes), Ok(()));
        read += 1;
    }
    assert!(read >= 6, "{read} seeds");
}
