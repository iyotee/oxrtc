use super::*;

fn parsed(yaml: &str) -> Result<HassSection, ConfigError> {
    super::super::parse(yaml).map(|(config, said)| {
        assert!(said.is_empty(), "{said:?}");
        config.hass
    })
}

#[test]
fn go2rtcs_own_key_is_read_as_it_is() {
    let section = parsed("hass:\n  config: /config\n").unwrap();
    assert_eq!(section.config.as_deref(), Some("/config"));
    assert_eq!(section, HassSection { config: Some("/config".into()), ..HassSection::default() });
}

#[test]
fn each_key_is_read() {
    let s = parsed(
        "hass:\n  url: https://ha.example:8123\n  token: abc\n  token_file: /run/secrets/ha\n  supervisor: false\n  supervisor_url: http://127.0.0.1:9\n  verify: false\n  ca_file: /ca.pem\n  mode: hls\n  refresh_s: 30\n  auth_attempts: 2\n  max_connections: 2\n  max_sessions: 4\n  connect_timeout_ms: 5000\n  command_timeout_ms: 8000\n  max_message_mib: 8\n  entities:\n    Porch: rtsp://cam/porch\n",
    )
    .unwrap();
    assert_eq!(s.url.as_deref(), Some("https://ha.example:8123"));
    assert_eq!(s.token.as_ref().map(Secret::expose), Some("abc"));
    assert_eq!((s.supervisor, s.verify), (Some(false), Some(false)));
    assert_eq!(s.supervisor_url.as_deref(), Some("http://127.0.0.1:9"));
    assert_eq!(s.auth_attempts, Some(2));
    assert_eq!(
        (s.max_connections, s.max_sessions, s.connect_timeout_ms, s.command_timeout_ms, s.max_message_mib),
        (Some(2), Some(4), Some(5000), Some(8000), Some(8))
    );
    assert_eq!(s.entities, vec![("Porch".to_owned(), "rtsp://cam/porch".to_owned())]);
}

#[test]
fn a_bad_value_is_refused_naming_the_key_and_never_the_value() {
    for yaml in [
        "hass:\n  url: ftp://ha\n",
        "hass:\n  url: http://user:pw@ha\n",
        "hass:\n  url: http://ha/?token=SECRET-VALUE\n",
        "hass:\n  mode: dash\n",
        "hass:\n  verify: SECRET-VALUE\n",
        "hass:\n  max_connections: 65\n",
        "hass:\n  max_connections: 0\n",
        "hass:\n  max_sessions: 257\n",
        "hass:\n  connect_timeout_ms: 120001\n",
        "hass:\n  command_timeout_ms: -1\n",
        "hass:\n  max_message_mib: 257\n",
        "hass:\n  refresh_s: 86401\n",
        "hass:\n  entities: SECRET-VALUE\n",
        "hass:\n  entities:\n    a: \"\"\n",
        "hass:\n  entities:\n    a: [SECRET-VALUE]\n",
        "hass:\n  token: [SECRET-VALUE]\n",
    ] {
        let error = parsed(yaml).unwrap_err().to_string();
        assert!(error.contains("hass."), "{yaml}: {error}");
        assert!(!error.contains("SECRET-VALUE"), "{yaml}: {error}");
    }
}

#[test]
fn the_token_and_an_entitys_credentials_never_print() {
    let s = parsed("hass:\n  token: SECRET-TOKEN\n  entities:\n    a: rtsp://user:SECRET-PASS@cam/x\n").unwrap();
    let shown = format!("{s:?}");
    assert!(!shown.contains("SECRET-TOKEN") && !shown.contains("SECRET-PASS"), "{shown}");
}

#[test]
fn too_many_entities_are_refused() {
    let mut yaml = String::from("hass:\n  entities:\n");
    for i in 0..=MAX_HASS_ENTITIES {
        yaml.push_str(&format!("    c{i}: rtsp://cam/{i}\n"));
    }
    assert!(parsed(&yaml).unwrap_err().to_string().contains("hass.entities"));
}

#[test]
fn an_unknown_key_is_warned_about_and_the_keys_list_is_what_the_parser_reads() {
    let (_, said) = super::super::parse("hass:\n  volume: 3\n").unwrap();
    assert_eq!(said, vec!["unknown key hass.volume ignored".to_owned()]);
    for name in HASS_KEYS {
        assert!(key(&mut HassSection::default(), name, &Value::Null, name).unwrap(), "{name}");
    }
}
