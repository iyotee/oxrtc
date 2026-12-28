#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

#[test]
fn plain_words_pass_and_control_characters_become_spaces() {
    assert_eq!(scrub_excerpt(b"ok: queued\r\n\x1b[31mred\x00", &[]), "ok: queued   [31mred ");
    assert_eq!(scrub_excerpt(b"", &[]), "");
}

#[test]
fn a_long_token_is_removed_and_a_long_word_of_ordinary_text_is_too() {
    // A made-up token, written in two pieces so that no scanner takes the file for a leak.
    let token = ["tok-1234567890", "-ABCDEFGHIJKLMNOP"].concat();
    let text = scrub_excerpt(format!("error for token {token} end").as_bytes(), &[]);
    assert_eq!(text, "error for token [redacted] end");
    assert_eq!(scrub_excerpt(b"nineteen-chars-xxxx", &[]), "nineteen-chars-xxxx");
}

#[test]
fn needles_are_cut_out_wherever_they_are() {
    let text = scrub_excerpt(b"got /hook/s3cr3t-t0k and header Bearer abc123 ok", &["s3cr3t-t0k", "abc123", "ab"]);
    assert_eq!(text, "got /hook/[redacted] and header Bearer [redacted] ok");
}

#[test]
fn userinfo_of_an_echoed_address_is_removed() {
    let text = scrub_excerpt(b"see https://bob:hunter2@example.com/x and http://plain.example/y", &[]);
    assert_eq!(text, "see https://[redacted]@example.com/x and http://plain.example/y");
}

#[test]
fn the_excerpt_is_cut_at_1_kib_on_a_character_boundary() {
    let long = "é ".repeat(2000);
    let text = scrub_excerpt(long.as_bytes(), &[]);
    assert!(text.len() <= EXCERPT_MAX && text.starts_with("é é"));
    let invalid = scrub_excerpt(&[0xff, 0xfe, b'a'], &[]);
    assert!(invalid.ends_with('a'));
}

#[test]
fn a_urls_path_and_query_pieces_are_the_needles() {
    let needles = url_needles("https://hooks.slack.com/services/T000/B000/XXXXSECRET?token=abcdef123&x=1");
    assert!(needles.contains(&"services".to_owned()) && needles.contains(&"XXXXSECRET".to_owned()));
    assert!(needles.contains(&"abcdef123".to_owned()) && !needles.contains(&"hooks.slack.com".to_owned()));
    assert!(url_needles("http://127.0.0.1:9/").is_empty());
}
