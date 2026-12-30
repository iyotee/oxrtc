#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn words(line: &str) -> Vec<String> {
    split(line).unwrap().into_iter().map(|w| w.text).collect()
}

#[test]
fn quotes_and_backslashes_are_read_as_shellquote_reads_them() {
    for (line, expected) in [
        ("curl http://h/a?x=1&y=2", &["curl", "http://h/a?x=1&y=2"][..]),
        ("  a\t\tb \n c ", &["a", "b", "c"]),
        ("a 'b c' \"d e\"", &["a", "b c", "d e"]),
        ("a'b'\"c\"d", &["abcd"]),
        ("a b\\ c", &["a", "b c"]),
        ("a \\\n b", &["a", "b"]),
        ("a\\\nb", &["ab"]),
        (r#""x\"y\\z\$w\n""#, &[r#"x"y\z$w\n"#]),
        (r"'x\y'", &[r"x\y"]),
        ("a '' \"\"", &["a", "", ""]),
        ("é 'ü ß'", &["é", "ü ß"]),
    ] {
        assert_eq!(words(line), expected, "{line:?}");
    }
    for line in ["'a", "\"a", "a \\", "\"a\\"] {
        assert!(split(line).is_err(), "{line:?}");
    }
}

#[test]
fn only_an_unquoted_word_is_plain_and_only_there_is_a_substitution_one() {
    let parsed = split("a | '|' \\; `x` '`y`' $(z) \"$(w)\"").unwrap();
    let plain: Vec<bool> = parsed.iter().map(|w| w.plain).collect();
    assert_eq!(plain, [true, true, false, false, true, false, true, false]);
    let substitution: Vec<bool> = parsed.iter().map(|w| w.substitution).collect();
    assert_eq!(substitution, [false, false, false, false, true, false, true, false]);
}

fn text(t: &str) -> Piece {
    Piece::Text(t.to_owned())
}

fn var(v: &str) -> Piece {
    Piece::Variable(v.to_owned())
}

#[test]
fn a_dollar_is_read_as_os_expand_reads_it() {
    assert_eq!(expand("a=$MTX_PATH&b").unwrap(), [text("a="), var("MTX_PATH"), text("&b")]);
    assert_eq!(expand("${G1}x$G2y").unwrap(), [var("G1"), text("x"), var("G2y")]);
    assert_eq!(expand("$$HOME").unwrap(), [var("$"), text("HOME")]);
    assert_eq!(expand("$12").unwrap(), [var("1"), text("2")]);
    assert_eq!(expand("cost: $. $ $(x) é$").unwrap(), [text("cost: $. $ $(x) é$")]);
    assert!(expand("${").is_err() && expand("${}").is_err() && expand("a${x").is_err());
}
