#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

fn load(text: &str) -> Config {
    let (config, _) = oxrtc_api::config::parse(&format!("api:\n  token: t\n{text}")).unwrap();
    config
}

fn names(plan: &Plan) -> Vec<&str> {
    plan.streams.iter().map(|(name, _)| name.as_str()).collect()
}

fn held(plan: &Plan) -> Vec<&str> {
    plan.held.iter().map(String::as_str).collect()
}

#[test]
fn a_go2rtc_file_is_the_plan_it_always_was() {
    let plan =
        plan(&load("streams:\n  cam: [\"rtsp://h/a\", \"ffmpeg:cam#video=h264\"]\n  porch: rtsp://h/b\n")).unwrap();
    assert_eq!(names(&plan), ["cam", "porch"]);
    assert!(plan.held.is_empty(), "go2rtc's streams wait for a reader");
    assert_eq!((plan.entries, plan.patterns, plan.notes.len()), (0, 0, 0));
}

#[test]
fn a_mediamtx_path_holds_its_source_and_a_publisher_path_makes_no_stream() {
    let plan = plan(&load(
        "paths:\n  cam:\n    source: rtsp://h/a\n  lazy:\n    source: rtsp://h/b\n    sourceOnDemand: yes\n  wait:\n  push:\n    source: publisher\n",
    ))
    .unwrap();
    assert_eq!(names(&plan), ["cam", "lazy"]);
    assert_eq!(held(&plan), ["cam"], "MediaMTX's default: pulled and held from the start");
    assert_eq!(plan.entries, 3 + 1);
}

#[test]
fn a_sources_list_is_one_stream_of_several_sources() {
    let plan = plan(&load("paths:\n  cam:\n    sources: [\"rtsp://h/a\", \"rtsp://h/b\"]\n    sourceOnDemand: yes\n"))
        .unwrap();
    assert_eq!(plan.streams, [("cam".to_owned(), vec!["rtsp://h/a".to_owned(), "rtsp://h/b".to_owned()])]);
}

#[test]
fn a_streams_and_a_paths_entry_of_one_name_merge_and_keep_go2rtcs_waiting() {
    let text = "streams:\n  cam: rtsp://h/a\npaths:\n  cam:\n    maxReaders: 2\n";
    let plan = plan(&load(text)).unwrap();
    assert_eq!(names(&plan), ["cam"], "one stream, its sources from streams:");
    assert!(plan.held.is_empty(), "the stream's own list keeps go2rtc's on-demand default");
    // What the file writes decides, in the entry or in the defaults.
    let held_by_entry = load(&format!("{text}    sourceOnDemand: no\n"));
    assert_eq!(held(&super::plan(&held_by_entry).unwrap()), ["cam"]);
    let publisher = load("streams:\n  cam: rtsp://h/a\npaths:\n  cam:\n    source: publisher\n");
    assert_eq!(names(&super::plan(&publisher).unwrap()), ["cam"], "the default source is no source");
}

#[test]
fn both_sections_giving_sources_to_one_name_is_refused_naming_both() {
    for given in ["source: rtsp://h/b", "sources: [\"rtsp://h/b\"]", "source: redirect\n    sourceRedirect: rtsp://x/y"]
    {
        let error = plan(&load(&format!("streams:\n  cam: rtsp://h/a\npaths:\n  cam:\n    {given}\n"))).unwrap_err();
        assert!(error.contains("streams.cam") && error.contains("paths.cam"), "{given}: {error}");
        assert!(!error.contains("rtsp://"), "no value in the message: {error}");
    }
}

#[test]
fn path_defaults_on_demand_reaches_both_sections_only_when_the_file_writes_it() {
    let both = "streams:\n  a: rtsp://h/a\npaths:\n  b:\n    source: rtsp://h/b\n";
    assert_eq!(held(&plan(&load(both)).unwrap()), ["b"]);
    let wait = load(&format!("pathDefaults:\n  sourceOnDemand: yes\n{both}"));
    assert!(plan(&wait).unwrap().held.is_empty());
    let hold = load(&format!("pathDefaults:\n  sourceOnDemand: no\n{both}"));
    assert_eq!(held(&plan(&hold).unwrap()), ["a", "b"]);
}

#[test]
fn a_pattern_makes_no_stream_at_start_and_fills_the_hub_s_table() {
    let text = "paths:\n  \"~^cam(\\\\d+)$\":\n    source: rtsp://h/camera/$G1\n    sourceOnDemand: yes\n  all_others:\n    source: rtsp://h/$MTX_PATH\n    sourceOnDemand: yes\n";
    let plan = plan(&load(text)).unwrap();
    assert!(plan.streams.is_empty(), "a pattern makes no stream until a name asks");
    assert_eq!((plan.entries, plan.patterns), (2, 2));
    let table = plan.table.expect("the hub's table");
    assert_eq!(table.find("cam7").unwrap().captures(), ["7"]);
    assert_eq!(table.find("garage").unwrap().entry().text(), "all_others");
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
}

#[test]
fn a_template_that_cannot_build_is_refused_when_read_and_never_prints_the_source() {
    let cases = [
        // a group the pattern does not have
        ("\"~^cam(\\\\d+)$\"", "rtsp://u:SECRETPW@h/$G2"),
        ("all_others", "rtsp://u:SECRETPW@h/$G1"),
        ("cam", "rtsp://u:SECRETPW@h/$G1"),
        // $MTX_QUERY outside a query
        ("\"~^cam(\\\\d+)$\"", "rtsp://u:SECRETPW@h/$MTX_QUERY"),
    ];
    for (key, source) in cases {
        let text = format!("paths:\n  {key}:\n    source: \"{source}\"\n    sourceOnDemand: yes\n");
        let (config, _) = oxrtc_api::config::parse(&format!("api:\n  token: t\n{text}")).unwrap();
        let error = plan(&config).unwrap_err();
        assert!(error.starts_with("paths."), "{error}");
        assert!(!error.contains("SECRETPW"), "{error}");
    }
}

#[test]
fn a_good_template_builds_with_a_sample_and_a_query_in_its_query_component() {
    let text = "paths:\n  \"~^cam(\\\\d+)$\":\n    source: rtsp://h/camera/$G1?$MTX_QUERY\n    sourceOnDemand: yes\n";
    plan(&load(text)).unwrap();
}

mod properties {
    use proptest::prelude::*;

    use super::*;

    /// A file with both sections from drawn names: some in `streams:`, some in
    /// `paths:`, some in both, patterns among them.
    fn file(streams: &[u8], paths: &[(u8, u8)], skip: Option<usize>) -> String {
        let mut text = String::from("api:\n  token: t\n");
        if !streams.is_empty() {
            text.push_str("streams:\n");
            for n in streams {
                text.push_str(&format!("  n{}: rtsp://127.0.0.1:9/s{n}\n", n % 6));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut body = String::new();
        for (n, kind) in paths.iter().enumerate().filter(|(at, _)| Some(*at) != skip).map(|(_, pair)| pair) {
            let key = match kind % 4 {
                0 => format!("p{}", n % 6),
                1 => format!("'~^q{}(\\d+)$'", n % 3),
                2 => "all_others".to_owned(),
                _ => format!("n{}", n % 6),
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            match kind % 4 {
                0 => body.push_str(&format!("  {key}:\n    source: rtsp://127.0.0.1:9/p{n}\n")),
                3 => body.push_str(&format!("  {key}:\n    maxReaders: {}\n", n % 5)),
                _ => body.push_str(&format!("  {key}:\n    source: rtsp://127.0.0.1:9/$G1\n    sourceOnDemand: yes\n")),
            }
        }
        if !body.is_empty() {
            text.push_str("paths:\n");
            text.push_str(&body);
        }
        text
    }

    proptest! {
        #[test]
        fn a_file_with_both_sections_never_panics_and_is_read_the_same_every_time(
            streams in proptest::collection::vec(any::<u8>(), 0..6),
            paths in proptest::collection::vec((any::<u8>(), any::<u8>()), 0..8),
        ) {
            let text = file(&streams, &paths, None);
            // `all_others` with `$G1` is refused by the plan: the file reads or does not, the same both times.
            let Ok((config, _)) = oxrtc_api::config::parse(&text) else { return Ok(()) };
            let said = || plan(&config).map(|p| (p.streams, p.held, p.entries, p.patterns, p.notes));
            prop_assert_eq!(said(), said());
        }

        #[test]
        fn an_entry_taken_out_of_the_text_is_gone_from_the_plan(
            paths in proptest::collection::vec((any::<u8>(), Just(0u8)), 1..6),
            skip in 0usize..6,
        ) {
            let skip = skip % paths.len();
            let with = plan(&oxrtc_api::config::parse(&file(&[], &paths, None)).unwrap().0).unwrap();
            let without = plan(&oxrtc_api::config::parse(&file(&[], &paths, Some(skip))).unwrap().0).unwrap();
            let gone = format!("p{}", paths[skip].0 % 6);
            let duplicate = paths.iter().enumerate().any(|(at, (n, _))| at != skip && n % 6 == paths[skip].0 % 6);
            prop_assert!(with.streams.iter().any(|(name, _)| *name == gone));
            prop_assert_eq!(without.streams.iter().any(|(name, _)| *name == gone), duplicate);
        }
    }
}
