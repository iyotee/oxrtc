use super::*;
use crate::paths::{Family, FamilyValue, MAX_PATTERN_BYTES, MAX_STREAM_NAME_LEN, Secret, Slot, TemplateError};

fn partial(source: &str) -> PathPartial {
    PathPartial { source: Some(Secret::new(source)), ..PathPartial::default() }
}

fn on_demand(source: &str) -> PathPartial {
    PathPartial { on_demand: Some(true), ..partial(source) }
}

fn table(entries: &[(&str, PathPartial)]) -> PathTable {
    let entries: Vec<(String, PathPartial)> = entries.iter().map(|(k, p)| ((*k).to_owned(), p.clone())).collect();
    PathTable::build(&PathDefaults::default(), &entries).unwrap()
}

fn refused(entries: &[(&str, PathPartial)]) -> TableError {
    let entries: Vec<(String, PathPartial)> = entries.iter().map(|(k, p)| ((*k).to_owned(), p.clone())).collect();
    PathTable::build(&PathDefaults::default(), &entries).unwrap_err()
}

fn key_of(table: &PathTable, name: &str) -> String {
    table.find(name).map(|found| found.entry().text().to_owned()).unwrap_or_else(|_| "-".to_owned())
}

#[test]
fn an_exact_name_wins_over_every_pattern() {
    let t = table(&[
        ("~^cam", on_demand("rtsp://a/$MTX_PATH")),
        ("cam1", PathPartial::default()),
        ("all_others", on_demand("rtsp://b/$MTX_PATH")),
    ]);
    assert_eq!(key_of(&t, "cam1"), "cam1");
    assert_eq!(t.find("cam1").unwrap().via(), Via::Exact);
    assert_eq!(key_of(&t, "cam2"), "~^cam");
    assert_eq!(key_of(&t, "other"), "all_others");
}

#[test]
fn patterns_are_tried_in_the_byte_order_of_their_text_and_the_first_match_wins() {
    let entry = || on_demand("rtsp://h/x");
    // Given in the opposite order on purpose.
    let t = table(&[("~cam", entry()), ("~^cam.*$", entry()), ("~^cam(\\d+)$", entry())]);
    let order: Vec<_> = t.entries().map(|e| e.text().to_owned()).collect();
    assert_eq!(order.len(), 3);
    assert_eq!(key_of(&t, "cam12"), "~^cam(\\d+)$");
    assert_eq!(key_of(&t, "camera"), "~^cam.*$");
    // Unanchored, as `FindStringSubmatch`: `~cam` matches inside a name.
    assert_eq!(key_of(&t, "xcamx"), "~cam");
    assert_eq!(key_of(&t, "nothing"), "-");
    assert!(matches!(t.find("nothing"), Err(NotConfigured)));
}

#[test]
fn the_alias_is_last_whatever_its_spelling() {
    for alias in ["all", "all_others", "~^.*$"] {
        let t = table(&[(alias, on_demand("rtsp://h/$MTX_PATH")), ("~^a", on_demand("rtsp://h/a"))]);
        assert_eq!(key_of(&t, "abc"), "~^a", "{alias}");
        assert_eq!(key_of(&t, "zzz"), "all_others", "{alias}");
        assert_eq!(t.find("zzz").unwrap().via(), Via::AllOthers);
        assert!(t.entry(alias).is_some() && t.entry("all_others").is_some());
    }
    let error = refused(&[("all", PathPartial::default()), ("~^.*$", PathPartial::default())]);
    assert_eq!(error, TableError::Aliases);
    assert_eq!(error.to_string(), "all_others, all and '~^.*$' are aliases");
    assert_eq!(
        refused(&[("all", PathPartial::default()), ("all_others", PathPartial::default())]),
        TableError::Aliases
    );
}

#[test]
fn captures_are_the_groups_of_the_matching_key() {
    let t = table(&[("~^(\\w+)/(\\d+)$", on_demand("rtsp://h/$G1/ch$G2"))]);
    let found = t.find("lobby/3").unwrap();
    assert_eq!(found.captures(), ["lobby", "3"]);
    assert_eq!(found.via(), Via::Pattern);
    assert!(t.find("lobby").is_err());
    let none = table(&[("a", PathPartial::default())]);
    assert!(none.find("a").unwrap().captures().is_empty());
}

#[test]
fn a_name_a_client_could_not_have_chosen_never_reaches_a_pattern() {
    let t = table(&[
        ("all_others", on_demand("rtsp://h/x")),
        ("a b", PathPartial::default()),
        ("x:y", PathPartial::default()),
    ]);
    // An operator's name keeps go2rtc's freedom and is found as written.
    assert_eq!(key_of(&t, "a b"), "a b");
    assert_eq!(key_of(&t, "x:y"), "x:y");
    for name in ["a c", "ü", "a?b", "a#b", "a\\b", "/a", "a/", "a/../b", "", "a://b", "_publish/x"] {
        assert_eq!(key_of(&t, name), "-", "{name:?}");
    }
    let long = "a".repeat(257);
    assert!(t.find(&long).is_err());
    assert_eq!(key_of(&t, &"a".repeat(256)), "all_others");
}

#[test]
fn a_pattern_with_a_static_source_must_be_on_demand_in_mediamtxs_words() {
    for key in ["~^cam(\\d+)$", "all_others", "all", "~^.*$"] {
        let error = refused(&[(key, partial("rtsp://h/x"))]);
        assert!(matches!(&error, TableError::Entry { error: EntryError::PatternNeedsOnDemand, .. }), "{key}: {error}");
        assert!(error.to_string().ends_with(
            "a path with a regular expression (or path 'all_others') and a static source must have 'sourceOnDemand' set to true"
        ));
        let off = PathPartial { on_demand: Some(false), ..partial("rtsp://h/x") };
        assert!(matches!(refused(&[(key, off)]), TableError::Entry { error: EntryError::PatternNeedsOnDemand, .. }));
    }
    // A pattern that waits for a publisher or redirects needs no on-demand.
    let t = table(&[("~^live/(.+)$", PathPartial::default()), ("all_others", PathPartial::default())]);
    assert_eq!(t.len(), 2);
    // A plain name may be held.
    assert!(PathTable::build(&PathDefaults::default(), &[("cam1".to_owned(), partial("rtsp://h/x"))]).is_ok());
}

#[test]
fn always_available_and_run_on_init_are_refused_on_a_pattern() {
    let flag = |key: &str, family: Family, value: FamilyValue| {
        let mut p = PathPartial::default();
        p.slots.insert(key.to_owned(), Slot::new(family, value));
        p
    };
    for key in ["~^a", "all_others"] {
        let error = refused(&[(key, flag("alwaysAvailable", Family::AlwaysAvailable, FamilyValue::Bool(true)))]);
        assert!(
            error.to_string().ends_with(
                "'alwaysAvailable' cannot be used in a path with a regular expression (or path 'all_others')"
            ),
            "{error}"
        );
        let error = refused(&[(key, flag("runOnInit", Family::Hooks, FamilyValue::Text("echo".to_owned())))]);
        assert!(error.to_string().ends_with("a path with a regular expression (or path 'all_others') does not support option 'runOnInit'; use another path"), "{error}");
        // Unset values are fine.
        let _ = table(&[(key, flag("alwaysAvailable", Family::AlwaysAvailable, FamilyValue::Bool(false)))]);
        let _ = table(&[(key, flag("runOnInit", Family::Hooks, FamilyValue::Text(String::new())))]);
    }
    let _ = table(&[("cam", flag("alwaysAvailable", Family::AlwaysAvailable, FamilyValue::Bool(true)))]);
    let _ = table(&[("cam", flag("runOnInit", Family::Hooks, FamilyValue::Text("echo".to_owned())))]);
}

#[test]
fn a_bad_key_is_refused_with_the_reason_and_the_key() {
    let name = refused(&[("a\\b", PathPartial::default())]);
    assert!(matches!(&name, TableError::Entry { error: EntryError::Name(NameError::Forbidden), .. }));
    assert!(matches!(
        refused(&[("/a", PathPartial::default())]),
        TableError::Entry { error: EntryError::Name(NameError::EdgeSlash), .. }
    ));
    assert!(matches!(
        refused(&[("", PathPartial::default())]),
        TableError::Entry { error: EntryError::Name(NameError::Empty), .. }
    ));
    let regex = refused(&[("~^cam((\\d+$", on_demand("rtsp://h/x"))]);
    assert!(matches!(&regex, TableError::Entry { error: EntryError::Pattern(_), .. }));
    assert!(regex.to_string().starts_with("invalid path '~^cam((\\d+$': invalid regular expression"));
    for lookahead in ["~^a(?=b)", "~a\\Z", "~x{1001}", "~a{2,1}"] {
        assert!(
            matches!(
                refused(&[(lookahead, PathPartial::default())]),
                TableError::Entry { error: EntryError::Pattern(_), .. }
            ),
            "{lookahead}"
        );
    }
    assert!(matches!(
        refused(&[("a", PathPartial::default()), ("a", PathPartial::default())]),
        TableError::Duplicate { .. }
    ));
    assert!(matches!(
        refused(&[("~^a", PathPartial::default()), ("~^a", PathPartial::default())]),
        TableError::Duplicate { .. }
    ));
}

#[test]
fn a_group_the_key_does_not_have_is_refused_but_a_longer_number_is_group_one_and_a_digit() {
    let cases = [
        ("~^cam(\\d+)$", "rtsp://h/$G2", true),
        ("~^cam(\\d+)$", "rtsp://h/$G1", false),
        ("~^cam(\\d+)$", "rtsp://h/$G12", false),
        ("~^cam$", "rtsp://h/$G1", true),
        ("cam", "rtsp://h/$G1", true),
        ("cam", "rtsp://h/$MTX_PATH", false),
        ("~^(a)(b)(c)$", "rtsp://h/$G9", true),
    ];
    for (key, source, bad) in cases {
        let entry = if key.starts_with('~') { on_demand(source) } else { partial(source) };
        let result = PathTable::build(&PathDefaults::default(), &[(key.to_owned(), entry)]);
        assert_eq!(result.is_err(), bad, "{key} {source}: {result:?}");
        if bad {
            assert!(matches!(result, Err(TableError::Entry { error: EntryError::GroupBeyondPattern { .. }, .. })));
        }
    }
}

#[test]
fn a_bad_conf_is_refused_with_its_own_words() {
    let both = PathPartial { sources: Some(vec![Secret::new("rtsp://a/1")]), ..partial("rtsp://b/1") };
    let error = refused(&[("cam", both)]);
    assert_eq!(error.to_string(), "invalid path 'cam': 'source' and 'sources' cannot be used together");
    let host = refused(&[("~^c(.+)$", on_demand("rtsp://$G1/x"))]);
    assert!(matches!(host, TableError::Entry { error: EntryError::Conf(ConfError::CaptureInHost { index: 1 }), .. }));
    let query = refused(&[("cam", partial("rtsp://h/$MTX_QUERY"))]);
    assert!(matches!(
        query,
        TableError::Entry {
            error: EntryError::Conf(ConfError::Template { error: TemplateError::QueryOutsideQuery, .. }),
            ..
        }
    ));
}

#[test]
fn bad_defaults_are_refused_even_with_no_entry() {
    let defaults =
        PathDefaults::new(PathPartial { source_redirect: Some(Secret::new("/x")), ..PathPartial::default() });
    let error = PathTable::empty(&defaults).unwrap_err();
    assert!(matches!(error, TableError::Defaults(ConfError::RedirectUseless)));
    assert!(error.to_string().starts_with("pathDefaults: "));
}

#[test]
fn the_limits_are_each_hit_by_a_test() {
    let many = |n: usize| -> Vec<(String, PathPartial)> {
        (0..n).map(|i| (format!("cam{i}"), PathPartial::default())).collect()
    };
    let defaults = PathDefaults::default();
    let full = PathTable::build(&defaults, &many(MAX_ENTRIES)).unwrap();
    assert_eq!(full.len(), MAX_ENTRIES);
    assert_eq!(PathTable::build(&defaults, &many(MAX_ENTRIES + 1)).unwrap_err(), TableError::TooManyEntries);
    // A name of 256 bytes is a key, one of 257 is not; a pattern of 1024 bytes is, one of 1025 is not.
    let at = |key: String| PathTable::build(&defaults, &[(key, PathPartial::default())]);
    assert!(at("a".repeat(MAX_STREAM_NAME_LEN)).is_ok());
    assert!(at("a".repeat(MAX_STREAM_NAME_LEN + 1)).is_err());
    assert!(at(format!("~{}", "a".repeat(MAX_PATTERN_BYTES))).is_ok());
    assert!(at(format!("~{}", "a".repeat(MAX_PATTERN_BYTES + 1))).is_err());
    // An error never shows more than the start of a long key.
    let shown = at("a".repeat(MAX_STREAM_NAME_LEN + 1)).unwrap_err().to_string();
    assert!(shown.len() < 200, "{}", shown.len());
    // A 1024-entry table finds a name against all of them without trouble.
    let mut patterns: Vec<(String, PathPartial)> =
        (0..MAX_ENTRIES).map(|i| (format!("~^p{i}_(.+)$"), on_demand("rtsp://h/$G1"))).collect();
    patterns.sort_by(|a, b| a.0.cmp(&b.0));
    let wide = PathTable::build(&defaults, &patterns).unwrap();
    assert_eq!(wide.find("p77_x").unwrap().captures(), ["x"]);
    assert!(wide.find(&"z".repeat(256)).is_err());
}

#[test]
fn a_name_no_entry_covers_has_the_defaults() {
    let defaults = PathDefaults::new(PathPartial { max_readers: Some(4), ..PathPartial::default() });
    let entries = vec![("cam".to_owned(), PathPartial { max_readers: Some(2), ..PathPartial::default() })];
    let t = PathTable::build(&defaults, &entries).unwrap();
    assert_eq!(t.effective("cam").conf.reader_limit(), Some(2));
    assert!(t.effective("cam").entry.is_some());
    let other = t.effective("other");
    assert_eq!(other.conf.reader_limit(), Some(4), "pathDefaults reach every stream");
    assert!(other.entry.is_none() && other.captures.is_empty());
    assert_eq!(t.defaults().reader_limit(), Some(4));
}

#[test]
fn the_table_in_force_is_swapped_whole_and_a_reader_keeps_the_one_it_took() {
    let first = table(&[("a", PathPartial::default())]);
    let holder = PathTables::new(first);
    let taken = holder.current();
    let old = holder.swap(table(&[("b", PathPartial::default())]));
    assert!(std::sync::Arc::ptr_eq(&taken, &old));
    assert!(taken.find("a").is_ok() && taken.find("b").is_err());
    let now = holder.current();
    assert!(now.find("b").is_ok() && now.find("a").is_err());
    let threads: Vec<_> = (0..4)
        .map(|n| {
            let holder = std::sync::Arc::new(PathTables::new(table(&[("a", PathPartial::default())])));
            let again = std::sync::Arc::clone(&holder);
            std::thread::spawn(move || {
                for i in 0..200 {
                    if (i + n) % 7 == 0 {
                        let _ = again.swap(table(&[("a", PathPartial::default()), ("b", PathPartial::default())]));
                    }
                    assert!(again.current().find("a").is_ok());
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

#[test]
fn no_error_shows_a_credential() {
    let secret = "hunter2-very-secret";
    let cases = [
        (
            "cam",
            PathPartial {
                sources: Some(vec![Secret::new(format!("rtsp://a:{secret}@h/1"))]),
                ..partial(&format!("rtsp://a:{secret}@h/2"))
            },
        ),
        ("~^c(.+)$", on_demand(&format!("rtsp://a:{secret}@$G1/x"))),
        ("~^c(.+)$", partial(&format!("rtsp://a:{secret}@h/$G1"))),
        ("cam", partial(&format!("rtsp://a:{secret}@h/$MTX_QUERY"))),
        ("cam", partial(&format!("rtsp://a:{secret}@h/$G1"))),
    ];
    for (key, entry) in cases {
        let error = refused(&[(key, entry)]);
        assert!(!error.to_string().contains(secret), "{error}");
        assert!(!format!("{error:?}").contains(secret), "{error:?}");
    }
}

#[test]
fn the_entries_read_in_the_order_a_lookup_tries_them() {
    let entry = || on_demand("rtsp://h/x");
    let t = table(&[
        ("all_others", on_demand("rtsp://h/$MTX_PATH")),
        ("~cam", entry()),
        ("zeta", PathPartial::default()),
        ("~^cam(\\d+)$", entry()),
        ("alpha", PathPartial::default()),
    ]);
    let order: Vec<_> = t.in_match_order().map(|e| e.text().to_owned()).collect();
    assert_eq!(order, ["alpha", "zeta", "~^cam(\\d+)$", "~cam", "all_others"]);
    // The patterns' order is the one `find` uses.
    assert_eq!(key_of(&t, "cam7"), "~^cam(\\d+)$");
    assert_eq!(key_of(&t, "xcamx"), "~cam");
}
