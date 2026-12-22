use proptest::prelude::*;

use super::*;

fn pairs(text: &str) -> Vec<(String, String)> {
    decode_options(text).unwrap()
}

fn kv(key: &str, value: &str) -> (String, String) {
    (key.to_owned(), value.to_owned())
}

/// go2rtc's README example and its test's, read as FFmpeg reads them.
#[test]
fn go2rtcs_forms_decode_as_ffmpeg_reads_them() {
    assert_eq!(pairs("fontsize=12"), [kv("fontsize", "12")]);
    assert_eq!(
        pairs("x=2:y=2:fontsize=12:fontcolor=white:box=1:boxcolor=black"),
        [
            kv("x", "2"),
            kv("y", "2"),
            kv("fontsize", "12"),
            kv("fontcolor", "white"),
            kv("box", "1"),
            kv("boxcolor", "black")
        ]
    );
    // The quotes are level 1's; the `\:` is level 2's, so the text drawtext
    // gets has a bare colon.
    assert_eq!(
        pairs(r"fontsize=12:text='%{localtime\:%Y-%m-%d %X}'"),
        [kv("fontsize", "12"), kv("text", "%{localtime:%Y-%m-%d %X}")]
    );
}

#[test]
fn a_quote_keeps_what_ends_a_filter() {
    // Quotes are consumed at level 1, so they do not keep a colon from level 2.
    assert_eq!(pairs(r"text='a,b;c[d]e\:f'"), [kv("text", "a,b;c[d]e:f")]);
    assert_eq!(pairs(r"text=a\,b"), [kv("text", "a,b")]);
    // Level 1 turns `\\:` into `\:`, which level 2 turns into a colon.
    assert_eq!(pairs(r"text=a\\:b=c"), [kv("text", "a:b=c")]);
}

#[test]
fn what_would_continue_the_graph_is_refused() {
    for hostile in ["text=a,movie=/etc/passwd", "text=a;b", "text=a[out]", "[in]text=a", "x=1,scale=1:1"] {
        assert!(matches!(decode_options(hostile), Err(SyntaxError::GraphDelimiter(_))), "{hostile}");
    }
}

#[test]
fn malformed_text_is_refused() {
    assert_eq!(decode_options("text='open"), Err(SyntaxError::OpenQuote));
    assert_eq!(decode_options("text=a\\"), Err(SyntaxError::TrailingBackslash));
    assert!(matches!(decode_options("Hello"), Err(SyntaxError::Positional(_))));
    assert!(matches!(decode_options("=5"), Err(SyntaxError::Positional(_))));
    assert!(matches!(decode_options("a=1:b"), Err(SyntaxError::Positional(_))));
    assert_eq!(pairs(""), []);
    assert_eq!(pairs("a=1:"), [kv("a", "1")]);
    assert_eq!(pairs("a="), [kv("a", "")]);
}

#[test]
fn unquoted_trailing_white_space_is_dropped_and_escaped_is_kept() {
    assert_eq!(pairs("text=Hello  :x=1"), [kv("text", "Hello"), kv("x", "1")]);
    assert_eq!(pairs(r"text=Hello\ :x=1"), [kv("text", "Hello"), kv("x", "1")]);
    assert_eq!(pairs(r"text=Hello\\ :x=1"), [kv("text", "Hello "), kv("x", "1")]);
    assert_eq!(pairs("text='Hello ':x=1"), [kv("text", "Hello"), kv("x", "1")]);
}

/// What the builder writes is what the readers give back, one level at a time
/// and both together, for text that is hard on both.
#[test]
fn what_is_written_reads_back() {
    let values = [
        "plain",
        "C:/Windows/Fonts/arial.ttf",
        "a,b;c[d]e",
        "it's",
        r"back\slash",
        "  padded  ",
        " ",
        "",
        "a=b",
        "%{localtime:%Y-%m-%d %X}",
        "min(10,h)",
        "'''",
        r"\\",
    ];
    for value in values {
        let written = format!("k={}:z=1", option_value(value));
        let at_level_one = graph_text(&written);
        assert_eq!(pairs(&at_level_one), [kv("k", value), kv("z", "1")], "{value:?} -> {at_level_one}");
    }
}

/// The known good form that FFmpeg 8.0.1 itself needed in the experiment: a
/// Windows font path, which has a colon, takes two backslashes.
#[test]
fn a_windows_font_path_takes_two_backslashes() {
    assert_eq!(
        graph_text(&format!("fontfile={}", option_value("C:/Windows/Fonts/arial.ttf"))),
        r"fontfile=C\\:/Windows/Fonts/arial.ttf"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// Any text written at both levels reads back, and never ends the filter.
    #[test]
    fn any_value_survives_both_levels(value in "[ -~\u{a0}-\u{2ff}]{0,40}") {
        let written = graph_text(&format!("k={}", option_value(&value)));
        prop_assert_eq!(pairs(&written), vec![kv("k", &value)]);
    }

    /// Any text at all is read or refused, never a panic.
    #[test]
    fn any_text_is_read_or_refused(text in "\\PC{0,60}") {
        let _ = decode_options(&text);
    }
}
