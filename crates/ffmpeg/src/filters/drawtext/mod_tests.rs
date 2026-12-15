use std::path::PathBuf;

use super::*;

fn font_path(name: &str) -> PathBuf {
    std::env::temp_dir().join("oxrtc-fonts").join(name)
}

fn fonts() -> FontSet {
    FontSet::new([font_path("arial.ttf"), font_path("DejaVuSans.ttf")])
}

fn parse(value: &str) -> Result<DrawText, DrawTextError> {
    DrawText::parse(value, &fonts())
}

fn ok(value: &str) -> DrawText {
    parse(value).unwrap_or_else(|e| panic!("{value}: {e}"))
}

/// The options of a filter string as FFmpeg reads them back, without the font.
fn read_back(filter: &str) -> Vec<(String, String)> {
    let options = filter.strip_prefix("drawtext=").unwrap();
    escape::decode_options(options).unwrap().into_iter().filter(|(key, _)| key != "fontfile").collect()
}

fn pairs(options: &[(&str, &str)]) -> Vec<(String, String)> {
    options.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

/// go2rtc's `TestDrawText` inputs, whose filter text is
/// `drawtext=fontsize=12:text='%{localtime\:%Y-%m-%d %X}'`: the same options with the
/// same values once both are read as FFmpeg reads them (ours adds the font).
#[test]
fn go2rtcs_test_drawtext_gives_the_same_options() {
    let theirs = r"fontsize=12:text='%{localtime\:%Y-%m-%d %X}'";
    let expected = escape::decode_options(theirs).unwrap();
    let ours = ok("fontsize=12");
    let without_font: Vec<(String, String)> =
        ours.options().filter(|(key, _)| *key != "fontfile").map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    assert_eq!(without_font, expected);
    assert_eq!(read_back(&ours.filter()), expected);
    // The option go2rtc's README suggests.
    let readme = ok("x=2:y=2:fontsize=12:fontcolor=white:box=1:boxcolor=black");
    assert_eq!(
        read_back(&readme.filter()),
        pairs(&[
            ("x", "2"),
            ("y", "2"),
            ("fontsize", "12"),
            ("fontcolor", "white"),
            ("box", "1"),
            ("boxcolor", "black"),
            ("text", "%{localtime:%Y-%m-%d %X}")
        ])
    );
}

#[test]
fn the_font_is_always_given_and_comes_first() {
    let drawn = ok("fontsize=12");
    assert_eq!(drawn.options().next(), Some(("fontfile", FontSet::argument(&font_path("arial.ttf")).as_str())));
    assert_eq!(drawn.option("fontfile"), Some(FontSet::argument(&font_path("arial.ttf")).as_str()));
    assert!(drawn.filter().starts_with("drawtext=fontfile="));
    let named = ok("fontfile=DejaVuSans:text=Hi");
    assert_eq!(named.option("fontfile"), Some(FontSet::argument(&font_path("DejaVuSans.ttf")).as_str()));
    let family = ok("font=DejaVu Sans:text=Hi");
    assert_eq!(family.option("fontfile"), named.option("fontfile"));
    assert_eq!(family.option("font"), None);
    // The file wins over a family, as in FFmpeg.
    assert_eq!(ok("font=DejaVu Sans:fontfile=arial:text=Hi").option("fontfile"), drawn.option("fontfile"));
}

#[test]
fn a_font_outside_the_list_is_refused_naming_the_list() {
    for value in [
        "fontfile=/etc/passwd",
        "fontfile=C\\\\:/Windows/win.ini",
        "fontfile=../arial.ttf",
        "fontfile=",
        "font=Comic Sans",
    ] {
        match parse(value) {
            Err(DrawTextError::FontNotListed(_, list)) => assert!(list.contains("arial.ttf"), "{value}: {list}"),
            other => panic!("{value}: {other:?}"),
        }
    }
    assert!(matches!(parse("font=a;b"), Err(DrawTextError::Value(..) | DrawTextError::Syntax(_))));
    assert!(matches!(parse(&format!("font={}", "a".repeat(65))), Err(DrawTextError::Value(..))));
    assert_eq!(DrawText::parse("text=Hi", &FontSet::default()), Err(DrawTextError::NoFont));
}

#[test]
fn fontconfig_is_used_only_when_allowed() {
    let open = FontSet::default().with_fontconfig(true);
    let family = DrawText::parse("font=Comic Sans:text=Hi", &open).unwrap();
    assert_eq!(family.option("font"), Some("Comic Sans"));
    assert_eq!(family.option("fontfile"), None);
    assert_eq!(DrawText::parse("text=Hi", &open).unwrap().option("font"), Some("Sans"));
    // A listed file still wins.
    assert!(
        DrawText::parse("font=arial:text=Hi", &fonts().with_fontconfig(true)).unwrap().option("fontfile").is_some()
    );
}

#[test]
fn values_are_written_canonically() {
    let drawn =
        ok("x=( w - tw ) / 2:y=h - th - 10:fontcolor=White@0.5:box=true:boxborderw=4|8:text_align=center|middle");
    assert_eq!(drawn.option("x"), Some("(w-tw)/2"));
    assert_eq!(drawn.option("y"), Some("h-th-10"));
    assert_eq!(drawn.option("fontcolor"), Some("white@0.5"));
    assert_eq!(drawn.option("box"), Some("1"));
    assert_eq!(drawn.option("boxborderw"), Some("4|8"));
    assert_eq!(drawn.option("text_align"), Some("center+middle"));
}

#[test]
fn the_text_is_the_given_one_or_the_timestamp() {
    assert_eq!(ok("text=Camera 1").option("text"), Some("Camera 1"));
    assert_eq!(ok("text='Cam, \"one\"; [a]'").option("text"), Some("Cam, \"one\"; [a]"));
    assert_eq!(ok("fontsize=10").option("text"), Some("%{localtime:%Y-%m-%d %X}"));
    assert_eq!(ok("text=100%").option("text"), Some(r"100\%"));
    assert_eq!(ok("expansion=none:text=100% %{n}").option("text"), Some("100% %{n}"));
    assert_eq!(parse("expansion=none"), Err(DrawTextError::Text(TextError::Empty)));
    assert!(matches!(parse("text="), Err(DrawTextError::Text(TextError::Empty))));
}

/// Thirty values, each of which reads a file, runs another filter, names a font
/// outside the list, or breaks the grammar: all refused, none reaches FFmpeg.
#[test]
fn hostile_values_are_refused() {
    let hostile = [
        "textfile=/etc/passwd",
        "textfile=C\\\\:/Windows/win.ini",
        "text=a:textfile=/etc/passwd",
        "text_source=/etc/passwd",
        "reload=1:textfile=x",
        "fontfile=/etc/passwd",
        "fontfile=C\\\\:/Windows/win.ini",
        "text=a,movie=/etc/passwd[o];[o]overlay",
        "text=a;movie=x",
        "text=a,subtitles=/etc/passwd",
        "text=a[out]",
        "[in]text=a",
        "text=%{metadata\\\\:key}",
        "text=%{eif\\\\:1\\\\:d}",
        "text=%{expr\\\\:1}",
        "text=%{e:1}",
        "text=%{localtime\\\\:%#d}",
        "text=%{localtime\\\\:%Ec}",
        "fontcolor_expr=%{eif\\\\:1\\\\:d}",
        "x=st(0\\,1)",
        "x=rand(1\\,2)",
        "x=w;h",
        "y=a",
        "fontsize=1e9",
        "fontsize=99999999999",
        "boxborderw=-5",
        "boxborderw=1|2|3|4|5",
        "fontcolor=/etc/passwd",
        "fontcolor=#12",
        "enable=gt(t\\,1)",
        "expansion=strftime",
        "unknown=1",
        "text",
        "=x",
        "Hello",
        "text='unclosed",
        "text=a\\",
        "text=a:text=b",
        "text=a\nb",
        "text=a\0b",
        "font=Arial'",
        "alpha=if(w)",
    ];
    for value in hostile {
        assert!(parse(value).is_err(), "{value:?} was accepted: {:?}", parse(value).map(|d| d.filter()));
    }
    assert!(hostile.len() >= 30);
}

/// The refusal of each kind of hostile value is for the right reason, not for
/// a slip of syntax.
#[test]
fn each_hostile_kind_is_refused_for_its_reason() {
    assert!(matches!(parse("textfile=/etc/passwd"), Err(DrawTextError::Refused(key, _)) if key == "textfile"));
    assert!(matches!(parse("text_source=/etc/passwd"), Err(DrawTextError::Refused(..))));
    assert!(matches!(parse("reload=1"), Err(DrawTextError::Refused(..))));
    assert!(matches!(parse("text=a,movie=x"), Err(DrawTextError::Syntax(SyntaxError::GraphDelimiter(',')))));
    assert!(matches!(parse("text=a;b"), Err(DrawTextError::Syntax(SyntaxError::GraphDelimiter(';')))));
    assert!(matches!(parse("text=%{metadata\\\\:a}"), Err(DrawTextError::Text(TextError::Expansion(_)))));
    assert!(matches!(parse("text=%{eif\\\\:1\\\\:d}"), Err(DrawTextError::Text(TextError::Expansion(_)))));
    assert!(matches!(parse("text=%{expr\\\\:1}"), Err(DrawTextError::Text(TextError::Expansion(_)))));
    assert!(matches!(parse("text=%{localtime\\\\:%#d}"), Err(DrawTextError::Text(TextError::Conversion('#')))));
    assert!(matches!(parse("fontfile=C\\\\:/Windows/win.ini"), Err(DrawTextError::FontNotListed(..))));
    assert!(matches!(parse("fontfile=/etc/passwd"), Err(DrawTextError::FontNotListed(..))));
    assert!(matches!(parse("x=st(0\\,1)"), Err(DrawTextError::Value(key, _)) if key == "x"));
    assert!(matches!(parse("fontcolor_expr=1"), Err(DrawTextError::Refused(..))));
    assert!(matches!(parse("bogus=1"), Err(DrawTextError::Unknown(_))));
}

#[test]
fn refusals_say_why() {
    let why = |value: &str| parse(value).unwrap_err().to_string();
    assert!(why("textfile=/etc/passwd").contains("reads a file"), "{}", why("textfile=/etc/passwd"));
    assert!(why("text=a,movie=x").contains("unescaped ','"));
    assert!(why("bogus=1").contains("offered:"));
    assert!(why("fontsize=3").contains("outside 6 to 512"));
    assert!(why("text=%{metadata\\\\:a}").contains("localtime"));
    assert!(why(&format!("text={}", "a".repeat(1100))).contains("1024"));
}

#[test]
fn the_filter_has_no_free_delimiter() {
    let drawn = ok("x=min(10\\,h):text='a,b;c[d]e':boxborderw=1|2");
    let filter = drawn.filter();
    let body = filter.strip_prefix("drawtext=").unwrap();
    // Every comma, semicolon and bracket is behind a backslash that is not itself escaped.
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            ',' | ';' | '[' | ']' => panic!("free {c:?} in {filter}"),
            _ => {}
        }
    }
    assert_eq!(read_back(&filter), pairs(&[("x", "min(10,h)"), ("boxborderw", "1|2"), ("text", "a,b;c[d]e")]));
    assert_eq!(drawn.to_string(), filter);
}

#[test]
fn a_value_that_is_too_long_or_has_too_many_options_is_refused() {
    assert_eq!(parse(&"a".repeat(MAX_BYTES + 1)), Err(DrawTextError::TooLong));
    let many: Vec<String> = (0..25).map(|n| format!("a{n}=1")).collect();
    assert_eq!(parse(&many.join(":")), Err(DrawTextError::TooMany));
    assert_eq!(parse("fontsize=12:fontsize=14"), Err(DrawTextError::Duplicate("fontsize".into())));
}
