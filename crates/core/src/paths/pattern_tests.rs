use super::*;

fn parse(key: &str) -> PathPattern {
    PathPattern::parse(key).unwrap()
}

#[test]
fn a_pattern_is_unanchored_like_findstringsubmatch() {
    assert!(parse("~cam").is_match("xcamx"));
    assert!(!parse("~^cam$").is_match("xcamx"));
    assert_eq!(parse("~^cam(\\d+)$").captures("cam12"), Some(vec!["12".to_owned()]));
    assert_eq!(parse("~^cam(\\d+)$").captures("cam"), None);
}

#[test]
fn groups_are_numbered_by_their_opening_parenthesis_and_a_group_that_took_no_part_is_empty() {
    let pattern = parse("~^((a)|(b))(c)?$");
    assert_eq!(pattern.groups(), 4);
    assert_eq!(pattern.captures("a"), Some(vec!["a".into(), "a".into(), String::new(), String::new()]));
    assert_eq!(pattern.captures("bc"), Some(vec!["b".into(), String::new(), "b".into(), "c".into()]));
    // A non-capturing group is no group.
    assert_eq!(parse("~^(?:a)(b)$").groups(), 1);
    assert_eq!(parse("~^(?P<site>[a-z]+)/(?P<cam>\\d+)$").captures("ab/12"), Some(vec!["ab".into(), "12".into()]));
}

#[test]
fn the_first_match_is_leftmost_first() {
    // Go's and Rust's alternation take the first alternative that matches.
    assert_eq!(parse("~(a|ab)(c|bcd)").captures("abcd"), Some(vec!["a".into(), "bcd".into()]));
    assert_eq!(parse("~a+?").captures("aaa"), Some(vec![]));
}

#[test]
fn the_bounds_of_a_pattern() {
    assert!(PathPattern::compile(&"a".repeat(MAX_PATTERN_BYTES)).is_ok());
    assert_eq!(PathPattern::compile(&"a".repeat(MAX_PATTERN_BYTES + 1)).unwrap_err(), PatternError::TooLong);
    assert!(PathPattern::compile(&"(a)".repeat(MAX_GROUPS)).is_ok());
    assert_eq!(PathPattern::compile(&"(a)".repeat(MAX_GROUPS + 1)).unwrap_err(), PatternError::TooManyGroups);
    // Non-capturing groups are not counted.
    assert!(PathPattern::compile(&"(?:a)".repeat(100)).is_ok());
    let deep = |n: usize| format!("{}a{}", "(?:".repeat(n), ")".repeat(n));
    assert!(PathPattern::compile(&deep(250)).is_ok());
    assert_eq!(PathPattern::compile(&deep(251)).unwrap_err(), PatternError::Invalid);
    assert_eq!(PathPattern::parse("cam").unwrap_err(), PatternError::NotAPattern);
}

#[test]
fn go_s_repetition_rules() {
    for ok in
        ["a{1000}", "a{0,1000}", "a{1000,}", "(?:a{500}){2}", "((a{10}){10}){10}", "a{0}", "(a{1000}){0}", "(a*){1000}"]
    {
        assert!(PathPattern::compile(ok).is_ok(), "{ok}");
    }
    for bad in
        ["a{1001}", "a{1001,}", "a{0,1001}", "(a{501}){2}", "(a{1000}){1000}", "((a{10}){10}){11}", "(?:a{2}){501}"]
    {
        assert_eq!(PathPattern::compile(bad).unwrap_err(), PatternError::Repeat, "{bad}");
    }
    for bad in ["a**", "a++", "a+*", "a?*", "a{2}{3}", "a{1}*"] {
        assert_eq!(PathPattern::compile(bad).unwrap_err(), PatternError::NestedRepeat, "{bad}");
    }
    // A lazy operator and a group between two operators are fine.
    for ok in ["a*?", "a+?", "a??", "(a*)*", "(?:a+)?", "a{2,3}?"] {
        assert!(PathPattern::compile(ok).is_ok(), "{ok}");
    }
}

#[test]
fn what_go_does_not_have_is_refused() {
    for bad in ["(?=a)", "(?!a)", "(?<=a)", "(?<!a)", "(a)\\1", "(?>a)", "\\Z", "\\G"] {
        assert_eq!(PathPattern::compile(bad).unwrap_err(), PatternError::Invalid, "{bad}");
    }
}

#[test]
fn a_catastrophic_pattern_is_linear_in_the_name() {
    // `(a+)+$` takes exponential time in a backtracking engine.
    let name = format!("{}b", "a".repeat(100_000));
    for pattern in ["~(a+)+$", "~^(a|aa)+$", "~(a*)*b$", "~^(a?){30}a{30}$"] {
        let start = std::time::Instant::now();
        let _ = parse(pattern).captures(&name);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{pattern}");
    }
}

#[test]
fn a_compiled_pattern_stays_within_its_memory_bound() {
    // Valid in Go, but a Unicode class repeated that many times is over 1 MiB
    // here: refused, never allocated.
    let error = PathPattern::compile("\\pL{1000}").unwrap_err();
    assert_eq!(error, PatternError::TooBig);
}

#[test]
fn an_error_never_holds_the_pattern() {
    for bad in ["(secret", "secret{1001}", "(?=secret)", "(secret)**"] {
        let shown = PathPattern::compile(bad).unwrap_err().to_string();
        assert!(!shown.contains("secret"), "{shown}");
    }
}

#[test]
fn the_three_aliases_are_one_key() {
    for alias in ["all", "all_others", "~^.*$"] {
        assert_eq!(PathKey::parse(alias).unwrap(), PathKey::AllOthers, "{alias}");
    }
    assert_eq!(PathKey::parse("cam").unwrap(), PathKey::Exact("cam".to_owned()));
    assert!(matches!(PathKey::parse("~^cam$").unwrap(), PathKey::Pattern(_)));
    // Close to the alias, not the alias.
    assert!(matches!(PathKey::parse("~^.+$").unwrap(), PathKey::Pattern(_)));
    assert_eq!(PathKey::parse("~(").unwrap_err(), PatternError::Invalid);
}

#[test]
fn keys_are_tried_in_byte_order_and_the_alias_last() {
    let mut keys: Vec<PathKey> = ["~^cam", "~^cab", "all_others", "~^live/(.+)$", "~Z", "~^a", "~^.+$"]
        .iter()
        .map(|k| PathKey::parse(k).unwrap())
        .collect();
    keys.sort_by(PathKey::order);
    let order: Vec<String> = keys.iter().map(PathKey::text).collect();
    assert_eq!(order, ["~Z", "~^.+$", "~^a", "~^cab", "~^cam", "~^live/(.+)$", "all_others"]);
}

#[test]
fn perl_classes_are_ascii_as_in_go() {
    // `\d` is `[0-9]` in Go: an Arabic-Indic digit is not one.
    assert!(!parse("~^\\d$").is_match("\u{663}"));
    assert!(parse("~^\\d$").is_match("7"));
    assert!(parse("~^\\D$").is_match("\u{663}"));
    assert!(!parse("~^\\w$").is_match("é"));
    assert!(parse("~^\\W$").is_match("é"));
    assert!(!parse("~^\\s$").is_match("\u{a0}"));
    assert!(parse("~^\\s$").is_match("\t"));
    assert!(!parse("~^\\s$").is_match("\u{b}"), "Go's \\s has no vertical tab");
    assert!(parse("~^[\\d.]+$").is_match("12.5"));
    assert!(!parse("~^[\\d.]+$").is_match("\u{663}"));
    assert!(parse("~^[^\\d]$").is_match("a") && !parse("~^[^\\d]$").is_match("4"));
    assert!(parse("~^[\\d-z]+$").is_match("1-z"));
    // The word boundary too.
    assert!(parse("~\\bé").is_match("aé"), "é is no word character: a boundary lies before it");
    assert!(parse("~a\\b").is_match("a b"));
}

#[test]
fn quoted_text_and_stray_braces_are_literals_as_in_go() {
    assert!(parse("~^\\Qa.b+c\\E$").is_match("a.b+c"));
    assert!(!parse("~^\\Qa.b\\E$").is_match("axb"));
    assert!(parse("~^\\Qa.b").is_match("a.b"), "an unterminated \\Q runs to the end");
    assert!(parse("~^a{,5}$").is_match("a{,5}"));
    assert!(parse("~^a{$").is_match("a{"));
    assert!(parse("~^a{x}$").is_match("a{x}"));
    assert!(parse("~^a{2}$").is_match("aa"));
    assert!(parse("~^a{2,}$").is_match("aaaa"));
    assert!(parse("~^\\x{41}$").is_match("A"));
    assert!(parse("~^\\p{Greek}+$").is_match("αβγ"));
    assert!(parse("~^\\p{^Greek}+$").is_match("abc") && !parse("~^\\p{^Greek}$").is_match("α"));
    assert!(parse("~^\\<$").is_match("<"));
}

#[test]
fn a_bracket_in_a_class_is_a_letter_and_the_class_operators_of_rust_are_not_operators() {
    assert!(parse("~^[[a]+$").is_match("[a["));
    assert!(parse("~^[a&&b]+$").is_match("a&b"));
    assert!(parse("~^[a~~b]+$").is_match("a~b"));
    assert!(parse("~^[]a]+$").is_match("]a"));
    assert!(parse("~^[[:alpha:]_]+$").is_match("ab_"));
    assert!(parse("~^[+--]+$").is_match("+,-"));
}

#[test]
fn named_groups_are_numbered_like_the_others() {
    let pattern = parse("~^(?P<site>[a-z]+)/(?<cam>\\d+)/(x)$");
    assert_eq!(pattern.groups(), 3);
    assert_eq!(pattern.captures("ab/12/x"), Some(vec!["ab".into(), "12".into(), "x".into()]));
    // Go takes a repeated name and a name that starts with a digit.
    assert_eq!(parse("~^(?P<n>a)(?P<n>b)$").captures("ab"), Some(vec!["a".into(), "b".into()]));
    assert!(PathPattern::compile("(?P<a b>x)").is_err() && PathPattern::compile("(?P<>x)").is_err());
    // A look-behind is not a name.
    assert!(PathPattern::compile("(?<=a)b").is_err());
}

#[test]
fn octal_flags_and_escapes_follow_go() {
    assert!(parse("~^\\101$").is_match("A") && parse("~^\\0$").is_match("\0"));
    for bad in ["\\1", "\\7", "\\8", "(?u)a", "(?x)a b", "\\u0041", "\\U00000041", "[[:foo:]]", "[\\Q-\\E]"] {
        assert!(PathPattern::compile(bad).is_err(), "{bad}");
    }
    for ok in ["(?i)a", "(?s).", "(?m)^a$", "(?U)a+", "(?i-s)a", "(?is:a)"] {
        assert!(PathPattern::compile(ok).is_ok(), "{ok}");
    }
}

#[test]
fn the_pattern_is_kept_as_written() {
    let pattern = parse("~^\\d{3}/(?P<x>\\w+)$");
    assert_eq!(pattern.as_str(), "^\\d{3}/(?P<x>\\w+)$");
    assert_eq!(pattern, parse("~^\\d{3}/(?P<x>\\w+)$"));
    assert_ne!(pattern, parse("~^\\d{3}/(\\w+)$"));
}
