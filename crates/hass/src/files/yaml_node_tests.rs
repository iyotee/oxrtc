#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::{Duration, Instant};

use super::*;

fn all(text: &str) -> Result<Node, ParseError> {
    parse(text.as_bytes(), &Budget::new(), Keep::All)
}

fn cameras(text: &str) -> Result<Node, ParseError> {
    parse(text.as_bytes(), &Budget::new(), Keep::Cameras)
}

fn scalar(text: &str) -> Node {
    Node::Scalar(Value::String(text.to_owned()))
}

#[test]
fn scalars_keep_their_types() {
    let node = all("a: 1\nb: 2.5\nc: true\nd: ~\ne: text\nf: '7'\ng:\n").unwrap();
    assert_eq!(node.get("a"), Some(&Node::Scalar(Value::from(1))));
    assert_eq!(node.get("b").and_then(Node::text).as_deref(), Some("2.5"));
    assert_eq!(node.get("c"), Some(&Node::Scalar(Value::Bool(true))));
    assert_eq!(node.get("d"), Some(&Node::Null));
    assert_eq!(node.get("e"), Some(&scalar("text")));
    assert_eq!(node.get("f"), Some(&scalar("7")));
    assert_eq!(node.get("g"), Some(&Node::Null));
    assert_eq!(node.get("a").and_then(Node::text).as_deref(), Some("1"));
    assert_eq!(node.get("c").and_then(Node::text).as_deref(), Some("true"));
    assert_eq!(node.get("d").and_then(Node::text), None);
}

#[test]
fn a_mapping_keeps_its_keys_in_file_order_and_a_repeated_one() {
    let Node::Map(items) = all("z: 1\na: 2\nz: 3\n").unwrap() else { panic!("not a map") };
    let keys: Vec<&str> = items.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["z", "a", "z"]);
}

#[test]
fn a_key_of_any_scalar_type_is_text() {
    let node = all("1: a\ntrue: b\n2.5: c\n~: d\n").unwrap();
    assert_eq!(node.get("1"), Some(&scalar("a")));
    assert_eq!(node.get("true"), Some(&scalar("b")));
    assert_eq!(node.get("2.5"), Some(&scalar("c")));
    assert_eq!(node.get("null"), Some(&scalar("d")));
}

#[test]
fn a_sequence_of_mappings_is_read() {
    let node = all("- platform: ffmpeg\n  name: Door\n- platform: generic\n").unwrap();
    let Node::Seq(items) = node else { panic!("not a sequence") };
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].get("name"), Some(&scalar("Door")));
}

#[test]
fn the_tags_of_home_assistant_are_kept_to_be_resolved_elsewhere() {
    let node = all("a: !secret front_pw\nb: !include cams.yaml\nc: !include_dir_merge_list cams/\n").unwrap();
    let tagged = |key: &str| match node.get(key) {
        Some(Node::Tag(tag, inner)) => Some((tag.clone(), inner.text())),
        _ => None,
    };
    assert_eq!(tagged("a"), Some(("secret".to_owned(), Some("front_pw".to_owned()))));
    assert_eq!(tagged("b"), Some(("include".to_owned(), Some("cams.yaml".to_owned()))));
    assert_eq!(tagged("c"), Some(("include_dir_merge_list".to_owned(), Some("cams/".to_owned()))));
}

#[test]
fn an_empty_file_is_a_null_document() {
    assert_eq!(all("").unwrap(), Node::Null);
    assert_eq!(all("# only a comment\n").unwrap(), Node::Null);
}

#[test]
fn the_root_keeps_only_the_camera_keys() {
    let text = "homeassistant:\n  packages: !include_dir_named packages\nlight:\n  - platform: x\ncamera:\n  - platform: ffmpeg\ncamera ffmpeg:\n  - platform: ffmpeg\ncameras:\n  - a\n";
    let Node::Map(items) = cameras(text).unwrap() else { panic!("not a map") };
    let keys: Vec<&str> = items.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["camera", "camera ffmpeg"]);
}

#[test]
fn what_is_skipped_at_the_root_is_still_checked_for_syntax_but_never_resolved() {
    // A tag under a skipped key is read and dropped: nothing is opened for it.
    let node = cameras("homeassistant:\n  packages: !include nowhere.yaml\ncamera: []\n").unwrap();
    assert_eq!(node.get("camera"), Some(&Node::Seq(Vec::new())));
    assert!(node.get("homeassistant").is_none());
}

#[test]
fn only_the_top_level_is_filtered() {
    let node = cameras("camera:\n  - platform: ffmpeg\n    light: 3\n").unwrap();
    let Some(Node::Seq(items)) = node.get("camera") else { panic!("no list") };
    assert_eq!(items[0].get("light").and_then(Node::text).as_deref(), Some("3"));
}

#[test]
fn a_merge_key_fills_in_what_the_mapping_does_not_say() {
    let text = "base: &b\n  input: rtsp://a/x\n  name: Base\ncam:\n  <<: *b\n  name: Own\n";
    let node = all(text).unwrap();
    let cam = node.get("cam").unwrap();
    assert_eq!(cam.get("name"), Some(&scalar("Own")));
    assert_eq!(cam.get("input"), Some(&scalar("rtsp://a/x")));
    let Node::Map(items) = cam else { panic!("not a map") };
    assert_eq!(items.iter().filter(|(k, _)| k == "name").count(), 1);
    assert!(items.iter().all(|(k, _)| k != "<<"));
}

#[test]
fn a_merge_key_of_a_list_takes_the_first_mapping_first() {
    let text = "a: &a {x: 1, y: 1}\nb: &b {y: 2, z: 2}\nc:\n  <<: [*a, *b]\n";
    let node = all(text).unwrap();
    let c = node.get("c").unwrap();
    assert_eq!(c.get("x").and_then(Node::text).as_deref(), Some("1"));
    assert_eq!(c.get("y").and_then(Node::text).as_deref(), Some("1"));
    assert_eq!(c.get("z").and_then(Node::text).as_deref(), Some("2"));
}

#[test]
fn two_documents_are_refused() {
    assert!(matches!(all("a: 1\n---\nb: 2\n"), Err(ParseError::Syntax { .. })));
}

#[test]
fn a_syntax_error_says_where_and_nothing_of_the_text() {
    let Err(error) = all("password: hunter2\nbad: [unclosed\n") else { panic!("read") };
    let ParseError::Syntax { line, .. } = error else { panic!("{error:?}") };
    assert!(line > 0);
    assert!(!error.to_string().contains("hunter2"));
    assert!(!format!("{error:?}").contains("hunter2"));
}

#[test]
fn the_debug_of_a_node_never_holds_a_scalar() {
    let node = all("password: hunter2\nlist: [hunter2]\ntag: !secret hunter2\n").unwrap();
    assert!(!format!("{node:?}").contains("hunter2"));
}

#[test]
fn a_document_nested_too_deep_is_refused_not_a_stack_overflow() {
    let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
    assert!(all(&deep(MAX_DEPTH - 2)).is_ok());
    assert!(all(&deep(MAX_DEPTH + 10)).is_err());
    assert!(all(&deep(5000)).is_err());
}

#[test]
fn a_billion_laughs_document_is_refused_early() {
    let mut text = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x]\n");
    for level in 1..10 {
        let refs = vec![format!("*a{}", level - 1); 9].join(", ");
        text.push_str(&format!("a{level}: &a{level} [{refs}]\n"));
    }
    let started = Instant::now();
    let budget = Budget::new();
    let result = parse(text.as_bytes(), &budget, Keep::All);
    assert!(result.is_err(), "9^10 scalars were built");
    assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());
}

#[test]
fn an_alias_that_expands_text_is_charged_for_the_text() {
    // 40 copies of a 1 MiB string by alias is 40 MiB: past the 16 MiB budget
    // with only 40 alias jumps, which the YAML reader alone does not count.
    let big = "x".repeat(1024 * 1024);
    let refs = vec!["*s"; 40].join(", ");
    let text = format!("s: &s \"{big}\"\nlist: [{refs}]\n");
    let started = Instant::now();
    assert_eq!(all(&text), Err(ParseError::Budget));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_budget_counts_nodes_and_text_over_every_document_of_a_read() {
    let budget = Budget::new();
    assert!(budget.charge(MAX_NODES - 1, 0));
    assert!(budget.charge(1, 0));
    assert!(!budget.charge(1, 0), "the next node is past the line");
    let budget = Budget::new();
    assert!(budget.charge(0, MAX_TEXT_BYTES));
    assert!(!budget.charge(0, 1));
    // One budget shared by two documents: the second runs out of what the first spent.
    let budget = Budget::new();
    assert!(budget.charge(MAX_NODES - 3, 0));
    assert_eq!(parse(b"[1, 2, 3, 4, 5]", &budget, Keep::All), Err(ParseError::Budget));
}

#[test]
fn a_long_flat_list_within_the_budget_is_read() {
    let text: String = (0..10_000).map(|n| format!("- {n}\n")).collect();
    let Node::Seq(items) = all(&text).unwrap() else { panic!("not a list") };
    assert_eq!(items.len(), 10_000);
}

#[test]
fn invalid_utf8_is_refused_not_a_panic() {
    assert!(parse(&[0xFF, 0xFE, 0x00, 0x80, b':'], &Budget::new(), Keep::All).is_err());
}

mod property {
    use proptest::prelude::*;

    use super::super::{Budget, Keep, parse};

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn any_bytes_are_read_or_refused_and_never_past_the_budget(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let budget = Budget::new();
            let _ = parse(&bytes, &budget, Keep::Cameras);
            let _ = parse(&bytes, &budget, Keep::All);
        }

        #[test]
        fn text_that_looks_like_yaml_is_read_or_refused(text in "[a-z0-9:\\-\\[\\]{}&*!,<> \\n#'\"]{0,200}") {
            let _ = parse(text.as_bytes(), &Budget::new(), Keep::All);
        }
    }
}
