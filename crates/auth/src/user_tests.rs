use oxrtc_core::auth::{Action, Protocol};

use super::*;

fn perm(action: &str, path: &str) -> PermissionSpec {
    PermissionSpec { action: action.into(), path: vec![path.into()], ..PermissionSpec::default() }
}

fn user(name: &str, pass: Option<&str>) -> UserSpec {
    UserSpec { user: name.into(), pass: pass.map(str::to_owned), ..UserSpec::default() }
}

fn build(spec: &UserSpec) -> Result<User, UserError> {
    spec.build(&Roles::new(), &Options::default(), &mut RegexBudget::new(), Origin::Config)
}

#[test]
fn a_named_user_has_a_password_and_any_has_none() {
    let alice = build(&user("alice", Some("pw"))).unwrap();
    assert_eq!((alice.name(), alice.is_any(), alice.origin()), ("alice", false, Origin::Config));
    assert!(matches!(alice.credential(), Credential::Password(_)) && alice.secret().is_some());
    let any = build(&user("any", None)).unwrap();
    assert!(any.is_any() && matches!(any.credential(), Credential::None) && any.secret().is_none());
}

#[test]
fn a_user_that_could_not_be_checked_is_refused() {
    assert_eq!(build(&user("alice", None)).unwrap_err(), UserError::NoCredential);
    assert_eq!(build(&user("any", Some("pw"))).unwrap_err(), UserError::PasswordOnAny);
    let mut proxy = user("carol", Some("pw"));
    proxy.proxy_only = true;
    assert_eq!(build(&proxy).unwrap_err(), UserError::PasswordOnProxyUser);
    proxy.pass = None;
    assert!(build(&proxy).unwrap().is_proxy_only());
}

#[test]
fn a_name_basic_could_not_carry_is_refused() {
    assert_eq!(build(&user("", Some("pw"))).unwrap_err(), UserError::EmptyName);
    assert_eq!(build(&user("a:b", Some("pw"))).unwrap_err(), UserError::BadName);
    assert_eq!(build(&user("a\nb", Some("pw"))).unwrap_err(), UserError::BadName);
    assert_eq!(build(&user(&"a".repeat(257), Some("pw"))).unwrap_err(), UserError::NameTooLong);
    assert!(build(&user(&"a".repeat(256), Some("pw"))).is_ok());
    assert!(build(&user("zoé ünï", Some("pw"))).is_ok());
}

#[test]
fn a_refusal_never_quotes_the_password_or_the_address() {
    let mut spec = user("alice", Some("sha256:not-base64-secretvalue"));
    let message = build(&spec).unwrap_err().to_string();
    assert!(message.starts_with("pass: ") && !message.contains("secretvalue"), "{message}");
    spec.pass = Some("pw".into());
    spec.ips = vec!["10.0.0.0/8".into(), "secretaddress".into()];
    let message = build(&spec).unwrap_err().to_string();
    assert_eq!(message, "ips: entry 1: not an IP address");
}

#[test]
fn roles_come_first_and_an_unknown_role_is_refused() {
    let mut roles = Roles::new();
    roles.insert("viewer".into(), vec![perm("read", ""), perm("playback", "")]);
    let mut spec = user("alice", Some("pw"));
    spec.roles = vec!["viewer".into()];
    spec.permissions = vec![perm("publish", "cam1")];
    let alice = spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap();
    let rules = alice.rules();
    assert_eq!(rules.as_slice().len(), 3);
    assert_eq!(rules.find(Action::Playback, "x", Protocol::Hls), Some(1));
    assert_eq!(rules.find(Action::Publish, "cam1", Protocol::Rtsp), Some(2));
    spec.roles = vec!["viewer".into(), "ghost".into()];
    let error = spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap_err();
    assert_eq!(error, UserError::UnknownRole(1));
}

#[test]
fn a_user_holds_at_most_64_permissions_roles_included() {
    let mut roles = Roles::new();
    roles.insert("many".into(), (0..60).map(|i| perm("read", &format!("cam{i}"))).collect());
    let mut spec = user("alice", Some("pw"));
    spec.roles = vec!["many".into()];
    spec.permissions = (0..4).map(|i| perm("playback", &format!("cam{i}"))).collect();
    assert!(spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).is_ok());
    spec.permissions.push(perm("playback", "one-more"));
    assert_eq!(
        spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap_err(),
        UserError::TooManyPermissions
    );
}

#[test]
fn a_permission_error_names_its_place_with_the_roles_first() {
    let mut roles = Roles::new();
    roles.insert("viewer".into(), vec![perm("read", "")]);
    let mut spec = user("alice", Some("pw"));
    spec.roles = vec!["viewer".into()];
    spec.permissions = vec![perm("read", ""), perm("teleport", "")];
    let error = spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap_err();
    assert_eq!(error.to_string(), "permissions: entry 2: unknown action");
}

#[test]
fn the_fingerprint_changes_with_the_user_and_with_its_roles() {
    let base = build(&user("alice", Some("pw"))).unwrap();
    assert_eq!(base.fingerprint(), build(&user("alice", Some("pw"))).unwrap().fingerprint());
    assert_ne!(base.fingerprint(), build(&user("alice", Some("pw2"))).unwrap().fingerprint());
    let mut spec = user("alice", Some("pw"));
    spec.roles = vec!["viewer".into()];
    let mut roles = Roles::new();
    roles.insert("viewer".into(), vec![perm("read", "")]);
    let first = spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap();
    roles.insert("viewer".into(), vec![perm("read", "cam1")]);
    let second = spec.build(&roles, &Options::default(), &mut RegexBudget::new(), Origin::Config).unwrap();
    assert_ne!(first.fingerprint(), second.fingerprint(), "a role that changed changes its holders");
}

#[test]
fn a_spec_never_prints_its_password() {
    let text = format!("{:?}", user("alice", Some("hunter2-secret")));
    assert!(text.contains("alice") && !text.contains("hunter2"), "{text}");
}
