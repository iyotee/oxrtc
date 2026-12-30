use super::*;

fn addr(text: &str) -> SocketAddr {
    text.parse().unwrap()
}

fn policy(allow_private: bool) -> Policy {
    Policy {
        allow_private,
        own: OwnEndpoints { ports: vec![1984, 8554], addrs: vec!["192.168.1.20".parse().unwrap()], wildcard: vec![] },
    }
}

#[test]
fn a_target_may_not_be_more_private_than_its_playlist() {
    let p = policy(false);
    let table = [
        (Class::Public, "8.8.8.8:80", true),
        (Class::Public, "10.0.0.5:80", false),
        (Class::Public, "169.254.169.254:80", false),
        (Class::Public, "127.0.0.1:80", false),
        (Class::Public, "[::1]:80", false),
        (Class::Private, "192.168.1.9:80", true),
        (Class::Private, "8.8.8.8:80", true),
        (Class::Private, "169.254.169.254:80", false),
        (Class::Private, "127.0.0.1:80", false),
        (Class::LinkLocal, "169.254.1.1:80", true),
        (Class::LinkLocal, "127.0.0.1:80", false),
        (Class::Loopback, "127.0.0.1:80", true),
        (Class::Loopback, "10.1.1.1:80", true),
        (Class::Loopback, "8.8.8.8:80", true),
    ];
    for (reference, target, allowed) in table {
        let gate = p.gate(reference, false);
        assert_eq!(p.permit(&gate, addr(target)).is_ok(), allowed, "{reference:?} -> {target}");
    }
}

#[test]
fn the_refusal_names_the_class_of_the_target() {
    let p = policy(false);
    let gate = p.gate(Class::Public, false);
    let why = p.permit(&gate, addr("169.254.169.254:80")).unwrap_err();
    assert_eq!(why, Refusal::Class(Class::LinkLocal));
    let SourceError::Declined(text) = why.error() else { panic!("not a Declined") };
    assert_eq!(text, "target in a more private network than the playlist (link-local)");
}

#[test]
fn allowing_private_targets_lifts_the_class_ceiling_and_nothing_else() {
    let p = policy(true);
    let gate = p.gate(Class::Public, false);
    for target in ["10.0.0.5:80", "169.254.169.254:80", "127.0.0.1:80", "[::1]:443"] {
        assert!(p.permit(&gate, addr(target)).is_ok(), "{target}");
    }
    assert_eq!(p.permit(&gate, addr("127.0.0.1:1984")), Err(Refusal::OwnListener));
}

#[test]
fn this_servers_own_listeners_are_refused_unless_the_playlist_is_on_loopback() {
    let p = policy(false);
    for reference in [Class::Public, Class::Private, Class::LinkLocal] {
        let gate = p.gate(reference, false);
        assert_eq!(p.permit(&gate, addr("127.0.0.1:1984")), Err(Refusal::OwnListener), "{reference:?}");
        assert_eq!(p.permit(&gate, addr("[::1]:8554")), Err(Refusal::OwnListener));
    }
    let gate = p.gate(Class::Private, false);
    assert_eq!(p.permit(&gate, addr("192.168.1.20:1984")), Err(Refusal::OwnListener), "this host's LAN address");
    assert_eq!(p.permit(&gate, addr("[::ffff:192.168.1.20]:1984")), Err(Refusal::OwnListener), "the mapped form");
    assert!(p.permit(&gate, addr("192.168.1.21:1984")).is_ok(), "another host on the same port");
    assert!(p.permit(&gate, addr("192.168.1.20:80")).is_ok(), "this host on a port that is not a listener's");
    let gate = p.gate(Class::Loopback, false);
    assert!(p.permit(&gate, addr("127.0.0.1:1984")).is_ok(), "a loopback origin reaches loopback");
}

#[test]
fn the_operators_own_url_is_never_refused() {
    let p = policy(false);
    let gate = p.gate(Class::Public, true);
    for target in ["127.0.0.1:1984", "169.254.169.254:80", "10.0.0.1:80"] {
        assert!(p.permit(&gate, addr(target)).is_ok(), "{target}");
    }
}

#[test]
fn a_name_that_answers_a_public_and_a_private_address_reaches_the_public_one() {
    let p = policy(false);
    let gate = p.gate(Class::Public, false);
    let kept = p.admit(&gate, vec![addr("127.0.0.1:80"), addr("93.184.216.34:80"), addr("10.0.0.1:80")]).unwrap();
    assert_eq!(kept, [addr("93.184.216.34:80")]);
}

#[test]
fn a_name_whose_every_address_is_inside_is_refused_with_the_least_private_class() {
    let p = policy(false);
    let gate = p.gate(Class::Public, false);
    let why = p.admit(&gate, vec![addr("127.0.0.1:80"), addr("10.0.0.1:80"), addr("169.254.169.254:80")]).unwrap_err();
    assert_eq!(why, Refusal::Class(Class::Private));
    assert_eq!(p.admit(&gate, vec![]).unwrap(), vec![], "no address is the caller's to report");
}
