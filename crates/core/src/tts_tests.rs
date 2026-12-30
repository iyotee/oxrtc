use proptest::prelude::*;

use super::*;

fn request(text: &str) -> SpeechRequest {
    SpeechRequest { text: text.to_owned(), voice: None, lang: None }
}

#[test]
fn a_phrase_keeps_every_character_a_person_writes() {
    for text in [
        "Someone's at the door",
        r#"He said "hello""#,
        "100% & $5 [now] {here} a:b; c,d=e \\ f",
        "Il y a quelqu'un à l'entrée ?\r\n\tDeux lignes.",
        "你好",
    ] {
        assert_eq!(check_text(text), Ok(()), "{text:?}");
    }
    assert!(check_text(&"é".repeat(MAX_TEXT_CHARS)).is_ok(), "characters are counted, not bytes");
}

#[test]
fn a_blank_long_or_control_carrying_phrase_is_refused() {
    for text in ["", "  \n ", "a\0b", "bell\u{7}", "esc\u{1b}[1m"] {
        assert!(check_text(text).is_err(), "{text:?}");
    }
    assert!(check_text(&"a".repeat(MAX_TEXT_CHARS + 1)).is_err());
}

#[test]
fn a_voice_is_a_token() {
    for voice in ["slt", "kal16", "en_US-lessac-medium", "en-US-JennyNeural", "tts.piper:amy", "Microsoft David", "a+b"]
    {
        assert_eq!(check_voice(voice), Ok(()), "{voice}");
    }
    for voice in [
        "",
        "../x",
        "a/b",
        "slt:text=x",
        "a\\b",
        "-v",
        ".hidden",
        " a",
        "a ",
        "a'b",
        "a\nb",
        "%s",
        "é",
        &"a".repeat(129),
    ] {
        assert!(check_voice(voice).is_err(), "{voice:?}");
    }
}

#[test]
fn a_language_is_a_tag() {
    for lang in ["en", "fr-CH", "zh_Hant", "en-US"] {
        assert_eq!(check_lang(lang), Ok(()), "{lang}");
    }
    for lang in ["", "-en", "1x", "en US", "en;q=1", "../", &"a".repeat(36)] {
        assert!(check_lang(lang).is_err(), "{lang:?}");
    }
    let bad = SpeechRequest { lang: Some("e n".into()), ..request("hi") };
    assert!(bad.check().unwrap_err().starts_with("lang:"));
    let bad = SpeechRequest { voice: Some("x=y".into()), ..request("hi") };
    assert!(bad.check().unwrap_err().starts_with("voice:"));
    assert!(request("hi").check().is_ok());
}

#[test]
fn a_kept_phrase_is_the_engines_and_the_voices_own() {
    let cache = PhraseCache::default();
    assert!(cache.is_empty());
    cache.put("flite", request("hi"), Bytes::from_static(b"one"));
    assert_eq!(cache.get("flite", &request("hi")).as_deref(), Some(b"one".as_slice()));
    assert_eq!(cache.get("http", &request("hi")), None);
    assert_eq!(cache.get("flite", &SpeechRequest { voice: Some("slt".into()), ..request("hi") }), None);
    assert_eq!(cache.get("flite", &SpeechRequest { lang: Some("en".into()), ..request("hi") }), None);
    cache.put("flite", request("hi"), Bytes::from_static(b"two"));
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.get("flite", &request("hi")).as_deref(), Some(b"two".as_slice()));
}

#[test]
fn the_cache_forgets_the_least_recently_used_and_keeps_its_bounds() {
    let cache = PhraseCache::default();
    for n in 0..CACHE_ENTRIES {
        cache.put("flite", request(&n.to_string()), Bytes::from_static(b"x"));
    }
    assert!(cache.get("flite", &request("0")).is_some(), "used: it is the newest now");
    cache.put("flite", request("new"), Bytes::from_static(b"x"));
    assert_eq!(cache.len(), CACHE_ENTRIES);
    assert!(cache.get("flite", &request("0")).is_some());
    assert!(cache.get("flite", &request("1")).is_none(), "the oldest went");

    let half = Bytes::from(vec![0; CACHE_BYTES / 2]);
    cache.put("flite", request("a"), half.clone());
    cache.put("flite", request("b"), half.clone());
    assert_eq!(cache.len(), 2, "two halves fill it");
    cache.put("flite", request("c"), half);
    assert!(cache.get("flite", &request("a")).is_none());
    cache.put("flite", request("huge"), Bytes::from(vec![0; CACHE_BYTES + 1]));
    assert!(cache.get("flite", &request("huge")).is_none());
    assert_eq!(cache.len(), 2);
}

proptest! {
    #[test]
    fn what_passes_the_checks_is_bounded(text in "\\PC{0,1100}", voice in "\\PC{0,140}", lang in "\\PC{0,40}") {
        if check_text(&text).is_ok() {
            prop_assert!(text.chars().count() <= MAX_TEXT_CHARS);
        }
        if check_voice(&voice).is_ok() {
            prop_assert!(voice.len() <= MAX_VOICE_BYTES);
            prop_assert!(!voice.contains(['/', '\\', '=', '\'', '"']));
        }
        if check_lang(&lang).is_ok() {
            prop_assert!(lang.is_ascii() && lang.len() <= MAX_LANG_BYTES);
        }
    }
}
