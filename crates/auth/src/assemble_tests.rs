use oxrtc_core::auth::{AuthRequest, Authorizer, Credentials, Protocol};

use super::*;
use crate::engine::Engine;
use crate::verify::Verifier;

fn yaml(text: &str) -> Value {
    serde_norway::from_str(text).expect("yaml")
}

fn env() -> Environment {
    Environment::default()
}

fn build(text: &str) -> Result<Built, ConfigError> {
    from_root(&yaml(text), &env())
}

fn refusal(text: &str) -> String {
    build(text).expect_err("refused").to_string()
}

const ADMIN: &str = "api: {username: admin, password: pw}\n";

#[test]
fn the_legacy_keys_alone_make_the_users_they_always_were() {
    let built =
        build("api: {username: admin, password: pw, token: tok}\nrtsp: {username: viewer, password: vp}\n").unwrap();
    let names: Vec<_> = built.users.iter().map(|u| (u.name(), u.origin())).collect();
    assert_eq!(names, [("admin", Origin::Legacy), ("token", Origin::Legacy), ("viewer", Origin::Legacy)]);
    assert!(built.warnings.is_empty());
}

#[test]
fn an_open_api_and_a_local_rtsp_are_users_too() {
    let built = from_root(&yaml("api: {allow_unauthenticated: true}\nrtsp: {local_auth: false}\n"), &env()).unwrap();
    assert_eq!(built.users.len(), 2);
    assert!(built.users.iter().all(|u| u.is_any() && u.origin() == Origin::Legacy));
    let credentials = build("api: {allow_unauthenticated: true, username: a, password: b}\n").unwrap();
    assert_eq!(credentials.users.len(), 1, "a password beside the open flag: the password is the user");
}

#[test]
fn explicit_users_come_first_and_the_legacy_ones_after() {
    let built =
        build(&format!("{ADMIN}auth:\n  users:\n    - {{user: alice, pass: x, permissions: [{{action: api}}]}}\n"))
            .unwrap();
    let names: Vec<_> = built.users.iter().map(|u| u.name()).collect();
    assert_eq!(names, ["alice", "admin"]);
}

#[test]
fn a_name_used_twice_is_refused_but_any_may_repeat() {
    let twice = "auth:\n  users:\n    - {user: a, pass: x, permissions: [{action: api}]}\n    - {user: a, pass: y}\n";
    assert_eq!(refusal(twice), "auth.users[1]: the user name is used twice");
    let legacy = format!("{ADMIN}auth:\n  users:\n    - {{user: admin, pass: y}}\n");
    assert!(refusal(&legacy).starts_with("auth.users: a user is named like the one a legacy key"));
    let anys = format!(
        "{ADMIN}auth:\n  users:\n    - {{user: any, ips: [127.0.0.1], permissions: [{{action: read}}]}}\n    - {{user: any, ips: ['::1'], permissions: [{{action: read}}]}}\n"
    );
    assert!(build(&anys).is_ok());
}

#[test]
fn an_anonymous_user_may_read_and_play_back_and_nothing_else_unless_allowed() {
    let any = |action: &str, ips: &str, allow: bool| {
        format!(
            "{ADMIN}auth:\n  allow_anonymous: {allow}\n  users:\n    - {{user: any, ips: {ips}, permissions: [{{action: {action}}}]}}\n"
        )
    };
    for action in ["read", "playback"] {
        assert!(build(&any(action, "[]", false)).is_ok(), "{action}");
    }
    for action in ["publish", "api", "streams", "config", "talk", "record", "metrics", "pprof"] {
        let message = refusal(&any(action, "[]", false));
        assert!(
            message.starts_with("auth.users[0]: an anonymous user") && message.contains(action),
            "{action}: {message}"
        );
        assert!(build(&any(action, "[]", true)).is_ok(), "{action} with allow_anonymous");
    }
    assert!(
        build(&any("metrics", "[127.0.0.1, '::1']", false)).is_ok(),
        "MediaMTX's default, with the ips written out"
    );
    assert!(build(&any("pprof", "[127.0.0.1]", false)).is_ok());
}

#[test]
fn any_with_api_is_refused_beyond_loopback_even_with_ips() {
    let text =
        format!("{ADMIN}auth:\n  users:\n    - {{user: any, ips: [127.0.0.1], permissions: [{{action: api}}]}}\n");
    assert!(from_root(&yaml(&text), &env()).is_ok());
    let beyond = Environment { api_beyond_loopback: true, ..Environment::default() };
    let message = from_root(&yaml(&text), &beyond).unwrap_err().to_string();
    assert!(message.starts_with("auth.users[0]: `any` holds `api` and the API listens beyond loopback"), "{message}");
    let allowed = text.replace("auth:\n", "auth:\n  allow_anonymous: true\n");
    assert!(from_root(&yaml(&allowed), &beyond).is_ok());
}

#[test]
fn no_user_able_to_do_api_is_refused_unless_the_api_is_open_on_purpose() {
    let no_api = "auth:\n  users:\n    - {user: alice, pass: x, permissions: [{action: read}]}\n";
    assert!(refusal(no_api).starts_with("auth.users: no user can do `api`"));
    let open = Environment { api_allow_unauthenticated: true, ..Environment::default() };
    assert!(from_root(&yaml(no_api), &open).is_ok());
    assert!(build(&format!("{no_api}api: {{token: t}}\n")).is_ok(), "the token is a user with api");
    let jwt = "auth:\n  method: jwt\n  jwt: {jwks: 'https://idp.lan/jwks'}\n";
    assert!(build(jwt).is_ok(), "tokens carry their own permissions");
    assert!(refusal("{}").starts_with("auth.users: no user can do `api`"), "no key at all");
}

#[test]
fn the_refusals_of_the_pieces_name_the_user() {
    let user = |body: &str| format!("{ADMIN}auth:\n  users:\n    - {{user: bob, {body}}}\n");
    assert!(
        refusal(&user("pass: x, permissions: [{action: read, path: '~('}]"))
            .starts_with("auth.users[0]: permissions: entry 0: path: invalid regular expression")
    );
    assert!(
        refusal(&user("pass: x, roles: [ghost]")).starts_with("auth.users[0]: roles: entry 0 names no defined role")
    );
    assert!(refusal(&user("pass: x, permissions: [{action: metrics, path: cam1}]")).contains("names no stream"));
    assert!(refusal(&user("permissions: [{action: read}]")).contains("`pass`, or `proxy_only: true`"));
    assert!(refusal(&user("pass: 'sha256:short'")).starts_with("auth.users[0]: pass: "));
    let hungry = "$argon2id$v=19$m=1048576,t=1,p=1$c29tZXNhbHQ$aGFzaGhhc2hoYXNoaGFzaGhhc2hoYXNo";
    let message = refusal(&user(&format!("pass: '{hungry}'")));
    assert!(message.starts_with("auth.users[0]: pass: ") && !message.contains(hungry), "{message}");
    let raised =
        format!("{ADMIN}auth:\n  argon2_max_memory_kib: 2097152\n  users:\n    - {{user: bob, pass: '{hungry}'}}\n");
    assert!(build(&raised).is_ok(), "the bound is the operator's to raise");
}

#[test]
fn a_sha256_password_is_warned_about_by_user_name_only() {
    let line = crate::hashing::sha256_line("pw").unwrap();
    let built = build(&format!("{ADMIN}auth:\n  users:\n    - {{user: bob, pass: '{line}'}}\n")).unwrap();
    assert_eq!(built.warnings.len(), 1);
    assert!(built.warnings[0].contains("user bob") && !built.warnings[0].contains(&line));
}

#[tokio::test]
async fn the_built_users_drive_the_engine_the_way_the_file_reads() {
    let text = r#"
api: {username: admin, password: adminpw}
auth:
  roles:
    viewer: [{action: read, except: [secret]}, {action: playback}]
  users:
    - {user: alice, pass: alicepw, roles: [viewer], ips: [192.168.1.0/24]}
    - {user: any, permissions: [{action: read, path: "~^public"}]}
"#;
    let built = build(text).unwrap();
    let engine = Engine::new(built.users, Verifier::new(2, std::time::Duration::from_millis(200)), Options::default());
    let ip = |s: &str| s.parse().unwrap();
    let ask = |action, path, from: &str, credentials| {
        let mut request = AuthRequest::new(action, path, Protocol::Hls, ip(from)).with_credentials(credentials);
        request.peer_is_loopback = false;
        request
    };
    let pw = |user: &str, pass: &str| Credentials::Password { user: user.into(), pass: pass.into() };
    let ok = |request: AuthRequest<'static>| {
        let engine = &engine;
        async move { engine.authorize(&request).await.is_ok() }
    };
    assert!(ok(ask(Action::Read, "cam1", "192.168.1.9", pw("alice", "alicepw"))).await);
    assert!(!ok(ask(Action::Read, "secret", "192.168.1.9", pw("alice", "alicepw"))).await);
    assert!(!ok(ask(Action::Read, "cam1", "10.0.0.9", pw("alice", "alicepw"))).await);
    assert!(ok(ask(Action::Read, "public-lobby", "10.0.0.9", Credentials::None)).await);
    assert!(!ok(ask(Action::Read, "private", "10.0.0.9", Credentials::None)).await);
    assert!(ok(ask(Action::Api, "", "10.0.0.9", pw("admin", "adminpw"))).await);
    assert!(!ok(ask(Action::Api, "", "10.0.0.9", pw("alice", "alicepw"))).await);
}

#[test]
fn the_environment_is_read_from_the_api_keys() {
    let env = |text: &str| Environment::from_root(&yaml(text), None);
    assert!(env("api: {allow_unauthenticated: true}").api_allow_unauthenticated);
    for listen in [":1984", "0.0.0.0:1984", "192.168.1.5:1984", "[::]:1984", "example.org:80"] {
        assert!(env(&format!("api: {{listen: '{listen}'}}")).api_beyond_loopback, "{listen}");
    }
    for listen in ["127.0.0.1:1984", "localhost:1984", "[::1]:1984", "127.0.0.2:80"] {
        assert!(!env(&format!("api: {{listen: '{listen}'}}")).api_beyond_loopback, "{listen}");
    }
    assert!(!env("{}").api_beyond_loopback);
}

#[test]
fn a_text_that_is_not_yaml_is_refused_without_quoting_it() {
    let message = from_text("{secret: [unclosed", None).unwrap_err().to_string();
    assert_eq!(message, "the file: is not valid YAML");
}
