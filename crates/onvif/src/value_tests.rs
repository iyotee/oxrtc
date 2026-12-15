#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use crate::tree::tree;
use crate::xml::Limits;

fn node(xml: &str) -> Node {
    tree(xml.as_bytes(), Limits::DEFAULT, 1000).unwrap()
}

#[test]
fn numbers_are_read_the_way_cameras_write_them() {
    assert_eq!(parse_f64("30"), Some(30.0));
    assert_eq!(parse_f64(" 30.000000\n"), Some(30.0));
    assert_eq!(parse_f64("+5"), Some(5.0));
    assert_eq!(parse_f64("nan"), None);
    assert_eq!(parse_f64("inf"), None);
    assert_eq!(parse_u32("1920"), Some(1920));
    assert_eq!(parse_u32("1920.000000"), Some(1920));
    assert_eq!(parse_u32("-1"), None);
    assert_eq!(parse_u32("99999999999"), None);
    assert_eq!(parse_u32(""), None);
}

#[test]
fn booleans_accept_true_false_one_zero_in_any_case() {
    for (t, v) in [("true", true), ("TRUE", true), (" 1 ", true), ("false", false), ("False", false), ("0", false)] {
        assert_eq!(parse_bool(t), Some(v), "{t}");
    }
    assert_eq!(parse_bool("yes"), None);
    assert_eq!(bool_text(true), "true");
}

#[test]
fn numbers_are_written_back_without_a_fraction_when_whole() {
    assert_eq!(f64_text(30.0), "30");
    assert_eq!(f64_text(29.97), "29.97");
}

#[test]
fn a_uri_loses_its_indentation_and_a_double_escaped_ampersand() {
    assert_eq!(clean_uri("\n\t\trtsp://h/a?x=1&amp;y=2\n\t"), "rtsp://h/a?x=1&y=2");
    assert_eq!(clean_uri("rtsp://h/a b"), "rtsp://h/a b");
    assert_eq!(clean_uri("  rtsp://h/\r\n  "), "rtsp://h/");
}

#[test]
fn names_are_checked_before_they_are_written() {
    assert!(is_name("DeviceIO"));
    assert!(is_name("a-b.c_d"));
    assert!(!is_name(""));
    assert!(!is_name("1a"));
    assert!(!is_name("a b"));
    assert!(!is_name("a><b"));
}

#[test]
fn limited_says_when_it_cut() {
    assert_eq!(limited(0..3, 5), (vec![0, 1, 2], false));
    assert_eq!(limited(0..3, 3), (vec![0, 1, 2], false));
    assert_eq!(limited(0..4, 3), (vec![0, 1, 2], true));
}

#[test]
fn lookups_ignore_the_namespace_and_the_prefix() {
    let n =
        node(r#"<a xmlns:x="urn:x"><x:Name>n</x:Name><Num> 7 </Num><Flag>1</Flag><b><c>deep</c></b><R w="3"/></a>"#);
    assert_eq!(n.kid_text("Name"), Some("n"));
    assert_eq!(n.kid_u32("Num"), Some(7));
    assert_eq!(n.kid_bool("Flag"), Some(true));
    assert_eq!(n.path(&["b", "c"]).map(Node::text_of), Some("deep"));
    assert_eq!(n.kid("R").and_then(|r| r.attr_any("w")), Some("3"));
    assert_eq!(attr_or_kid_u32(n.kid("R").unwrap(), "w"), Some(3));
    assert_eq!(n.kid_text("Missing"), None);
}

#[test]
fn an_error_quotes_at_most_sixty_four_characters() {
    let Error::Invalid { value, .. } = Error::invalid("f", &"x".repeat(500)) else { panic!() };
    assert_eq!(value.len(), 64);
}
