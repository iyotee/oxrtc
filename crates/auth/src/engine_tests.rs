use std::net::IpAddr;

use oxrtc_core::auth::{DigestAlgorithm, DigestResponse};

use super::*;
use crate::pattern::RegexBudget;
use crate::permission::PermissionSpec;
use crate::user::{Origin, Roles, UserSpec};

fn perm(action: &str, path: &str) -> PermissionSpec {
    PermissionSpec { action: action.into(), path: vec![path.into()], ..PermissionSpec::default() }
}

fn user(name: &str, pass: Option<&str>, ips: &[&str], permissions: Vec<PermissionSpec>) -> User {
    let spec = UserSpec {
        user: name.into(),
        pass: pass.map(str::to_owned),
        ips: ips.iter().map(|s| (*s).to_owned()).collect(),
        permissions,
        ..UserSpec::default()
    };
    spec.build(&Roles::new(), &Options::default(), &mut RegexBudget::new(), Origin::Config).expect("a user")
}

fn engine(users: Vec<User>) -> Engine {
    Engine::new(users, Verifier::new(2, Duration::from_millis(200)), Options::default())
}

fn ip(text: &str) -> IpAddr {
    text.parse().expect("an address")
}

fn request(
    action: Action,
    path: &'static str,
    protocol: Protocol,
    from: &str,
    credentials: Credentials,
) -> AuthRequest<'static> {
    AuthRequest::new(action, path, protocol, ip(from)).with_credentials(credentials)
}

fn password(user: &str, pass: &str) -> Credentials {
    Credentials::Password { user: user.into(), pass: pass.into() }
}

async fn allowed(engine: &Engine, request: &AuthRequest<'_>) -> bool {
    engine.authorize(request).await.is_ok()
}

#[tokio::test]
async fn a_user_with_the_right_password_gets_a_grant_for_what_it_may_do() {
    let engine = engine(vec![user("alice", Some("pw"), &[], vec![perm("read", "cam1")])]);
    let ask = request(Action::Read, "cam1", Protocol::Hls, "10.0.0.5", password("alice", "pw"));
    let grant = engine.authorize(&ask).await.expect("granted");
    assert_eq!(&*grant.user, "alice");
    assert!(
        grant.allows(Action::Read, "cam1")
            && !grant.allows(Action::Read, "cam2")
            && !grant.allows(Action::Publish, "cam1")
    );
    assert_eq!(grant.actions(), [Action::Read]);
    assert!(grant.expires_at.is_none());
}

#[tokio::test]
async fn a_wrong_password_a_wrong_user_a_wrong_stream_and_a_wrong_action_are_one_refusal() {
    let engine = engine(vec![user("alice", Some("pw"), &[], vec![perm("read", "cam1")])]);
    let cases = [
        request(Action::Read, "cam1", Protocol::Hls, "10.0.0.5", password("alice", "nope")),
        request(Action::Read, "cam1", Protocol::Hls, "10.0.0.5", password("mallory", "pw")),
        request(Action::Read, "cam2", Protocol::Hls, "10.0.0.5", password("alice", "pw")),
        request(Action::Publish, "cam1", Protocol::Hls, "10.0.0.5", password("alice", "pw")),
    ];
    for ask in &cases {
        let denied = engine.authorize(ask).await.expect_err("refused");
        assert_eq!(
            (denied.kind, denied.ask_credentials, denied.pause),
            (DenyKind::Credentials, false, oxrtc_core::auth::REFUSAL_PAUSE)
        );
        assert_eq!(denied.detail, "no user fits", "the same words whatever the reason");
    }
}

#[tokio::test]
async fn no_credential_asks_for_one_when_one_could_pass_and_counts_nothing() {
    let engine = engine(vec![user("alice", Some("pw"), &[], vec![perm("read", "cam1")])]);
    let denied = engine
        .authorize(&request(Action::Read, "cam1", Protocol::Rtsp, "10.0.0.5", Credentials::None))
        .await
        .unwrap_err();
    assert!(denied.ask_credentials && denied.pause.is_zero() && denied.kind == DenyKind::Credentials);
    // Nothing could make this pass: no ask, no pause.
    let hopeless = engine
        .authorize(&request(Action::Publish, "cam1", Protocol::Rtsp, "10.0.0.5", Credentials::None))
        .await
        .unwrap_err();
    assert!(!hopeless.ask_credentials && hopeless.pause.is_zero());
}

#[tokio::test]
async fn the_address_is_checked_first_and_an_empty_list_is_any_address() {
    let engine = engine(vec![
        user("dave", Some("pw"), &["192.168.1.0/24", "::1"], vec![perm("read", "")]),
        user("erin", Some("pw"), &[], vec![perm("playback", "")]),
    ]);
    let read = |from: &str| request(Action::Read, "x", Protocol::Hls, from, password("dave", "pw"));
    assert!(allowed(&engine, &read("192.168.1.9")).await);
    assert!(allowed(&engine, &read("::ffff:192.168.1.9")).await, "a mapped peer is its IPv4 address");
    assert!(allowed(&engine, &read("::1")).await);
    assert!(!allowed(&engine, &read("192.168.2.9")).await);
    assert!(allowed(&engine, &request(Action::Playback, "x", Protocol::Hls, "8.8.8.8", password("erin", "pw"))).await);
}

#[tokio::test]
async fn any_lets_everyone_through_and_a_wrong_password_does_not_matter() {
    let engine = engine(vec![user("any", None, &[], vec![perm("read", "cam1")])]);
    for credentials in [Credentials::None, password("who", "ever"), Credentials::Token("t".into())] {
        let grant = engine
            .authorize(&request(Action::Read, "cam1", Protocol::Rtsp, "203.0.113.9", credentials))
            .await
            .expect("granted");
        assert_eq!(&*grant.user, "anonymous");
    }
    assert!(!allowed(&engine, &request(Action::Read, "cam2", Protocol::Rtsp, "203.0.113.9", Credentials::None)).await);
}

#[tokio::test]
async fn any_of_the_users_that_fits_is_enough_and_the_first_one_that_fits_names_the_grant() {
    let engine = engine(vec![
        user("alice", Some("one"), &[], vec![perm("read", "cam1")]),
        user("alice", Some("two"), &[], vec![perm("read", "cam2")]),
    ]);
    let first = engine
        .authorize(&request(Action::Read, "cam1", Protocol::Hls, "10.0.0.1", password("alice", "one")))
        .await
        .unwrap();
    assert!(first.allows(Action::Read, "cam1") && !first.allows(Action::Read, "cam2"));
    assert!(
        allowed(&engine, &request(Action::Read, "cam2", Protocol::Hls, "10.0.0.1", password("alice", "two"))).await,
        "two users with one name"
    );
    assert!(
        !allowed(&engine, &request(Action::Read, "cam2", Protocol::Hls, "10.0.0.1", password("alice", "one"))).await
    );
}

#[tokio::test]
async fn a_bearer_user_colon_password_is_read_as_a_password() {
    let engine = engine(vec![user("alice", Some("pw"), &[], vec![perm("publish", "live")])]);
    let bearer =
        |text: &str| request(Action::Publish, "live", Protocol::Rtmp, "10.0.0.5", Credentials::Token(text.into()));
    assert!(allowed(&engine, &bearer("alice:pw")).await);
    assert!(!allowed(&engine, &bearer("alice:no")).await);
    assert!(!allowed(&engine, &bearer("pw")).await, "a bare token is not a password");
}

#[tokio::test]
async fn a_token_user_is_reached_by_its_token_only() {
    let token = crate::legacy::api_token("tok-1").unwrap();
    let engine = engine(vec![token]);
    let ask = |c| request(Action::Api, "", Protocol::Http, "10.0.0.5", c);
    assert!(allowed(&engine, &ask(Credentials::Token("tok-1".into()))).await);
    assert!(!allowed(&engine, &ask(Credentials::Token("tok-2".into()))).await);
    assert!(!allowed(&engine, &ask(password("token", "tok-1"))).await);
    assert!(engine.challenge(Protocol::Http).bearer);
}

#[tokio::test]
async fn a_user_a_proxy_names_has_no_password_and_only_a_trusted_peer_may_name_it() {
    let spec =
        UserSpec { user: "carol".into(), proxy_only: true, permissions: vec![perm("read", "")], ..UserSpec::default() };
    let carol = spec.build(&Roles::new(), &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap();
    let engine = engine(vec![carol]);
    let mut ask = request(Action::Read, "x", Protocol::Http, "10.0.0.5", Credentials::ProxyUser("carol".into()));
    assert!(!allowed(&engine, &ask).await, "the peer is not a trusted proxy");
    ask.peer_trusted_proxy = true;
    assert!(allowed(&engine, &ask).await);
    ask.credentials = Credentials::ProxyUser("mallory".into());
    assert!(!allowed(&engine, &ask).await);
    ask.credentials = password("carol", "");
    assert!(!allowed(&engine, &ask).await, "no password reaches it");
}

#[tokio::test]
async fn digest_reaches_a_plain_user_and_not_a_hashed_one() {
    let hashed = crate::hashing::sha256_line("pw").unwrap();
    let engine = engine(vec![
        user("alice", Some("pw"), &[], vec![perm("read", "")]),
        user("bob", Some(&hashed), &[], vec![perm("read", "")]),
    ]);
    let ha1 = crate::hashing::hex_encode(&crate::hashing::Ha1Algorithm::Md5.key("alice", REALM, b"pw"));
    let mut response = DigestResponse {
        username: "alice".into(),
        realm: REALM.into(),
        nonce: "n0nce".into(),
        uri: "rtsp://h/cam1".into(),
        method: "DESCRIBE".into(),
        response: String::new(),
        qop: None,
        nc: None,
        cnonce: None,
        algorithm: DigestAlgorithm::Md5,
    };
    response.response = crate::digest::expected_response(&ha1, &response).unwrap();
    let ask =
        request(Action::Read, "cam1", Protocol::Rtsp, "10.0.0.5", Credentials::Digest(Box::new(response.clone())));
    assert!(allowed(&engine, &ask).await);
    response.response = "0".repeat(32);
    assert!(
        !allowed(
            &engine,
            &request(Action::Read, "cam1", Protocol::Rtsp, "10.0.0.5", Credentials::Digest(Box::new(response.clone())))
        )
        .await
    );
    response.username = "bob".into();
    assert!(
        !allowed(
            &engine,
            &request(Action::Read, "cam1", Protocol::Rtsp, "10.0.0.5", Credentials::Digest(Box::new(response)))
        )
        .await
    );
    let challenge = engine.challenge(Protocol::Rtsp);
    assert!(challenge.basic && challenge.digest && !challenge.bearer && challenge.realm == "oxrtc");
}

#[tokio::test]
async fn digest_is_not_offered_when_no_user_can_answer_it() {
    let hashed = crate::hashing::sha256_line("pw").unwrap();
    let engine = engine(vec![user("bob", Some(&hashed), &[], vec![perm("read", "")])]);
    let challenge = engine.challenge(Protocol::Rtsp);
    assert!(challenge.basic && !challenge.digest);
    let only_http = engine_for_protocol();
    assert!(!only_http.challenge(Protocol::Rtsp).basic, "no user reads over RTSP: nothing to offer there");
    assert!(only_http.challenge(Protocol::Hls).basic);
}

fn engine_for_protocol() -> Engine {
    let spec = PermissionSpec { action: "read".into(), protocols: vec!["hls".into()], ..PermissionSpec::default() };
    let carol =
        UserSpec { user: "carol".into(), pass: Some("pw".into()), permissions: vec![spec], ..UserSpec::default() };
    engine(vec![carol.build(&Roles::new(), &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap()])
}

#[tokio::test]
async fn an_unknown_user_costs_the_same_hashing_as_a_wrong_password() {
    let argon = crate::hashing::argon2id_line(
        "pw",
        crate::credential::Argon2Cost { memory_kib: 64, passes: 1, lanes: 1 },
        &Options::default(),
    )
    .unwrap();
    let engine = engine(vec![user("alice", Some(&argon), &[], vec![perm("read", "cam1")])]);
    let counted = |ask: AuthRequest<'static>| {
        let engine = &engine;
        async move {
            let before = engine.stats().hashed;
            let _ = engine.authorize(&ask).await;
            engine.stats().hashed - before
        }
    };
    let wrong = counted(request(Action::Read, "cam1", Protocol::Hls, "10.0.0.5", password("alice", "nope"))).await;
    let unknown = counted(request(Action::Read, "cam1", Protocol::Hls, "10.0.0.5", password("nobody", "nope"))).await;
    let no_permission =
        counted(request(Action::Read, "cam2", Protocol::Hls, "10.0.0.5", password("alice", "nope"))).await;
    let wrong_address_free = counted(request(Action::Read, "cam1", Protocol::Hls, "10.0.0.5", Credentials::None)).await;
    assert_eq!((wrong, unknown, no_permission), (1, 1, 1), "one hashing each: the count is the test, not the clock");
    assert_eq!(wrong_address_free, 0, "no password, nothing to hash");
}

#[tokio::test]
async fn a_busy_hashing_gate_is_unavailable_not_a_wrong_password() {
    let argon = crate::hashing::argon2id_line(
        "pw",
        crate::credential::Argon2Cost { memory_kib: 8 * 1024, passes: 3, lanes: 1 },
        &Options::default(),
    )
    .unwrap();
    let users = vec![user("alice", Some(&argon), &[], vec![perm("read", "")])];
    let engine = Arc::new(Engine::new(users, Verifier::new(1, Duration::from_millis(1)), Options::default()));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let engine = Arc::clone(&engine);
        tasks.push(tokio::spawn(async move {
            let ask = request(Action::Read, "x", Protocol::Hls, "10.0.0.5", password("alice", "wrong"));
            engine.authorize(&ask).await.err().map(|d| d.kind)
        }));
    }
    let mut kinds = Vec::new();
    for task in tasks {
        kinds.push(task.await.unwrap());
    }
    assert!(kinds.contains(&Some(DenyKind::Unavailable)), "{kinds:?}");
    assert!(kinds.iter().all(|k| matches!(k, Some(DenyKind::Credentials | DenyKind::Unavailable))));
}

#[tokio::test]
async fn replace_ends_the_grants_of_a_removed_or_changed_user_and_keeps_the_others() {
    let engine = engine(vec![
        user("alice", Some("pw"), &[], vec![perm("read", "")]),
        user("bob", Some("pw"), &[], vec![perm("read", "")]),
        user("any", None, &[], vec![perm("read", "pub")]),
    ]);
    let grant = |name: &str, path: &'static str| {
        let ask = request(Action::Read, path, Protocol::Hls, "10.0.0.5", password(name, "pw"));
        let engine = &engine;
        async move { engine.authorize(&ask).await.unwrap() }
    };
    let (alice, bob, anonymous) = (grant("alice", "x").await, grant("bob", "x").await, grant("zed", "pub").await);
    assert_eq!(&*anonymous.user, "anonymous");
    assert!([&alice, &bob, &anonymous].iter().all(|g| engine.is_current(g)));
    engine.replace(vec![
        user("alice", Some("pw"), &[], vec![perm("read", "")]),
        user("bob", Some("changed"), &[], vec![perm("read", "")]),
    ]);
    assert!(engine.is_current(&alice), "unchanged: its sessions go on");
    assert!(!engine.is_current(&bob), "its password changed");
    assert!(!engine.is_current(&anonymous), "the anonymous user was removed");
    assert!(!allowed(&engine, &request(Action::Read, "x", Protocol::Hls, "10.0.0.5", password("bob", "pw"))).await);
    assert!(allowed(&engine, &request(Action::Read, "x", Protocol::Hls, "10.0.0.5", password("bob", "changed"))).await);
}

#[tokio::test]
async fn an_engine_with_no_user_denies_everything() {
    let engine = Engine::denying();
    assert!(!allowed(&engine, &request(Action::Read, "x", Protocol::Hls, "127.0.0.1", Credentials::None)).await);
    assert!(!allowed(&engine, &request(Action::Api, "", Protocol::Http, "127.0.0.1", password("a", "b"))).await);
    assert_eq!(
        engine.challenge(Protocol::Hls),
        Challenge { basic: false, digest: false, bearer: false, realm: "oxrtc" }
    );
}

#[tokio::test]
async fn explain_names_the_user_and_the_rule_and_never_a_secret() {
    let engine = engine(vec![user("alice", Some("pw"), &[], vec![perm("playback", ""), perm("read", "cam*")])]);
    let ask = request(Action::Read, "cam7", Protocol::Rtsp, "10.0.0.5", password("alice", "pw"));
    assert_eq!(engine.explain(&ask).await, Explanation::Allowed(Decision { user: "alice".into(), permission: 1 }));
    let bad = request(Action::Read, "cam7", Protocol::Rtsp, "10.0.0.5", password("alice", "nope"));
    let text = format!("{:?}", engine.explain(&bad).await);
    assert!(!text.contains("nope") && !text.contains("pw"), "{text}");
}

#[tokio::test]
async fn an_unknown_password_that_is_too_long_is_refused_without_hashing_it() {
    let engine = engine(vec![user("alice", Some("pw"), &[], vec![perm("read", "")])]);
    let long = "p".repeat(5000);
    assert!(!allowed(&engine, &request(Action::Read, "x", Protocol::Hls, "10.0.0.5", password("alice", &long))).await);
    assert!(any_user_can(&[user("alice", Some("pw"), &[], vec![perm("api", "")])], Action::Api));
    assert!(!any_user_can(&[user("alice", Some("pw"), &[], vec![perm("read", "")])], Action::Api));
}

#[tokio::test]
async fn a_login_names_any_principal_whatever_it_may_do_and_never_an_anonymous_one() {
    let engine = engine(vec![
        user("any", None, &[], vec![perm("read", "open*")]),
        user("viewer", Some("pw"), &[], vec![perm("read", "cam1")]),
        user("nobody", Some("zz"), &["192.0.2.0/24"], vec![]),
    ]);
    // The ask is for the API, which the viewer may not use: a login does not ask.
    let ask = |who: &str, pass: &str, from: &str| request(Action::Api, "", Protocol::Http, from, password(who, pass));
    let grant = engine.identify(&ask("viewer", "pw", "10.0.0.5")).await.expect("the viewer logs in");
    assert_eq!(&*grant.user, "viewer");
    assert!(
        grant.allows(Action::Read, "cam1") && !grant.allows(Action::Read, "cam2") && !grant.allows(Action::Api, "")
    );
    assert!(engine.authorize(&ask("viewer", "pw", "10.0.0.5")).await.is_err(), "it still may not use the API");
    // A wrong password, an unknown name and the `any` user are no login.
    for (who, pass) in [("viewer", "no"), ("ghost", "pw"), ("any", ""), ("", "")] {
        assert!(engine.identify(&ask(who, pass, "10.0.0.5")).await.is_err(), "{who}");
    }
    // The address list of the user still holds, and a principal with no permission may log in.
    assert!(engine.identify(&ask("nobody", "zz", "10.0.0.5")).await.is_err());
    let nobody = engine.identify(&ask("nobody", "zz", "192.0.2.9")).await.expect("in its network");
    assert!(nobody.actions().is_empty());
    // `user:pass` in a token field, as a login's token box may carry it.
    let by_token = request(Action::Api, "", Protocol::Http, "10.0.0.5", Credentials::Token("viewer:pw".into()));
    assert_eq!(&*engine.identify(&by_token).await.expect("by token").user, "viewer");
    assert!(engine.is_current(&grant));
}
