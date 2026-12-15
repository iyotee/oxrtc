use super::*;

const NOW: u64 = 1_800_000_000;

fn site<'a>(host: &'a str, tls: bool, path: &'a str) -> Site<'a> {
    Site { host, port: if tls { 443 } else { 80 }, tls, path }
}

#[test]
fn a_cookie_goes_back_to_the_host_that_set_it_and_to_no_other() {
    let mut jar = Jar::default();
    jar.store(&site("cdn.example", false, "/live/index.m3u8"), "sig=abc; Path=/live; Domain=example", NOW);
    assert_eq!(jar.header(&site("cdn.example", false, "/live/seg1.ts"), NOW).as_deref(), Some("sig=abc"));
    // Domain does not widen it: a sibling host and a parent host get nothing.
    assert_eq!(jar.header(&site("other.example", false, "/live/seg1.ts"), NOW), None);
    assert_eq!(jar.header(&site("example", false, "/live/seg1.ts"), NOW), None);
    assert_eq!(jar.header(&site("cdn.example", false, "/other"), NOW), None);
    // Nor to the same host on another port.
    let other_port = Site { host: "cdn.example", port: 8080, tls: false, path: "/live/x" };
    assert_eq!(jar.header(&other_port, NOW), None);
}

#[test]
fn path_matching_is_on_a_segment_boundary() {
    let mut jar = Jar::default();
    jar.store(&site("h", false, "/"), "a=1; Path=/live", NOW);
    assert!(jar.header(&site("h", false, "/live"), NOW).is_some());
    assert!(jar.header(&site("h", false, "/live/x"), NOW).is_some());
    assert!(jar.header(&site("h", false, "/livestock"), NOW).is_none());
    // The default path is the request's directory.
    let mut jar = Jar::default();
    jar.store(&site("h", false, "/a/b/list.m3u8"), "d=1", NOW);
    assert!(jar.header(&site("h", false, "/a/b/seg.ts"), NOW).is_some());
    assert!(jar.header(&site("h", false, "/a/seg.ts"), NOW).is_none());
}

#[test]
fn secure_is_kept_off_plain_http_both_ways() {
    let mut jar = Jar::default();
    jar.store(&site("h", false, "/"), "plain=1; Secure", NOW);
    assert_eq!(jar.len(), 0, "a Secure cookie from a plain connection is refused");
    jar.store(&site("h", true, "/"), "s=1; Secure", NOW);
    assert_eq!(jar.header(&site("h", true, "/x"), NOW).as_deref(), Some("s=1"));
    assert_eq!(jar.header(&site("h", false, "/x"), NOW), None);
}

#[test]
fn expiry_and_deletion() {
    let mut jar = Jar::default();
    jar.store(&site("h", false, "/"), "a=1; Max-Age=10", NOW);
    assert!(jar.header(&site("h", false, "/"), NOW + 9).is_some());
    assert!(jar.header(&site("h", false, "/"), NOW + 10).is_none());
    jar.store(&site("h", false, "/"), "b=1; Expires=Sun, 06 Nov 1994 08:49:37 GMT", NOW);
    assert_eq!(jar.len(), 1, "a cookie that expired in 1994 is never kept");
    jar.store(&site("h", false, "/"), "c=1", NOW);
    jar.store(&site("h", false, "/"), "c=; Max-Age=0", NOW);
    assert_eq!(jar.header(&site("h", false, "/"), NOW + 11), None, "a expired and c was deleted");
    // Max-Age wins over Expires.
    jar.store(&site("h", false, "/"), "m=1; Max-Age=100; Expires=Sun, 06 Nov 1994 08:49:37 GMT", NOW);
    assert!(jar.header(&site("h", false, "/"), NOW + 50).is_some());
}

#[test]
fn http_dates() {
    assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
    assert_eq!(http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
    assert_eq!(http_date("Thu, 32 Jan 2030 00:00:00 GMT"), None);
    assert_eq!(http_date("garbage"), None);
}

#[test]
fn a_flood_cannot_grow_the_jar_nor_push_out_what_is_kept() {
    let mut jar = Jar::default();
    for i in 0..100 {
        jar.store(&site("h", false, "/"), &format!("c{i}=v"), NOW);
    }
    assert_eq!(jar.len(), MAX_COOKIES);
    assert_eq!(jar.refused, 100 - MAX_COOKIES as u64);
    assert!(jar.header(&site("h", false, "/"), NOW).unwrap().starts_with("c0=v; c1=v"));
    // Replacing one that is kept still works when the jar is full.
    jar.store(&site("h", false, "/"), "c0=new", NOW);
    assert!(jar.header(&site("h", false, "/"), NOW).unwrap().contains("c0=new"));
    // A cookie of 5 KiB is refused whole.
    let mut jar = Jar::default();
    jar.store(&site("h", false, "/"), &format!("big={}", "x".repeat(5000)), NOW);
    assert_eq!((jar.len(), jar.refused), (0, 1));
    jar.store(&site("h", false, "/"), &format!("ok={}", "x".repeat(4000)), NOW);
    assert_eq!(jar.len(), 1);
}

#[test]
fn malformed_set_cookie_is_ignored() {
    let mut jar = Jar::default();
    for bad in ["", "novalue", "=v", "a b=1", "a=1\u{1}", "a=x;y=z; Path", "a(b)=1"] {
        jar.store(&site("h", false, "/"), bad, NOW);
    }
    // "a=x;y=z; Path" is the cookie a=x with an attribute y=z: kept.
    assert_eq!(jar.len(), 1);
}

#[test]
fn longer_paths_are_sent_first() {
    let mut jar = Jar::default();
    jar.store(&site("h", false, "/"), "short=1; Path=/", NOW);
    jar.store(&site("h", false, "/"), "long=2; Path=/a/b", NOW);
    assert_eq!(jar.header(&site("h", false, "/a/b/c"), NOW).as_deref(), Some("long=2; short=1"));
}
