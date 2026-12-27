use super::*;

fn yaml(text: &str) -> Value {
    serde_norway::from_str(text).expect("yaml")
}

fn section(text: &str) -> Result<AuthSection, ConfigError> {
    AuthSection::parse(&yaml(text))
}

fn refusal(text: &str) -> String {
    section(text).expect_err("refused").to_string()
}

#[test]
fn an_empty_section_is_the_internal_method_with_no_user() {
    let section = section("{}").unwrap();
    assert_eq!(section, AuthSection::default());
    assert_eq!(section.methods, [Method::Internal]);
    assert_eq!((section.argon2_max_memory_kib, section.allow_anonymous), (65536, false));
}

#[test]
fn the_documented_example_is_read() {
    let section = section(
        r#"
method: [internal]
users:
  - user: alice
    pass: "argon2:$argon2id$v=19$m=64,t=1,p=1$c29tZXNhbHQ$aGFzaA"
    ips: [192.168.1.0/24, "::1"]
    roles: [viewer]
    permissions:
      - action: read
        path: cam1
        except: [cam9]
        protocols: [rtsp, hls]
  - user: any
    permissions: [{action: read, path: ""}]
roles:
  viewer: [{action: read}, {action: playback}]
users_file: users.yaml
allow_anonymous: true
argon2_max_memory_kib: 32768
cache_ttl_s: 60
trusted_proxies: [127.0.0.1/32]
fail: {max_per_address: 5}
query_token: [rtsp, rtmp]
"#,
    )
    .unwrap();
    assert_eq!(section.users.len(), 2);
    let alice = &section.users[0];
    assert_eq!(
        (alice.user.as_str(), alice.ips.len(), alice.roles.as_slice()),
        ("alice", 2, ["viewer".to_owned()].as_slice())
    );
    assert_eq!(
        alice.permissions[0],
        PermissionSpec {
            action: "read".into(),
            path: vec!["cam1".into()],
            except: vec!["cam9".into()],
            protocols: vec!["rtsp".into(), "hls".into()],
        }
    );
    assert_eq!(section.users[1].pass, None);
    assert_eq!(section.roles["viewer"].len(), 2);
    assert_eq!(section.users_file.as_deref(), Some("users.yaml"));
    assert!(section.allow_anonymous);
    assert_eq!(section.argon2_max_memory_kib, 32768);
    assert_eq!(section.trusted_proxies.as_slice().len(), 1);
    assert!(section.other.contains_key("fail") && section.other.contains_key("query_token"));
}

#[test]
fn a_path_may_be_one_text_a_list_or_nothing() {
    let section = section("users: [{user: any, permissions: [{action: read}, {action: read, path: a}, {action: read, path: [a, b]}, {action: read, path: \"\"}]}]").unwrap();
    let paths: Vec<_> = section.users[0].permissions.iter().map(|p| p.path.clone()).collect();
    assert_eq!(paths, [vec![], vec!["a".to_owned()], vec!["a".to_owned(), "b".to_owned()], vec![String::new()]]);
}

#[test]
fn every_refusal_names_the_key_and_never_the_value() {
    let table: &[(&str, &str)] = &[
        ("[]", "auth: must be a mapping"),
        ("{usres: []}", "auth.usres: unknown key"),
        ("{users: x}", "auth.users: must be a list"),
        ("{users: [x]}", "auth.users[0]: must be a mapping"),
        ("{users: [{pass: x}]}", "auth.users[0].user: is required"),
        ("{users: [{user: a, sudo: true}]}", "auth.users[0].sudo: unknown key"),
        ("{users: [{user: a, pass: 5}]}", "auth.users[0].pass: must be text"),
        ("{users: [{user: a, proxy_only: yes please}]}", "auth.users[0].proxy_only: must be true or false"),
        ("{users: [{user: a, permissions: x}]}", "auth.users[0].permissions: must be a list"),
        ("{users: [{user: a, permissions: [{path: x}]}]}", "auth.users[0].permissions[0].action: is required"),
        (
            "{users: [{user: a, permissions: [{action: read, depth: 1}]}]}",
            "auth.users[0].permissions[0].depth: unknown key",
        ),
        ("{method: ldap}", "auth.method[0]: must be internal, http or jwt"),
        ("{method: [internal, internal]}", "auth.method[1]: is named twice"),
        ("{method: []}", "auth.method: names no method"),
        ("{method: http}", "auth.http.url: is required by method http"),
        ("{method: jwt}", "auth.jwt: method jwt needs"),
        ("{roles: {a: x}}", "auth.roles.a: must be a list"),
        ("{roles: [a]}", "auth.roles: must be a mapping"),
        ("{allow_anonymous: maybe}", "auth.allow_anonymous: must be true or false"),
        ("{argon2_max_memory_kib: 4}", "auth.argon2_max_memory_kib: must be from 8 to 4194304"),
        ("{argon2_max_memory_kib: lots}", "auth.argon2_max_memory_kib: must be a whole number"),
        ("{cache_ttl_s: 7200}", "auth.cache_ttl_s: must be from 0 to 3600"),
        ("{trusted_proxies: [10.0.0.0/8, oops]}", "auth.trusted_proxies[1]"),
        ("{fail: 5}", "auth.fail: must be a mapping"),
    ];
    for (text, expected) in table {
        let message = refusal(text);
        assert!(message.starts_with(expected), "{text}: {message}");
    }
    let message = refusal("{users: [{user: alice, pass: 5, ips: [secretvalue]}]}");
    assert!(!message.contains("alice") && !message.contains("secretvalue"), "{message}");
}

#[test]
fn a_user_list_is_bounded() {
    let many: String = (0..MAX_USERS + 1).map(|i| format!("- {{user: u{i}, pass: p}}\n")).collect();
    assert!(refusal(&format!("users:\n{many}")).starts_with("auth.users: holds more than 256"));
    let ok: String = (0..MAX_USERS).map(|i| format!("- {{user: u{i}, pass: p}}\n")).collect();
    assert_eq!(section(&format!("users:\n{ok}")).unwrap().users.len(), MAX_USERS);
}

#[test]
fn mediamtx_s_spellings_at_the_top_of_the_file_are_the_keys_they_name() {
    let root = yaml(
        r#"
authMethod: internal
authInternalUsers:
  - user: any
    pass: ""
    ips: []
    permissions:
      - action: publish
      - action: read
        path: "~^cam"
logLevel: info
"#,
    );
    let section = AuthSection::from_root(&root).unwrap().unwrap();
    assert_eq!(section.methods, [Method::Internal]);
    assert_eq!(section.users.len(), 1);
    assert_eq!(section.users[0].pass, None, "an empty pass is none: `any` takes no password");
    assert_eq!(section.users[0].permissions[1].path, ["~^cam"]);
}

#[test]
fn mediamtx_s_http_and_jwt_keys_land_in_their_sections() {
    let root = yaml(
        r#"
authMethod: http
authHTTPAddress: https://auth.lan/check
authHTTPFingerprint: "AB:CD"
authHTTPExclude: [{action: api}]
"#,
    );
    let section = AuthSection::from_root(&root).unwrap().unwrap();
    let http = section.other["http"].as_mapping().unwrap();
    assert_eq!(http.get("url").and_then(Value::as_str), Some("https://auth.lan/check"));
    assert!(http.contains_key("fingerprint") && http.contains_key("exclude"));
    let jwt = yaml("{authMethod: jwt, authJWTJWKS: 'https://idp.lan/jwks', authJWTClaimKey: perms, authJWTIssuer: me}");
    let section = AuthSection::from_root(&jwt).unwrap().unwrap();
    let jwt = section.other["jwt"].as_mapping().unwrap();
    assert_eq!(jwt.get("jwks").and_then(Value::as_str), Some("https://idp.lan/jwks"));
    assert_eq!(jwt.get("claim_key").and_then(Value::as_str), Some("perms"));
    assert_eq!(jwt.get("issuer").and_then(Value::as_str), Some("me"));
}

#[test]
fn both_spellings_in_one_file_are_refused_and_no_section_is_none() {
    let both = yaml("{auth: {method: internal}, authMethod: internal}");
    let error = AuthSection::from_root(&both).unwrap_err().to_string();
    assert_eq!(error, "auth: authMethod is MediaMTX's spelling of an auth key: use one spelling");
    assert_eq!(AuthSection::from_root(&yaml("{api: {listen: ':1984'}}")).unwrap(), None);
    assert_eq!(AuthSection::from_root(&yaml("[]")).unwrap(), None);
}

#[test]
fn a_method_list_is_tried_in_order() {
    let section = section("{method: [jwt, internal], jwt: {secret: abcdefghijklmnopqrstuvwxyz0123456789}}").unwrap();
    assert_eq!(section.methods, [Method::Jwt, Method::Internal]);
    assert!(self::section("{method: jwt, jwt: {issuer_discovery: true}}").is_ok());
}
