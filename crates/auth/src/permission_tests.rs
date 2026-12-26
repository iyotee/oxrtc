use super::*;

fn spec(action: &str, path: &[&str], except: &[&str], protocols: &[&str]) -> PermissionSpec {
    let own = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
    PermissionSpec { action: action.to_owned(), path: own(path), except: own(except), protocols: own(protocols) }
}

fn build(spec: &PermissionSpec) -> Result<Permission, PermissionError> {
    Permission::build(spec, &mut RegexBudget::new())
}

#[test]
fn a_permission_with_no_path_covers_every_stream_and_every_protocol() {
    let permission = build(&spec("read", &[], &[], &[])).unwrap();
    for protocol in Protocol::ALL {
        assert!(permission.matches(Action::Read, "cam1", protocol));
    }
    assert!(!permission.matches(Action::Publish, "cam1", Protocol::Rtsp), "an action covers itself only");
    assert!(!permission.matches(Action::Playback, "cam1", Protocol::Rtsp), "read implies nothing");
}

#[test]
fn an_empty_path_is_any_stream_as_in_mediamtx() {
    let permission = build(&spec("publish", &[""], &[], &[])).unwrap();
    assert!(permission.matches(Action::Publish, "anything", Protocol::Rtmp));
}

#[test]
fn a_list_of_paths_mixes_names_expressions_and_globs() {
    let permission = build(&spec("read", &["door", "~^cam[0-9]$", "yard*"], &[], &[])).unwrap();
    for name in ["door", "cam7", "yard", "yard-north"] {
        assert!(permission.matches(Action::Read, name, Protocol::Hls), "{name}");
    }
    for name in ["doors", "cam77", "garage"] {
        assert!(!permission.matches(Action::Read, name, Protocol::Hls), "{name}");
    }
}

#[test]
fn except_takes_back_what_the_path_gave() {
    let permission = build(&spec("read", &["cam*"], &["cam9", "~^cam1[0-9]$"], &[])).unwrap();
    assert!(permission.matches(Action::Read, "cam1", Protocol::Hls));
    assert!(permission.matches(Action::Read, "cam100", Protocol::Hls));
    assert!(!permission.matches(Action::Read, "cam9", Protocol::Hls));
    assert!(!permission.matches(Action::Read, "cam15", Protocol::Hls));
    let everything_but = build(&spec("read", &[], &["secret"], &[])).unwrap();
    assert!(
        everything_but.matches(Action::Read, "lobby", Protocol::Rtsp)
            && !everything_but.matches(Action::Read, "secret", Protocol::Rtsp)
    );
}

#[test]
fn protocols_limit_where_the_permission_applies() {
    let permission = build(&spec("read", &[], &[], &["rtsp", "hls", "rtsp"])).unwrap();
    assert!(permission.matches(Action::Read, "cam1", Protocol::Rtsp));
    assert!(permission.matches(Action::Read, "cam1", Protocol::Hls));
    assert!(!permission.matches(Action::Read, "cam1", Protocol::Webrtc));
    assert!(permission.covers_protocol(Protocol::Hls) && !permission.covers_protocol(Protocol::Srt));
}

#[test]
fn api_covers_the_actions_the_api_does_and_not_reading() {
    let permission = build(&spec("api", &[], &[], &[])).unwrap();
    for action in [Action::Api, Action::Streams, Action::Config, Action::Talk, Action::Record] {
        assert!(
            permission.matches(action, if action.needs_path() { "cam1" } else { "" }, Protocol::Http),
            "{action:?}"
        );
    }
    for action in [Action::Read, Action::Publish, Action::Playback, Action::Metrics, Action::Pprof] {
        assert!(!permission.matches(action, "cam1", Protocol::Http), "{action:?}");
    }
}

#[test]
fn every_text_of_a_permission_is_checked_when_the_file_is_read() {
    assert_eq!(build(&spec("write", &[], &[], &[])).unwrap_err(), PermissionError::UnknownAction);
    assert_eq!(build(&spec("Read", &[], &[], &[])).unwrap_err(), PermissionError::UnknownAction);
    assert_eq!(build(&spec("read", &[], &[], &["ftp"])).unwrap_err(), PermissionError::UnknownProtocol);
    assert_eq!(build(&spec("metrics", &["cam1"], &[], &[])).unwrap_err(), PermissionError::PathOnPathlessAction);
    assert_eq!(build(&spec("api", &[], &["cam1"], &[])).unwrap_err(), PermissionError::PathOnPathlessAction);
    assert!(build(&spec("metrics", &[""], &[], &[])).is_ok(), "an empty path is no path");
    assert!(matches!(build(&spec("read", &["~("], &[], &[])).unwrap_err(), PermissionError::Pattern(_)));
    assert!(matches!(build(&spec("read", &[], &["a?"], &[])).unwrap_err(), PermissionError::Except(_)));
    let many: Vec<&str> = vec!["cam1"; MAX_LIST + 1];
    assert_eq!(build(&spec("read", &many, &[], &[])).unwrap_err(), PermissionError::TooLong);
    let sixty_four: Vec<&str> = vec!["cam1"; MAX_LIST];
    assert!(build(&spec("read", &sixty_four, &[], &[])).is_ok());
}

#[test]
fn the_rules_answer_for_a_grant_and_name_the_first_that_matched() {
    let rules = Rules::new(vec![
        build(&spec("read", &["cam1"], &[], &["hls"])).unwrap(),
        build(&spec("read", &["cam*"], &[], &[])).unwrap(),
        build(&spec("api", &[], &[], &[])).unwrap(),
    ]);
    assert_eq!(rules.find(Action::Read, "cam1", Protocol::Hls), Some(0));
    assert_eq!(rules.find(Action::Read, "cam1", Protocol::Rtsp), Some(1));
    assert_eq!(rules.find(Action::Read, "door", Protocol::Rtsp), None);
    assert_eq!(rules.find(Action::Config, "", Protocol::Http), Some(2));
    let scope = rules.into_scope();
    assert!(
        scope.allows(Action::Read, "cam7", Protocol::Rtsp) && !scope.allows(Action::Publish, "cam7", Protocol::Rtsp)
    );
    assert_eq!(
        scope.actions(),
        [Action::Read, Action::Api, Action::Streams, Action::Config, Action::Talk, Action::Record]
    );
}
