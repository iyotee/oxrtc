use super::*;

fn section(yaml: &str) -> HassSection {
    oxrtc_api::config::parse(yaml).unwrap().0.hass
}

#[test]
fn an_empty_section_is_the_clients_defaults_and_no_instance() {
    let s = settings(&section("")).unwrap();
    let d = Settings::default();
    assert!(s.instance.is_none() && s.verify && s.supervisor.is_none() && !s.supervisor_first);
    assert_eq!((s.max_connections, s.max_sessions, s.max_message), (d.max_connections, d.max_sessions, d.max_message));
    assert_eq!((s.connect_timeout, s.command_timeout), (d.connect_timeout, d.command_timeout));
}

#[test]
fn every_key_reaches_a_setting() {
    let s = settings(&section(
        "hass:\n  url: http://ha:8123\n  token: abc\n  verify: false\n  max_connections: 2\n  max_sessions: 3\n  connect_timeout_ms: 1500\n  command_timeout_ms: 2500\n  max_message_mib: 4\n  auth_attempts: 1\n",
    ))
    .unwrap();
    assert_eq!(s.instance.as_ref().map(|i| i.url.as_str()), Some("http://ha:8123"));
    assert!(!s.verify);
    assert_eq!(s.auth_attempts, 1);
    assert_eq!((s.max_connections, s.max_sessions, s.max_message), (2, 3, 4 << 20));
    assert_eq!((s.connect_timeout, s.command_timeout), (Duration::from_millis(1500), Duration::from_millis(2500)));
}

#[test]
fn the_token_comes_from_its_file_and_a_half_instance_is_refused() {
    let dir = std::env::temp_dir().join(format!("oxrtc-hass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("token");
    std::fs::write(&file, "  from-file\n").unwrap();
    let path = file.to_str().unwrap().replace('\\', "/");
    let s = settings(&section(&format!("hass:\n  url: http://ha\n  token_file: {path}\n"))).unwrap();
    assert_eq!(s.instance.unwrap().token.read().unwrap().expose(), "from-file");
    let both = settings(&section(&format!("hass:\n  url: http://ha\n  token: a\n  token_file: {path}\n"))).unwrap_err();
    assert!(both.contains("exclude"), "{both}");
    assert!(settings(&section("hass:\n  url: http://ha\n")).unwrap_err().contains("needs hass.token"));
    assert!(settings(&section("hass:\n  token: a\n")).unwrap_err().contains("needs hass.url"));
    std::fs::write(&file, "\n").unwrap();
    assert!(
        settings(&section(&format!("hass:\n  url: http://ha\n  token_file: {path}\n")))
            .unwrap_err()
            .contains("no token")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unreadable_file_names_the_key_and_not_the_path() {
    let e = settings(&section("hass:\n  url: http://ha\n  token_file: /nonexistent/SECRET-PATH\n")).unwrap_err();
    assert!(e.contains("hass.token_file") && !e.contains("SECRET-PATH"), "{e}");
    let e = settings(&section("hass:\n  ca_file: /nonexistent/SECRET-PATH\n")).unwrap_err();
    assert!(e.contains("hass.ca_file") && !e.contains("SECRET-PATH"), "{e}");
}

fn none(_: &str) -> Option<String> {
    None
}

fn add_on(name: &str) -> Option<String> {
    (name == SUPERVISOR_TOKEN_ENV).then(|| "supervisor-secret\n".to_owned())
}

#[test]
fn the_supervisor_token_alone_makes_an_add_on_use_the_proxy() {
    let s = settings_with(&section(""), &add_on).unwrap();
    assert!(s.supervisor_first && s.instance.is_none());
    let proxy = s.supervisor.unwrap();
    assert_eq!(proxy.url, DEFAULT_SUPERVISOR_URL);
    assert_eq!(proxy.token.read().unwrap().expose(), "supervisor-secret");
    assert!(!format!("{proxy:?}").contains("supervisor-secret"));
}

#[test]
fn a_url_keeps_names_on_that_instance_and_the_proxy_stays_for_its_own_spelling() {
    let s = settings_with(&section("hass:\n  url: http://ha:8123\n  token: abc\n"), &add_on).unwrap();
    assert!(!s.supervisor_first && s.instance.is_some() && s.supervisor.is_some());
    let off =
        settings_with(&section("hass:\n  url: http://ha:8123\n  token: abc\n  supervisor: false\n"), &add_on).unwrap();
    assert!(off.supervisor.is_none() && !off.supervisor_first);
    let off = settings_with(&section("hass:\n  supervisor: false\n"), &add_on).unwrap();
    assert!(off.supervisor.is_none() && off.instance.is_none());
}

#[test]
fn hass_supervisor_true_needs_a_token_and_excludes_a_url() {
    let e = settings_with(&section("hass:\n  supervisor: true\n"), &none).unwrap_err();
    assert!(e.contains(SUPERVISOR_TOKEN_ENV), "{e}");
    let e = settings_with(&section("hass:\n  supervisor: true\n  url: http://ha\n  token: a\n"), &add_on).unwrap_err();
    assert!(e.contains("exclude"), "{e}");
    let s = settings_with(
        &section("hass:\n  supervisor: true\n  token: mine\n  supervisor_url: http://127.0.0.1:9\n"),
        &none,
    )
    .unwrap();
    let proxy = s.supervisor.unwrap();
    assert_eq!((proxy.url.as_str(), proxy.token.read().unwrap().expose()), ("http://127.0.0.1:9", "mine"));
}

#[test]
fn an_empty_or_odd_supervisor_token_is_no_token() {
    for value in ["", "  \n", "a\u{7}b"] {
        let env = move |name: &str| (name == SUPERVISOR_TOKEN_ENV).then(|| value.to_owned());
        assert!(settings_with(&section(""), &env).unwrap().supervisor.is_none(), "{value:?}");
    }
}
