use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, HeaderValue, header};

use super::*;

fn limits() -> LoginLimits {
    LoginLimits {
        max_sessions: 3,
        session_idle: Duration::from_secs(10),
        session_lifetime: Duration::from_secs(30),
        window: Duration::from_secs(60),
        max_failures_per_address: 2,
        max_failures: 5,
    }
}

fn cookies(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(header::COOKIE, HeaderValue::from_str(value).unwrap());
    }
    headers
}

#[test]
fn a_session_opened_is_found_and_another_value_is_not() {
    let sessions = Sessions::new(limits());
    let now = Instant::now();
    let a = sessions.open(now).unwrap();
    let b = sessions.open(now).unwrap();
    assert_ne!(a, b);
    assert_eq!(a.len(), 43, "256 bits in unpadded base64url");
    assert!(a.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'), "{a}");
    assert!(sessions.touch(&a, now) && sessions.touch(&b, now));
    let mut other = a.clone().into_bytes();
    other[0] = if other[0] == b'A' { b'B' } else { b'A' };
    assert!(!sessions.touch(std::str::from_utf8(&other).unwrap(), now));
    for bad in ["", "x", &a[..42], &format!("{a}A"), &format!("{a}="), "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!"] {
        assert!(!sessions.touch(bad, now), "{bad:?}");
    }
}

#[test]
fn a_session_ends_idle_or_at_its_lifetime_whatever_its_use() {
    let sessions = Sessions::new(limits());
    let start = Instant::now();
    let idle = sessions.open(start).unwrap();
    let busy = sessions.open(start).unwrap();
    // Used every 9 s, the busy one outlives the idle one...
    for step in 1..=3u64 {
        assert!(sessions.touch(&busy, start + Duration::from_secs(9 * step)), "{step}");
    }
    assert!(!sessions.touch(&idle, start + Duration::from_secs(27)));
    // ...but not its lifetime.
    assert!(!sessions.touch(&busy, start + Duration::from_secs(30)));
    assert_eq!(sessions.len(start + Duration::from_secs(30)), 0);
}

#[test]
fn the_table_is_bounded_and_drops_the_least_recently_used() {
    let sessions = Sessions::new(limits());
    let start = Instant::now();
    let first = sessions.open(start).unwrap();
    let second = sessions.open(start + Duration::from_secs(1)).unwrap();
    let third = sessions.open(start + Duration::from_secs(2)).unwrap();
    // The first is used again: the second is now the least recently used.
    assert!(sessions.touch(&first, start + Duration::from_secs(3)));
    let fourth = sessions.open(start + Duration::from_secs(4)).unwrap();
    let now = start + Duration::from_secs(4);
    assert_eq!(sessions.len(now), 3);
    assert!(!sessions.touch(&second, now));
    for kept in [&first, &third, &fourth] {
        assert!(sessions.touch(kept, now));
    }
}

#[test]
fn a_session_closed_is_gone_and_closing_twice_says_so() {
    let sessions = Sessions::new(limits());
    let now = Instant::now();
    let a = sessions.open(now).unwrap();
    let b = sessions.open(now).unwrap();
    assert!(sessions.close(&a));
    assert!(!sessions.close(&a));
    assert!(!sessions.close("not a session"));
    assert!(!sessions.touch(&a, now));
    assert!(sessions.touch(&b, now));
}

#[test]
fn the_cookie_is_read_by_either_name_among_others_and_bounded() {
    let headers = cookies(&["theme=dark; oxrtc_session=abc ; other=1", "__Host-oxrtc_session=\"def\""]);
    assert_eq!(presented(&headers), vec!["abc", "def"]);
    assert!(presented(&cookies(&["oxrtc_sessionx=1; xoxrtc_session=2; oxrtc_session"])).is_empty());
    let many = (0..10).map(|i| format!("oxrtc_session={i}")).collect::<Vec<_>>().join("; ");
    assert_eq!(presented(&cookies(&[&many])).len(), MAX_PRESENTED);
    let long = format!("{}; oxrtc_session=abc", "a=b; ".repeat(2000));
    assert!(presented(&cookies(&[&long])).is_empty(), "a header past its bound is not read");
    assert!(presented(&HeaderMap::new()).is_empty());
    let mut other = HeaderMap::new();
    other.insert(header::COOKIE, HeaderValue::from_bytes("lang=fran\u{e7}ais; oxrtc_session=abc".as_bytes()).unwrap());
    assert_eq!(presented(&other), vec!["abc"], "another application's cookie that is not ASCII hides nothing");
}

#[test]
fn the_cookie_is_named_by_the_port_the_host_names() {
    let host = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_str(value).unwrap());
        headers
    };
    assert_eq!(cookie_name(&host("127.0.0.1:1984"), false), "oxrtc_session_1984");
    assert_eq!(cookie_name(&host("[::1]:2984"), true), "__Host-oxrtc_session_2984");
    for plain in ["cams.example", "[::1]", "a:b", "x:123456", "x:"] {
        assert_eq!(cookie_name(&host(plain), false), "oxrtc_session", "{plain}");
    }
    assert_eq!(cookie_name(&HeaderMap::new(), true), "__Host-oxrtc_session");
    let mut both = host("127.0.0.1:1984");
    both.insert(
        header::COOKIE,
        HeaderValue::from_static("oxrtc_session=a; oxrtc_session_2984=b; oxrtc_session_1984=c"),
    );
    assert_eq!(presented(&both), vec!["c"], "only this port's");
}

#[test]
fn an_address_is_refused_after_its_failures_until_the_window_ends() {
    let logins = Logins::new(limits());
    let start = Instant::now();
    let a = address_group(Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7))));
    let b = address_group(Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 8))));
    assert_eq!(logins.check(a, start), Ok(()));
    logins.failed(a, start);
    logins.failed(a, start + Duration::from_secs(10));
    let wait = logins.check(a, start + Duration::from_secs(20)).unwrap_err();
    assert_eq!(wait, Duration::from_secs(40));
    assert_eq!(logins.check(b, start + Duration::from_secs(20)), Ok(()), "another address is not concerned");
    assert_eq!(logins.check(a, start + Duration::from_secs(60)), Ok(()), "the window ended");
}

#[test]
fn an_ipv6_prefix_is_one_address_and_an_unknown_peer_is_one_too() {
    let logins = Logins::new(limits());
    let now = Instant::now();
    let one = address_group(Some(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 0, 0, 0, 1))));
    let two = address_group(Some(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 9, 9, 9, 9))));
    logins.failed(one, now);
    logins.failed(two, now);
    assert!(logins.check(one, now).is_err());
    let unknown = address_group(None);
    logins.failed(unknown, now);
    logins.failed(address_group(None), now);
    assert!(logins.check(unknown, now).is_err());
}

#[test]
fn every_login_is_refused_once_the_window_holds_its_failures_in_all() {
    let logins = Logins::new(limits());
    let start = Instant::now();
    for i in 0..5u8 {
        let group = address_group(Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, i))));
        assert_eq!(logins.check(group, start), Ok(()));
        logins.failed(group, start);
    }
    let fresh = address_group(Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 99))));
    assert_eq!(logins.check(fresh, start + Duration::from_secs(1)), Err(Duration::from_secs(59)));
    assert_eq!(logins.check(fresh, start + Duration::from_secs(61)), Ok(()));
}

#[test]
fn a_success_forgets_the_address_and_the_addresses_remembered_are_bounded() {
    let logins = Logins::new(LoginLimits { max_failures: 1000, max_failures_per_address: 3, ..limits() });
    let now = Instant::now();
    let a = address_group(Some(IpAddr::V4(Ipv4Addr::new(10, 1, 1, 1))));
    logins.failed(a, now);
    logins.failed(a, now);
    logins.succeeded(a);
    logins.failed(a, now);
    logins.failed(a, now);
    assert_eq!(logins.check(a, now), Ok(()));
    let small = Logins::new(LoginLimits { max_failures: 3, ..limits() });
    for i in 0..50u8 {
        small.failed(address_group(Some(IpAddr::V4(Ipv4Addr::new(10, 2, 0, i)))), now);
    }
    assert!(small.addresses() <= 6, "{}", small.addresses());
    // Once their window ended they are swept.
    small.failed(a, now + Duration::from_secs(61));
    assert_eq!(small.addresses(), 1);
}
