use super::*;
use crate::paths::{CaptureHost, MAX_EXPANSION_LEN};

fn with_source(text: &str) -> PathPartial {
    PathPartial { source: Some(Secret::new(text)), ..PathPartial::default() }
}

fn conf(partial: &PathPartial) -> Result<PathConf, ConfError> {
    PathConf::new(&PathDefaults::default(), partial)
}

#[test]
fn an_empty_entry_has_mediamtxs_defaults() {
    let conf = conf(&PathPartial::default()).unwrap();
    assert_eq!(conf.source, SourceKind::Publisher);
    assert_eq!(conf.on_demand, None);
    assert_eq!(conf.start_timeout, std::time::Duration::from_secs(10));
    assert_eq!(conf.close_after, std::time::Duration::from_secs(10));
    assert_eq!(conf.reader_limit(), None);
    assert!(conf.override_publisher);
    assert!(!conf.use_absolute_timestamp && !conf.allow_capture_in_host);
    assert!(conf.fallback.is_none() && conf.dynamic_limit().is_none() && conf.slots().next().is_none());
}

#[test]
fn the_entry_wins_field_by_field_and_a_list_replaces_the_list() {
    let defaults = PathDefaults::new(PathPartial {
        max_readers: Some(4),
        on_demand: Some(true),
        close_after: Some(std::time::Duration::from_secs(30)),
        sources: Some(vec![Secret::new("rtsp://a/1"), Secret::new("rtsp://a/2")]),
        ..PathPartial::default()
    });
    let entry =
        PathPartial { max_readers: Some(0), sources: Some(vec![Secret::new("rtsp://b/1")]), ..PathPartial::default() };
    let merged = PathConf::new(&defaults, &entry).unwrap();
    assert_eq!(merged.max_readers, 0, "an explicit 0 is not 'unset'");
    assert_eq!(merged.on_demand, Some(true));
    assert_eq!(merged.close_after, std::time::Duration::from_secs(30));
    assert_eq!(merged.sources().len(), 1, "the list replaces the defaults' list");
    assert_eq!(merged.sources().first().map(Template::as_str), Some("rtsp://b/1"));
    let plain = PathConf::new(&defaults, &PathPartial::default()).unwrap();
    assert_eq!(plain.reader_limit(), Some(4));
    assert_eq!(plain.sources().len(), 2);
}

#[test]
fn a_slot_key_of_the_entry_replaces_only_that_key() {
    let slot = |value: bool| Slot::new(Family::Record, FamilyValue::Bool(value));
    let mut defaults = PathPartial::default();
    defaults.slots.insert("record".to_owned(), slot(true));
    defaults.slots.insert("playback".to_owned(), slot(true));
    let mut entry = PathPartial::default();
    entry.slots.insert("record".to_owned(), slot(false));
    let merged = PathConf::new(&PathDefaults::new(defaults), &entry).unwrap();
    assert_eq!(merged.slot("record").and_then(FamilyValue::as_bool), Some(false));
    assert_eq!(merged.slot("playback").and_then(FamilyValue::as_bool), Some(true));
    assert_eq!(merged.family(Family::Record).count(), 2);
    assert!(!merged.slot_is_set("record") && merged.slot_is_set("playback"));
}

#[test]
fn the_three_source_forms() {
    assert!(matches!(conf(&with_source("publisher")).unwrap().source, SourceKind::Publisher));
    let one = conf(&with_source("rtsp://cam/1")).unwrap();
    assert_eq!(one.sources().len(), 1);
    let many = PathPartial {
        sources: Some(vec![Secret::new("rtsp://a/1"), Secret::new("ffmpeg:x.mp4")]),
        ..PathPartial::default()
    };
    assert_eq!(conf(&many).unwrap().sources().len(), 2);
    let redirect = PathPartial { source_redirect: Some(Secret::new("/other")), ..with_source("redirect") };
    assert!(matches!(conf(&redirect).unwrap().source, SourceKind::Redirect(_)));
}

#[test]
fn source_and_sources_together_are_refused_in_mediamtxs_words() {
    let both = PathPartial { sources: Some(vec![Secret::new("rtsp://a/1")]), ..with_source("rtsp://b/1") };
    let error = conf(&both).unwrap_err();
    assert_eq!(error, ConfError::SourcesAndSource);
    assert_eq!(error.to_string(), "'source' and 'sources' cannot be used together");
    // `source: publisher` is the default, not a source given.
    let ok = PathPartial { sources: Some(vec![Secret::new("rtsp://a/1")]), ..with_source("publisher") };
    assert!(conf(&ok).is_ok());
}

#[test]
fn the_redirect_rules() {
    let missing = conf(&with_source("redirect")).unwrap_err();
    assert_eq!(missing.to_string(), "source redirect must be filled");
    let useless = PathPartial { source_redirect: Some(Secret::new("/x")), ..with_source("rtsp://a/1") };
    assert_eq!(conf(&useless).unwrap_err().to_string(), "'sourceRedirect' is useless when source is not 'redirect'");
    let useless_publisher = PathPartial { source_redirect: Some(Secret::new("/x")), ..PathPartial::default() };
    assert_eq!(conf(&useless_publisher).unwrap_err(), ConfError::RedirectUseless);
    for good in ["/other", "/a/b", "rtsp://host:8554/x", "rtsps://h/x"] {
        let entry = PathPartial { source_redirect: Some(Secret::new(good)), ..with_source("redirect") };
        assert!(conf(&entry).is_ok(), "{good}");
    }
    for bad in ["other", "/", "/a b", "/a?x", "http://h/x", "rtsp://h/ x", "/..", "rtsp://h/\u{7}"] {
        let entry = PathPartial { source_redirect: Some(Secret::new(bad)), ..with_source("redirect") };
        assert_eq!(conf(&entry).unwrap_err(), ConfError::RedirectInvalid, "{bad:?}");
    }
}

#[test]
fn a_source_must_be_one_the_server_can_read() {
    assert_eq!(conf(&with_source("")).unwrap_err(), ConfError::EmptySource);
    assert_eq!(conf(&with_source("   ")).unwrap_err(), ConfError::EmptySource);
    assert_eq!(conf(&with_source("not a url")).unwrap_err(), ConfError::Source { index: 1 });
    assert_eq!(conf(&with_source("rtsp://a/\u{7}")).unwrap_err(), ConfError::Source { index: 1 });
    let query = conf(&with_source("rtsp://a/$MTX_QUERY")).unwrap_err();
    assert_eq!(query, ConfError::Template { index: 1, error: TemplateError::QueryOutsideQuery });
    assert!(conf(&with_source("rtsp://a/x?$MTX_QUERY")).is_ok());
    let second =
        PathPartial { sources: Some(vec![Secret::new("rtsp://a/1"), Secret::new("")]), ..PathPartial::default() };
    assert_eq!(conf(&second).unwrap_err(), ConfError::EmptySource);
    let long = format!("rtsp://a/{}", "x".repeat(MAX_EXPANSION_LEN));
    assert!(matches!(conf(&with_source(&long)), Err(ConfError::Template { index: 1, error: TemplateError::TooLong })));
}

#[test]
fn eight_sources_at_most() {
    let list = |n: usize| PathPartial {
        sources: Some((0..n).map(|i| Secret::new(format!("rtsp://a/{i}"))).collect()),
        ..PathPartial::default()
    };
    assert!(conf(&list(MAX_SOURCES)).is_ok());
    assert_eq!(conf(&list(MAX_SOURCES + 1)).unwrap_err(), ConfError::TooManySources);
}

#[test]
fn a_capture_in_the_host_is_refused_unless_the_entry_allows_it() {
    for source in ["rtsp://$G1/x", "rtsp://x:$G2/y", "rtsp://$MTX_PATH.lan/x", "rtsp://user:$G1@host/x", "ffmpeg:$G1"] {
        assert_eq!(conf(&with_source(source)).unwrap_err(), ConfError::CaptureInHost { index: 1 }, "{source}");
    }
    for source in ["rtsp://cam/$G1", "rtsp://cam:554/$MTX_PATH?$MTX_QUERY", "rtsp://cam/x?h=$G1#video=copy"] {
        assert!(conf(&with_source(source)).is_ok(), "{source}");
    }
    let allowed = PathPartial {
        allow_capture_in_host: Some(true),
        capture_hosts: Some(vec!["cams.lan".to_owned(), "10.1.0.0/16".to_owned()]),
        ..with_source("rtsp://$G1/x")
    };
    let conf = conf(&allowed).unwrap();
    assert!(conf.capture_hosts.allows("cams.lan") && conf.capture_hosts.allows("10.1.2.3"));
    assert!(!conf.capture_hosts.allows("10.2.0.1") && !conf.capture_hosts.allows("evil.example"));
}

#[test]
fn allowing_a_capture_in_the_host_needs_the_hosts_named() {
    let no_hosts = PathPartial { allow_capture_in_host: Some(true), ..with_source("rtsp://$G1/x") };
    assert_eq!(conf(&no_hosts).unwrap_err(), ConfError::CaptureHostsMissing);
    // Nothing to name when no source has a capture in its host.
    let nothing = PathPartial { allow_capture_in_host: Some(true), ..with_source("rtsp://cam/$G1") };
    assert!(conf(&nothing).is_ok());
    let useless = PathPartial { capture_hosts: Some(vec!["a.lan".to_owned()]), ..with_source("rtsp://cam/$G1") };
    assert_eq!(conf(&useless).unwrap_err(), ConfError::CaptureHostsUseless);
    let bad = PathPartial {
        allow_capture_in_host: Some(true),
        capture_hosts: Some(vec!["a b".to_owned()]),
        ..with_source("rtsp://$G1/x")
    };
    assert!(matches!(conf(&bad), Err(ConfError::CaptureHost(CaptureHostError::Invalid))));
    let many = PathPartial {
        allow_capture_in_host: Some(true),
        capture_hosts: Some((0..=MAX_CAPTURE_HOSTS).map(|n| format!("h{n}.lan")).collect()),
        ..with_source("rtsp://$G1/x")
    };
    assert_eq!(conf(&many).unwrap_err(), ConfError::TooManyCaptureHosts);
}

#[test]
fn capture_hosts_never_open_a_loopback_or_link_local_address() {
    let hosts = CaptureHosts::parse(&["0.0.0.0/0".to_owned(), "::/0".to_owned(), "metadata.lan".to_owned()]).unwrap();
    for refused in [
        "127.0.0.1",
        "127.9.9.9",
        "169.254.169.254",
        "0.0.0.0",
        "::1",
        "fe80::1",
        "[::1]",
        "224.0.0.1",
        "::ffff:127.0.0.1",
    ] {
        assert!(!hosts.allows(refused), "{refused}");
    }
    assert!(hosts.allows("192.168.1.9") && hosts.allows("2001:db8::1") && hosts.allows("METADATA.lan"));
    assert!(CaptureHost::parse("10.0.0.0/33").is_err());
    assert!(CaptureHost::parse("a.lan/8").is_err());
    assert_eq!(CaptureHost::parse("[::1]"), Ok(CaptureHost::Net("::1".parse().unwrap(), 128)));
}

#[test]
fn delays_and_slots_are_bounded() {
    let long =
        PathPartial { close_after: Some(MAX_DELAY + std::time::Duration::from_secs(1)), ..PathPartial::default() };
    assert_eq!(conf(&long).unwrap_err(), ConfError::DelayTooLong);
    let at_most = PathPartial { start_timeout: Some(MAX_DELAY), ..PathPartial::default() };
    assert!(conf(&at_most).is_ok());
    let mut many = PathPartial::default();
    for n in 0..=MAX_SLOTS {
        many.slots.insert(format!("k{n}"), Slot::new(Family::Hooks, FamilyValue::Bool(true)));
    }
    assert_eq!(conf(&many).unwrap_err(), ConfError::TooManySlots);
    let mut heavy = PathPartial::default();
    heavy.slots.insert(
        "forward".to_owned(),
        Slot::new(Family::Forward, FamilyValue::Strings(vec!["x".into(); MAX_SLOT_WEIGHT + 1])),
    );
    assert_eq!(conf(&heavy).unwrap_err(), ConfError::SlotsTooBig);
}

#[test]
fn no_debug_and_no_error_shows_a_credential() {
    let secret = "hunter2-very-secret";
    let source = format!("rtsp://admin:{secret}@cam/1");
    let mut entry = PathPartial {
        source_fingerprint: Some(Secret::new(secret)),
        fallback: Some(Secret::new(format!("rtsp://u:{secret}@h/x"))),
        ..with_source(&source)
    };
    entry
        .slots
        .insert("srtReadPassphrase".to_owned(), Slot::new(Family::General, FamilyValue::Secret(Secret::new(secret))));
    entry.slots.insert("runOnReady".to_owned(), Slot::new(Family::Hooks, FamilyValue::Text(secret.to_owned())));
    let shown = format!("{entry:?} {:?} {:?}", conf(&entry).unwrap(), Template::parse(&source).unwrap());
    assert!(!shown.contains(secret), "{shown}");
    assert!(shown.contains("<redacted>"));
    let refused = PathPartial { sources: Some(vec![Secret::new(&source)]), ..with_source(&source) };
    assert!(!conf(&refused).unwrap_err().to_string().contains(secret));
    let bad = PathPartial { source_redirect: Some(Secret::new(format!("/{secret} x"))), ..with_source("redirect") };
    assert!(!conf(&bad).unwrap_err().to_string().contains(secret));
}
