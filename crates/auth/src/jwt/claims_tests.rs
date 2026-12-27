use super::*;

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn policy() -> Policy {
    Policy {
        issuer: None,
        audience: None,
        leeway: Duration::from_secs(30),
        require_exp: false,
        claim_keys: vec!["oxrtc_permissions".into(), "mediamtx_permissions".into()],
    }
}

const RULES: &str = r#""oxrtc_permissions":[{"action":"read","path":""}]"#;

fn read_at(payload: &str, policy: &Policy) -> Result<Identity, ClaimsError> {
    read(payload.as_bytes(), policy, now())
}

fn payload(extra: &str) -> String {
    format!("{{{RULES}{}{extra}}}", if extra.is_empty() { "" } else { "," })
}

#[test]
fn a_minimal_token_names_its_user_its_end_and_its_rules() {
    let who = read_at(&format!(r#"{{"sub":"alice","exp":1900000000,{RULES}}}"#), &policy()).unwrap();
    assert_eq!(who.user, "alice");
    assert_eq!(who.expires_at, Some(UNIX_EPOCH + Duration::from_secs(1_900_000_000)));
    assert_eq!(
        who.permissions,
        [Permission { action: "read".into(), paths: vec![String::new()], except: vec![], protocols: vec![] }]
    );
    assert!(who.networks.is_empty());
}

#[test]
fn a_token_without_a_sub_is_the_jwt_user() {
    assert_eq!(read_at(&payload(""), &policy()).unwrap().user, ANONYMOUS_SUBJECT);
    assert_eq!(read_at(&payload(r#""sub":"""#), &policy()).unwrap().user, ANONYMOUS_SUBJECT);
    assert_eq!(read_at(&payload(r#""sub":null"#), &policy()).unwrap().user, ANONYMOUS_SUBJECT);
}

#[test]
fn a_sub_with_control_characters_or_too_long_is_refused() {
    assert_eq!(read_at(&payload(r#""sub":"a\nb""#), &policy()).unwrap_err(), ClaimsError::Invalid("sub"));
    let long = format!(r#""sub":"{}""#, "x".repeat(MAX_SUBJECT_BYTES + 1));
    assert_eq!(read_at(&payload(&long), &policy()).unwrap_err(), ClaimsError::Invalid("sub"));
    assert_eq!(read_at(&payload(r#""sub":5"#), &policy()).unwrap_err(), ClaimsError::Invalid("sub"));
}

#[test]
fn exp_ends_the_token_with_the_leeway() {
    let now_secs = 1_800_000_000u64;
    let with = |exp: u64| read_at(&payload(&format!(r#""exp":{exp}"#)), &policy());
    assert!(with(now_secs + 1).is_ok());
    assert!(with(now_secs - 29).is_ok(), "30 s of leeway");
    assert_eq!(with(now_secs - 30).unwrap_err(), ClaimsError::Expired);
    assert_eq!(with(now_secs - 3600).unwrap_err(), ClaimsError::Expired);
    let strict = Policy { leeway: Duration::ZERO, ..policy() };
    assert_eq!(read_at(&payload(&format!(r#""exp":{now_secs}"#)), &strict).unwrap_err(), ClaimsError::Expired);
}

#[test]
fn nbf_and_iat_in_the_future_are_refused_beyond_the_leeway() {
    let now_secs = 1_800_000_000u64;
    let nbf = |at: u64| read_at(&payload(&format!(r#""nbf":{at}"#)), &policy());
    assert!(nbf(now_secs + 30).is_ok());
    assert_eq!(nbf(now_secs + 31).unwrap_err(), ClaimsError::NotYetValid);
    let iat = |at: u64| read_at(&payload(&format!(r#""iat":{at}"#)), &policy());
    assert!(iat(now_secs).is_ok());
    assert_eq!(iat(now_secs + 3600).unwrap_err(), ClaimsError::IssuedInTheFuture);
}

#[test]
fn a_fractional_date_is_read_and_a_string_or_absurd_one_is_not() {
    assert!(read_at(&payload(r#""exp":1900000000.5"#), &policy()).is_ok());
    for bad in [r#""exp":"1900000000""#, r#""exp":true"#, r#""exp":[1]"#, r#""exp":1e30"#, r#""exp":1e13"#] {
        assert_eq!(read_at(&payload(bad), &policy()).unwrap_err(), ClaimsError::Invalid("exp"), "{bad}");
    }
    assert!(read_at(&payload(r#""exp":null"#), &policy()).is_ok());
}

#[test]
fn a_negative_exp_is_long_expired_not_a_crash() {
    assert_eq!(read_at(&payload(r#""exp":-5"#), &policy()).unwrap_err(), ClaimsError::Expired);
}

#[test]
fn require_exp_refuses_a_token_that_never_ends() {
    let strict = Policy { require_exp: true, ..policy() };
    assert_eq!(read_at(&payload(""), &strict).unwrap_err(), ClaimsError::ExpMissing);
    assert!(read_at(&payload(r#""exp":1900000000"#), &strict).is_ok());
    assert!(read_at(&payload(""), &policy()).is_ok());
}

#[test]
fn the_issuer_must_match_exactly_when_configured() {
    let wants = Policy { issuer: Some("https://idp.example".into()), ..policy() };
    assert!(read_at(&payload(r#""iss":"https://idp.example""#), &wants).is_ok());
    for bad in
        [r#""iss":"https://idp.example/""#, r#""iss":"HTTPS://IDP.EXAMPLE""#, r#""iss":["https://idp.example"]"#, ""]
    {
        assert!(read_at(&payload(bad), &wants).is_err(), "{bad}");
    }
    assert_eq!(read_at(&payload(r#""iss":"x""#), &wants).unwrap_err(), ClaimsError::Issuer);
    assert!(read_at(&payload(r#""iss":"anything""#), &policy()).is_ok());
}

#[test]
fn the_audience_may_be_a_string_or_a_list() {
    let wants = Policy { audience: Some("oxrtc".into()), ..policy() };
    assert!(read_at(&payload(r#""aud":"oxrtc""#), &wants).is_ok());
    assert!(read_at(&payload(r#""aud":["a","oxrtc"]"#), &wants).is_ok());
    for bad in [r#""aud":"other""#, r#""aud":[]"#, r#""aud":["Oxrtc"]"#, ""] {
        assert_eq!(read_at(&payload(bad), &wants).unwrap_err(), ClaimsError::Audience, "{bad}");
    }
    assert_eq!(read_at(&payload(r#""aud":[1]"#), &policy()).unwrap_err(), ClaimsError::Invalid("aud"));
    assert_eq!(read_at(&payload(r#""aud":{"a":1}"#), &policy()).unwrap_err(), ClaimsError::Invalid("aud"));
}

#[test]
fn a_repeated_claim_is_refused_whatever_it_says() {
    assert!(matches!(
        read_at(&payload(r#""exp":1900000000,"exp":1"#), &policy()),
        Err(ClaimsError::Payload(JsonError::DuplicateKey))
    ));
    assert!(matches!(
        read_at(&payload(r#""exp":1,"exp":1900000000"#), &policy()),
        Err(ClaimsError::Payload(JsonError::DuplicateKey))
    ));
    let twice = r#"{"oxrtc_permissions":[{"action":"read","action":"api"}]}"#;
    assert!(matches!(read_at(twice, &policy()), Err(ClaimsError::Payload(JsonError::DuplicateKey))));
}

#[test]
fn the_payload_must_be_one_object() {
    for bad in ["[]", "1", "\"x\"", "null", "", "{}{}", "{"] {
        assert!(matches!(read_at(bad, &policy()), Err(ClaimsError::Payload(_))), "{bad}");
    }
}

#[test]
fn the_permissions_claim_is_found_under_the_first_name_present() {
    let both = r#"{"mediamtx_permissions":[{"action":"api"}],"oxrtc_permissions":[{"action":"read"}]}"#;
    assert_eq!(read_at(both, &policy()).unwrap().permissions[0].action, "read");
    let mtx_only = r#"{"mediamtx_permissions":[{"action":"api"}]}"#;
    assert_eq!(read_at(mtx_only, &policy()).unwrap().permissions[0].action, "api");
    assert_eq!(read_at("{}", &policy()).unwrap_err(), ClaimsError::PermissionsMissing("oxrtc_permissions".into()));
    assert_eq!(read_at("{}", &policy()).unwrap_err().to_string(), "claim 'oxrtc_permissions' not found inside JWT");
}

#[test]
fn a_permissions_claim_written_as_a_json_string_is_read() {
    let text = r#"{"oxrtc_permissions":"[{\"action\":\"publish\",\"path\":\"cam1\"}]"}"#;
    let who = read_at(text, &policy()).unwrap();
    assert_eq!(who.permissions[0].action, "publish");
    assert_eq!(who.permissions[0].paths, ["cam1"]);
    for bad in [
        r#"{"oxrtc_permissions":"not json"}"#,
        r#"{"oxrtc_permissions":"{\"action\":\"read\"}"}"#,
        r#"{"oxrtc_permissions":"\"[]\""}"#,
        r#"{"oxrtc_permissions":"[{\"action\":\"read\",\"action\":\"api\"}]"}"#,
        r#"{"oxrtc_permissions":{"action":"read"}}"#,
        r#"{"oxrtc_permissions":5}"#,
        r#"{"oxrtc_permissions":null}"#,
    ] {
        assert!(read_at(bad, &policy()).is_err(), "{bad}");
    }
}

#[test]
fn oxrtcs_own_fields_are_read() {
    let text = r#"{"oxrtc_permissions":[{"action":"read","path":["cam*","~^lobby"],"except":"cam9","protocols":["rtsp","hls"]}]}"#;
    let rule = read_at(text, &policy()).unwrap().permissions.remove(0);
    assert_eq!(rule.paths, ["cam*", "~^lobby"]);
    assert_eq!(rule.except, ["cam9"]);
    assert_eq!(rule.protocols, ["rtsp", "hls"]);
}

#[test]
fn every_action_and_protocol_name_is_accepted_and_nothing_else() {
    for action in ACTIONS {
        assert!(
            read_at(&format!(r#"{{"oxrtc_permissions":[{{"action":"{action}"}}]}}"#), &policy()).is_ok(),
            "{action}"
        );
    }
    for protocol in PROTOCOLS {
        let text = format!(r#"{{"oxrtc_permissions":[{{"action":"read","protocols":["{protocol}"]}}]}}"#);
        assert!(read_at(&text, &policy()).is_ok(), "{protocol}");
    }
    for bad in [
        r#"{"action":"Read"}"#,
        r#"{"action":"explode"}"#,
        r#"{"action":""}"#,
        r#"{"action":["read"]}"#,
        r#"{}"#,
        r#"{"action":"read","paht":"x"}"#,
        r#"{"action":"read","path":[]}"#,
        r#"{"action":"read","path":5}"#,
        r#"{"action":"read","except":""}"#,
        r#"{"action":"read","protocols":[]}"#,
        r#"{"action":"read","protocols":["ftp"]}"#,
        r#"{"action":"read","path":"a\u0000b"}"#,
        "\"read\"",
    ] {
        let text = format!(r#"{{"oxrtc_permissions":[{bad}]}}"#);
        assert!(matches!(read_at(&text, &policy()), Err(ClaimsError::Permissions(_))), "{bad}");
    }
}

#[test]
fn the_bounds_on_rules_and_patterns_hold() {
    let rule = r#"{"action":"read"}"#;
    let many = |n: usize| format!(r#"{{"oxrtc_permissions":[{}]}}"#, vec![rule; n].join(","));
    assert!(read_at(&many(MAX_PERMISSIONS), &policy()).is_ok());
    assert!(read_at(&many(MAX_PERMISSIONS + 1), &policy()).is_err());
    let pattern = |n: usize| format!(r#"{{"oxrtc_permissions":[{{"action":"read","path":"{}"}}]}}"#, "a".repeat(n));
    assert!(read_at(&pattern(MAX_PATTERN_BYTES), &policy()).is_ok());
    assert!(read_at(&pattern(MAX_PATTERN_BYTES + 1), &policy()).is_err());
    let list =
        |n: usize| format!(r#"{{"oxrtc_permissions":[{{"action":"read","path":[{}]}}]}}"#, vec![r#""a""#; n].join(","));
    assert!(read_at(&list(MAX_LIST), &policy()).is_ok());
    assert!(read_at(&list(MAX_LIST + 1), &policy()).is_err());
}

#[test]
fn a_token_may_be_bound_to_networks() {
    let bound = |ips: &str| format!(r#"{{{RULES},"oxrtc_ips":{ips}}}"#);
    let who = read_at(&bound(r#"["192.168.1.0/24","10.0.0.7","fd00::/8","::1"]"#), &policy()).unwrap();
    assert_eq!(who.networks, ["192.168.1.0/24", "10.0.0.7", "fd00::/8", "::1"]);
    assert_eq!(read_at(&bound(r#""10.0.0.7""#), &policy()).unwrap().networks, ["10.0.0.7"]);
    for bad in [
        r#"[]"#,
        r#"[""]"#,
        r#"["10.0.0.0/33"]"#,
        r#"["::/129"]"#,
        r#"["10.0.0.0/"]"#,
        r#"["10.0.0.0/-1"]"#,
        r#"["10.0.0.0/a"]"#,
        r#"["host.example"]"#,
        r#"[5]"#,
        r#"{"a":1}"#,
        r#"["1.2.3"]"#,
    ] {
        assert!(read_at(&bound(bad), &policy()).is_err(), "{bad}");
    }
}
