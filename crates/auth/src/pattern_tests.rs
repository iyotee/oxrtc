use std::time::{Duration, Instant};

use proptest::prelude::*;

use super::*;

fn parse(text: &str) -> Pattern {
    Pattern::parse(text, &mut RegexBudget::new()).expect("a pattern")
}

fn refused(text: &str) -> PatternError {
    Pattern::parse(text, &mut RegexBudget::new()).expect_err("refused")
}

#[test]
fn nothing_is_any_stream_and_a_name_is_that_stream_only() {
    let any = parse("");
    assert!(any.matches("cam1") && any.matches("") && any.matches("a/b"));
    let exact = parse("cam1");
    assert!(exact.matches("cam1") && !exact.matches("cam10") && !exact.matches("xcam1") && !exact.matches("CAM1"));
    assert!(parse("a/b c").matches("a/b c"), "go2rtc's freedom: slash and space in a name");
}

#[test]
fn a_regular_expression_is_unanchored_like_mediamtxs() {
    let loose = parse("~cam");
    assert!(loose.matches("cam1") && loose.matches("xcamx") && !loose.matches("door"));
    let anchored = parse("~^cam[0-9]+$");
    assert!(anchored.matches("cam12") && !anchored.matches("xcam12") && !anchored.matches("cam12x"));
    assert!(parse("~").matches("anything"), "the empty expression matches everything, as in Go");
}

#[test]
fn a_glob_matches_with_stars_only() {
    let table: &[(&str, &str, bool)] = &[
        ("*", "", true),
        ("*", "anything/at/all", true),
        ("**", "x", true),
        ("cam*", "cam", true),
        ("cam*", "cam1", true),
        ("cam*", "xcam1", false),
        ("*cam", "mycam", true),
        ("*cam", "cam1", false),
        ("a*b", "ab", true),
        ("a*b", "a123b", true),
        ("a*b", "a", false),
        ("a*b", "b", false),
        ("a*b", "abx", false),
        ("ab*b", "ab", false),
        ("ab*b", "abb", true),
        ("a*b*", "a-b", true),
        ("a*b*", "a-bcd", true),
        ("a*b*", "ab", true),
        ("a*b*", "ba", false),
        ("*a*b*", "xaxbx", true),
        ("*a*b*", "xbxax", false),
        ("a**b", "ab", true),
        ("a**b", "axxb", true),
        ("cam*/main", "cam1/main", true),
        ("cam*/main", "cam1/sub", false),
        ("cam*/main", "cam/main", true),
        ("*/main", "cam1/main", true),
    ];
    for (glob, name, expected) in table {
        assert_eq!(parse(glob).matches(name), *expected, "{glob:?} against {name:?}");
    }
}

#[test]
fn the_text_of_a_pattern_is_checked_when_the_file_is_read() {
    assert_eq!(refused(&"a".repeat(257)), PatternError::TooLong);
    assert!(Pattern::parse(&"a".repeat(256), &mut RegexBudget::new()).is_ok());
    assert_eq!(refused("cam?"), PatternError::BadName);
    assert_eq!(refused("cam#1"), PatternError::BadName);
    assert_eq!(refused("/cam"), PatternError::BadName);
    assert_eq!(refused("a/../b"), PatternError::BadName);
    assert_eq!(refused("cam?*"), PatternError::BadGlob);
    assert_eq!(refused("../*"), PatternError::BadGlob);
    assert!(matches!(refused("~(unclosed"), PatternError::Regex(_)));
    assert!(matches!(refused("~a**"), PatternError::Regex(_)));
    assert!(matches!(refused("~(?=x)"), PatternError::Regex(_)), "no look-ahead, as in Go");
}

#[test]
fn a_refusal_never_quotes_the_pattern() {
    for text in ["~(secretword", "secretword?", "secretword?*"] {
        let message = refused(text).to_string();
        assert!(!message.contains("secretword"), "{message}");
    }
}

#[test]
fn the_configuration_compiles_at_most_1024_regular_expressions() {
    let mut budget = RegexBudget::new();
    for index in 0..MAX_REGEXES {
        Pattern::parse(&format!("~^cam{index}$"), &mut budget).expect("within the budget");
    }
    assert_eq!(budget.used(), MAX_REGEXES);
    assert_eq!(Pattern::parse("~x", &mut budget), Err(PatternError::TooManyRegexes));
    assert!(Pattern::parse("cam*", &mut budget).is_ok(), "a name or a glob costs none");
}

#[test]
fn a_refused_expression_costs_no_budget() {
    let mut budget = RegexBudget::new();
    assert!(Pattern::parse("~(", &mut budget).is_err());
    assert_eq!(budget.used(), 0);
}

#[test]
fn a_pattern_written_to_take_the_cpu_finishes_at_once() {
    // The shapes that make a backtracking engine take exponential time.
    let hostile = ["~^(a+)+$", "~(a|aa)+$", "~^(a*)*$", "~(x+x+)+y", "~^(([a-z])+.)+[A-Z]([a-z])+$"];
    let name = format!("{}!", "a".repeat(4000));
    for text in hostile {
        let pattern = parse(text);
        let started = Instant::now();
        let _ = pattern.matches(&name);
        assert!(started.elapsed() < Duration::from_secs(2), "{text} took {:?}", started.elapsed());
    }
    // A glob of many stars: still one pass over the name per piece.
    let glob = parse(&"a*".repeat(100));
    let started = Instant::now();
    let _ = glob.matches(&"a".repeat(200));
    assert!(started.elapsed() < Duration::from_secs(1));
}

proptest! {
    #[test]
    fn a_glob_agrees_with_a_regular_expression_made_from_it(glob in "[ab*]{1,12}", name in "[ab]{0,16}") {
        let expression = format!("^{}$", glob.replace('*', ".*"));
        let regex = regex::Regex::new(&expression).expect("a regex");
        prop_assert_eq!(parse(&glob).matches(&name), regex.is_match(&name), "{} / {}", glob, name);
    }

    #[test]
    fn no_text_makes_a_parse_or_a_match_panic(text in ".{0,300}", name in ".{0,64}") {
        if let Ok(pattern) = Pattern::parse(&text, &mut RegexBudget::new()) {
            let _ = pattern.matches(&name);
        }
    }
}
