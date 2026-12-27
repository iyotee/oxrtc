#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

#[test]
fn a_glob_takes_star_and_question_mark() {
    assert!(glob_matches("cam*", "cam1"));
    assert!(glob_matches("cam*", "cam"));
    assert!(glob_matches("*door*", "front_door_2"));
    assert!(glob_matches("cam?", "cam1"));
    assert!(!glob_matches("cam?", "cam"));
    assert!(!glob_matches("cam?", "cam12"));
    assert!(glob_matches("a*b*c", "aXXbYYc"));
    assert!(!glob_matches("a*b*c", "aXXbYY"));
    assert!(glob_matches("", ""));
    assert!(!glob_matches("", "x"));
    assert!(glob_matches("**", "anything"));
}

#[test]
fn a_hostile_glob_costs_a_bounded_time() {
    let pattern = "a*".repeat(120) + "b";
    let name = "a".repeat(2000);
    assert!(!glob_matches(&pattern, &name));
}

#[test]
fn an_empty_selector_names_every_stream() {
    let selector = StreamSelector::any();
    assert!(selector.is_any() && selector.is_empty());
    assert_eq!(selector.select("whatever"), Some(vec![]));
}

#[test]
fn exact_star_glob_and_regex_entries_each_name_their_streams() {
    let selector = StreamSelector::parse(&["door", "gar*", r"~^cam(\d+)_(\w+)$"]).unwrap();
    assert_eq!(selector.len(), 3);
    assert_eq!(selector.regex_count(), 1);
    assert!(selector.matches("door") && !selector.matches("doors"));
    assert!(selector.matches("garage") && selector.matches("gar"));
    assert_eq!(selector.select("cam12_front"), Some(vec!["12".to_owned(), "front".to_owned()]));
    assert_eq!(selector.select("door"), Some(vec![]));
    assert!(!selector.matches("kitchen"));
    assert!(StreamSelector::parse(&["*"]).unwrap().is_any());
}

#[test]
fn a_regex_is_unanchored_like_mediamtxs() {
    let selector = StreamSelector::parse(&["~cam"]).unwrap();
    assert!(selector.matches("xcamx"));
}

#[test]
fn the_first_entry_that_names_the_stream_gives_the_groups() {
    let selector = StreamSelector::parse(&[r"~^(a)", r"~^(.)"]).unwrap();
    assert_eq!(selector.select("abc"), Some(vec!["a".to_owned()]));
    assert_eq!(selector.select("xyz"), Some(vec!["x".to_owned()]));
}

#[test]
fn a_regex_over_256_bytes_or_the_engine_refuses_is_refused() {
    let long = format!("~{}", "a".repeat(MAX_PATTERN_BYTES + 1));
    assert_eq!(StreamSelector::parse(&[long]), Err(SelectError::PatternTooLong));
    let exact = format!("~{}", "a".repeat(MAX_PATTERN_BYTES));
    assert!(StreamSelector::parse(&[exact]).is_ok());
    assert_eq!(StreamSelector::parse(&["~(unclosed"]), Err(SelectError::Pattern));
    assert_eq!(StreamSelector::parse(&["~(?=ahead)x"]), Err(SelectError::Pattern));
    // Over 1 MiB compiled.
    assert_eq!(StreamSelector::parse(&["~((((a{100}){100}){100}){100})"]), Err(SelectError::Pattern));
}

#[test]
fn more_than_64_entries_are_refused() {
    let names: Vec<String> = (0..=MAX_ENTRIES).map(|n| format!("cam{n}")).collect();
    assert_eq!(StreamSelector::parse(&names), Err(SelectError::TooMany));
    assert!(StreamSelector::parse(&names[..MAX_ENTRIES]).is_ok());
}

#[test]
fn an_entry_that_is_not_a_name_is_refused_without_quoting_it() {
    for bad in ["", "a?b#c", "x://y", "a\nb", "/lead"] {
        let error = StreamSelector::parse(&[bad]).unwrap_err();
        assert!(!error.to_string().contains(bad) || bad.is_empty(), "{error}");
    }
    assert_eq!(StreamSelector::parse(&[""]), Err(SelectError::Empty));
    assert_eq!(StreamSelector::parse(&["a\nb"]), Err(SelectError::Name));
    let long = "a".repeat(MAX_GLOB_BYTES + 1);
    assert_eq!(StreamSelector::parse(&[long]), Err(SelectError::GlobTooLong));
}

#[test]
fn events_are_named_by_catalogue_name_or_glob() {
    let selector = EventSelector::parse(&["reader.*", "record.segment.completed"]).unwrap();
    assert!(selector.matches_name("reader.started") && selector.matches_name("reader.stopped"));
    assert!(selector.matches_name("record.segment.completed"));
    assert!(!selector.matches_name("record.segment.created"));
    assert!(!selector.is_default());
    assert!(EventSelector::parse(&["*"]).unwrap().matches_name("server.keepalive"));
    assert!(EventSelector::parse(&["stream.*"]).unwrap().matches_name("stream.demand"));
}

#[test]
fn the_default_set_leaves_out_the_two_periodic_events() {
    let selector = EventSelector::default_set();
    assert!(selector.is_default());
    for kind in EventKind::ALL {
        if *kind == EventKind::External {
            continue;
        }
        let expected = !matches!(kind, EventKind::ServerKeepalive | EventKind::StreamUnwatched);
        assert_eq!(selector.matches_name(kind.name()), expected, "{}", kind.name());
    }
    assert!(selector.matches_name("external.door"));
    assert!(!selector.matches_name("nonsense.event"));
}

#[test]
fn external_events_are_selected_by_their_wire_name() {
    assert!(EventSelector::parse(&["external.*"]).unwrap().matches_name("external.door"));
    assert!(EventSelector::parse(&["external.door"]).unwrap().matches_name("external.door"));
    assert!(!EventSelector::parse(&["external.door"]).unwrap().matches_name("external.window"));
    assert!(EventSelector::parse(&["ex*"]).is_ok());
}

#[test]
fn an_event_entry_that_matches_nothing_is_a_typo_and_is_refused() {
    for typo in ["reader.start", "streams.*", "reader", "external.UPPER", "external.", "x.y"] {
        assert_eq!(EventSelector::parse(&[typo]), Err(SelectError::NoEvent), "{typo}");
    }
    assert_eq!(EventSelector::parse::<&str>(&[]), Err(SelectError::Empty));
    assert_eq!(EventSelector::parse(&[""]), Err(SelectError::Empty));
}

#[test]
fn every_catalogue_name_is_selected_by_itself() {
    for kind in EventKind::ALL {
        if *kind == EventKind::External {
            continue;
        }
        let selector = EventSelector::parse(&[kind.name()]).unwrap();
        assert!(selector.matches_name(kind.name()), "{}", kind.name());
    }
}

proptest! {
    #[test]
    fn no_input_makes_a_selector_panic(entry in "\\PC{0,300}", name in "\\PC{0,300}") {
        if let Ok(selector) = StreamSelector::parse(&[entry.as_str()]) {
            let _ = selector.select(&name);
        }
        if let Ok(selector) = EventSelector::parse(&[entry.as_str()]) {
            let _ = selector.matches_name(&name);
        }
        let _ = glob_matches(&entry, &name);
    }

    #[test]
    fn an_exact_name_matches_itself_and_nothing_longer(name in "[a-z0-9][a-z0-9_.-]{0,39}") {
        let selector = StreamSelector::parse(&[name.as_str()]).unwrap();
        prop_assert!(selector.matches(&name));
        let longer = format!("{name}x");
        prop_assert!(!selector.matches(&longer));
    }
}
