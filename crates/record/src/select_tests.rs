#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use proptest::prelude::*;

use super::*;

fn plain() -> Option<RecordOverrides> {
    Some(RecordOverrides::default())
}

fn marked(seconds: u64) -> Option<RecordOverrides> {
    Some(RecordOverrides { segment: Some(Duration::from_secs(seconds)), ..RecordOverrides::default() })
}

fn picked(selector: &Selector, name: &str) -> Option<(By, Option<u64>)> {
    selector.pick(name).map(|(by, entry)| (by, entry.segment.map(|s| s.as_secs())))
}

#[test]
fn an_exact_name_wins_over_a_pattern_and_a_pattern_over_any() {
    let mut selector = Selector::default();
    selector.insert("*", marked(1)).unwrap();
    selector.insert("~^cam", marked(2)).unwrap();
    selector.insert("camera", marked(3)).unwrap();
    assert_eq!(picked(&selector, "camera"), Some((By::Name, Some(3))));
    assert_eq!(picked(&selector, "cam_1"), Some((By::Pattern, Some(2))));
    assert_eq!(picked(&selector, "door"), Some((By::Any, Some(1))));
}

#[test]
fn patterns_are_tried_in_the_byte_order_of_their_text_as_mediamtx_does() {
    let mut selector = Selector::default();
    // Given in the other order: `~^c` sorts before `~am`.
    selector.insert("~am", marked(2)).unwrap();
    selector.insert("~^c", marked(1)).unwrap();
    assert_eq!(picked(&selector, "cam"), Some((By::Pattern, Some(1))));
    assert_eq!(picked(&selector, "lamp"), Some((By::Pattern, Some(2))));
}

#[test]
fn a_pattern_matches_anywhere_unless_it_is_anchored() {
    let mut selector = Selector::default();
    selector.insert("~cam", plain()).unwrap();
    assert!(selector.pick("xcamx").is_some(), "unanchored, as MediaMTX's FindStringSubmatch");
    let mut anchored = Selector::default();
    anchored.insert(r"~^cam(\d+)$", plain()).unwrap();
    assert!(anchored.pick("cam12").is_some());
    assert!(anchored.pick("cam12_sub").is_none());
}

#[test]
fn what_mediamtx_writes_in_a_pattern_compiles() {
    for text in [r"^cam\d+$", r"^(?P<site>\w+)\.cam$", "(?i)door", r"^\pL+$", "^.*$", "_(sub|rec)$", "[[:digit:]]+"] {
        let mut selector = Selector::default();
        assert_eq!(selector.insert(&format!("~{text}"), plain()), Ok(()), "{text}");
    }
}

#[test]
fn a_stream_may_be_left_out_of_any() {
    let mut selector = Selector::default();
    selector.insert("*", plain()).unwrap();
    selector.insert("door", None).unwrap();
    selector.insert("~_sub$", None).unwrap();
    assert!(selector.pick("garden").is_some());
    assert!(selector.pick("door").is_none());
    assert!(selector.pick("garden_sub").is_none());
    assert_eq!(selector.named(), BTreeSet::new(), "an excluded name is not expected");
}

#[test]
fn what_is_no_entry_is_refused() {
    let mut selector = Selector::default();
    assert_eq!(selector.insert("a b", plain()), Err(SelectError::Name));
    assert_eq!(selector.insert("", plain()), Err(SelectError::Name));
    assert_eq!(selector.insert("a/b", plain()), Err(SelectError::Name));
    assert_eq!(selector.insert("~^cam((\\d+$", plain()), Err(SelectError::Pattern));
    assert_eq!(selector.insert("~(a)\\1", plain()), Err(SelectError::Pattern), "no back references");
    let long = format!("~{}", "a".repeat(MAX_PATTERN_BYTES + 1));
    assert_eq!(selector.insert(&long, plain()), Err(SelectError::PatternTooLong));
    // Small text, large program: stopped by the compiled size.
    assert_eq!(selector.insert("~a{1000}{1000}", plain()), Err(SelectError::Pattern));
    assert!(selector.is_empty());
}

#[test]
fn an_entry_cannot_be_given_twice_and_the_entries_are_bounded() {
    let mut selector = Selector::default();
    for entry in ["cam", "~cam", "*"] {
        selector.insert(entry, plain()).unwrap();
        assert_eq!(selector.insert(entry, plain()), Err(SelectError::Twice), "{entry}");
    }
    let mut patterns = Selector::default();
    for index in 0..MAX_PATTERNS {
        patterns.insert(&format!("~^p{index}$"), plain()).unwrap();
    }
    assert_eq!(patterns.insert("~one_more", plain()), Err(SelectError::TooMany));
    for index in patterns.len()..MAX_ENTRIES {
        patterns.insert(&format!("n{index}"), plain()).unwrap();
    }
    assert_eq!(patterns.insert("one_more", plain()), Err(SelectError::TooMany));
}

proptest! {
    /// Any text is an entry or is refused, and any name is answered; nothing
    /// panics, and a name that was inserted is found by itself.
    #[test]
    fn any_entry_and_any_name_are_answered(entries in prop::collection::vec("[~*]?.{0,40}", 0..8), name in ".{0,140}") {
        let mut selector = Selector::default();
        for entry in &entries {
            let taken = selector.insert(entry, plain()).is_ok();
            if taken && !entry.starts_with('~') && entry != "*" {
                prop_assert_eq!(selector.pick(entry).map(|(by, _)| by), Some(By::Name));
            }
        }
        let _ = selector.pick(&name);
        prop_assert!(selector.len() <= entries.len());
    }
}
