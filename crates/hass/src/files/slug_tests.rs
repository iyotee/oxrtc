#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

/// The right-hand sides come from `python-slugify` 9.1.3 (Home Assistant
/// 2026.11.3's `homeassistant.util.slugify`, `separator="_"`), asked for each
/// name by `work/hasshasimp/slug_ref.py` on 2026-12-28.
const REFERENCE: &[(&str, &str)] = &[
    ("Front Door", "front_door"),
    ("Cam 2", "cam_2"),
    ("Café Entrée", "cafe_entree"),
    ("Straße", "strasse"),
    ("Garage - Nord", "garage_nord"),
    ("1st floor", "1st_floor"),
    ("Joe's cam", "joe_s_cam"),
    ("  spaced   out  ", "spaced_out"),
    ("UPPER_case", "upper_case"),
    ("Ünïcödé Ångström", "unicode_angstrom"),
    ("Año Nuevo", "ano_nuevo"),
    ("!!!", "unknown"),
    ("ŁÓDŹ Żółć", "lodz_zolc"),
    ("Cam #3 (back)", "cam_3_back"),
    ("Çà et là", "ca_et_la"),
    ("Door.Bell", "door_bell"),
    ("Æther Œuvre", "aether_oeuvre"),
    ("2,000 views", "2000_views"),
    ("a,b", "a_b"),
    ("Naïve—dash", "naive_dash"),
    ("İstanbul", "istanbul"),
    ("Ørsted", "orsted"),
    ("Ĳsselmeer", "ijsselmeer"),
    ("Ťřešť", "trest"),
    ("Hall   ", "hall"),
    ("42", "42"),
];

#[test]
fn every_name_gives_what_home_assistant_gives() {
    for (name, slug) in REFERENCE {
        assert_eq!(slugify(name).as_deref(), Some(*slug), "the slug of {name:?}");
    }
}

#[test]
fn an_empty_name_has_an_empty_slug_and_a_name_of_punctuation_is_unknown() {
    assert_eq!(slugify("").as_deref(), Some(""));
    assert_eq!(slugify("   ").as_deref(), Some("unknown"));
    assert_eq!(camera_entity_id("---").as_deref(), Some("camera.unknown"));
}

#[test]
fn a_decomposed_accent_is_dropped_like_a_precomposed_one() {
    // "e" and a combining acute, as a macOS file name or a pasted word has it.
    assert_eq!(slugify("Cafe\u{301}").as_deref(), Some("cafe"));
}

#[test]
fn a_letter_the_table_cannot_promise_gives_no_slug() {
    // Cyrillic, Greek, Han and the euro sign are transliterated by Home
    // Assistant ("EUR", "Kamera"); offering a guess would offer a wrong id.
    for name in ["Камера", "Κάμερα", "摄像头", "Prix 1,5€", "Cam \u{1F600}"] {
        assert_eq!(slugify(name), None, "{name:?}");
        assert_eq!(camera_entity_id(name), None, "{name:?}");
    }
}

#[test]
fn the_entity_id_is_the_domain_and_the_slug() {
    assert_eq!(camera_entity_id("Front Door").as_deref(), Some("camera.front_door"));
}

#[test]
fn the_slug_never_starts_or_ends_with_a_separator_and_holds_only_a_to_z_0_to_9_and_underscore() {
    for name in ["__a__", "  -x- ", "a\tb\nc", "\u{a0}a\u{2003}b\u{a0}", "A.B.C", "((x))"] {
        let slug = slugify(name).unwrap_or_default();
        assert!(!slug.starts_with('_') && !slug.ends_with('_'), "{name:?} gave {slug:?}");
        assert!(!slug.contains("__"), "{name:?} gave {slug:?}");
        assert!(slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'), "{slug:?}");
    }
}

mod property {
    use proptest::prelude::*;

    use super::super::slugify;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn any_text_gives_a_clean_slug_or_none_and_never_panics(text in "\\PC{0,64}") {
            if let Some(slug) = slugify(&text) {
                prop_assert!(!slug.starts_with('_') && !slug.ends_with('_'));
                prop_assert!(!slug.contains("__"));
                prop_assert!(slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'));
            }
        }

        #[test]
        fn the_slug_of_a_slug_is_itself(text in "[ -~]{0,48}") {
            if let Some(slug) = slugify(&text) {
                prop_assert_eq!(slugify(&slug), Some(slug));
            }
        }
    }
}
