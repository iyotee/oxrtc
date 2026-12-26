use super::*;

fn parse(raw: &str) -> Result<HassSpec, SpecError> {
    HassSpec::parse(&SourceSpec::parse(raw).unwrap())
}

#[test]
fn an_entity_id_and_a_name_are_on_the_configured_instance() {
    assert_eq!(parse("hass:camera.front_door").unwrap().target, Target::Named("camera.front_door".into()));
    assert_eq!(parse("hass:Front door").unwrap().target, Target::Named("Front door".into()));
    let s = parse("hass:camera.x#mode=hls#timeout=20#interval=500#tls#insecure#live").unwrap();
    assert_eq!(s.mode, Mode::Hls);
    assert_eq!(s.timeout, Some(Duration::from_secs(20)));
    assert_eq!(s.interval, Some(Duration::from_millis(500)));
    assert!(s.tls && s.insecure);
    assert_eq!(s.force, Some(Force::Live));
}

#[test]
fn go2rtcs_two_remote_spellings() {
    let s = parse("hass://ha.local:8123?entity_id=camera.porch&token=abc%2Fdef").unwrap();
    let Target::Remote { host, port, entity_id, token } = s.target else { panic!("not remote") };
    assert_eq!((host.as_str(), port, entity_id.as_str()), ("ha.local", 8123, "camera.porch"));
    assert_eq!(token.unwrap().expose(), "abc/def");
    // No port: the scheme's own, as go2rtc reads it.
    let Target::Remote { port, .. } = parse("hass://ha.local?entity_id=camera.p&token=t").unwrap().target else {
        panic!()
    };
    assert_eq!(port, 80);
    let Target::Remote { port, .. } = parse("hass://ha.local?entity_id=camera.p&token=t#tls").unwrap().target else {
        panic!()
    };
    assert_eq!(port, 443);
    let Target::Remote { host, port, .. } = parse("hass://[fd00::1]:8123?entity_id=camera.p&token=t").unwrap().target
    else {
        panic!()
    };
    assert_eq!((host.as_str(), port), ("fd00::1", 8123));
    assert_eq!(
        parse("hass://supervisor?entity_id=camera.porch").unwrap().target,
        Target::Supervisor { entity_id: "camera.porch".into() }
    );
}

#[test]
fn every_refusal_is_named_and_none_quotes_the_token() {
    for (raw, needle) in [
        ("hass:", "needs a camera"),
        ("hass:camera.Bad", "valid camera"),
        ("hass:camera.", "valid camera"),
        ("hass:a/b", "cannot contain"),
        ("hass://ha.local?token=SECRET", "entity_id"),
        ("hass://ha.local?entity_id=light.x&token=SECRET", "camera entity"),
        ("hass://user:SECRET@ha.local?entity_id=camera.x", "not as user information"),
        ("hass://ha.local:0?entity_id=camera.x&token=SECRET", "host or port"),
        ("hass://ha local?entity_id=camera.x&token=SECRET", "host or port"),
        ("hass://ha.local?entity_id=camera.x&token=", "token is empty"),
        ("hass://ha.local?entity_id=camera.x&token=%zz", "bad %-escape"),
        ("hass://supervisor?entity_id=camera.x&token=SECRET", "takes no token"),
        ("hass://?entity_id=camera.x", "needs a host"),
        ("hass:camera.x#mode=dash", "#mode"),
        ("hass:camera.x#timeout=0", "#timeout"),
        ("hass:camera.x#interval=5", "#interval"),
        ("hass:camera.x#live#static", "exclude"),
    ] {
        let e = parse(raw).unwrap_err().to_string();
        assert!(e.contains(needle), "{raw}: {e}");
        assert!(!e.contains("SECRET"), "{raw}: {e}");
    }
}

#[test]
fn the_token_never_prints() {
    let s = parse("hass://ha.local?entity_id=camera.x&token=SECRET").unwrap();
    assert!(!format!("{s:?}").contains("SECRET"));
}

#[test]
fn a_name_over_the_cap_and_unknown_options_are_handled() {
    assert!(parse(&format!("hass:{}", "n".repeat(MAX_NAME_CHARS + 1))).is_err());
    assert!(parse("hass:camera.x#video=h264#audio=opus").is_ok());
}
