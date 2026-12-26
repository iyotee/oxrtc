#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;
use crate::template::Var;

const TOKEN: &str = "T0kenSECRET/abc?key=PLANTED";

#[test]
fn the_display_holds_the_authority_and_nothing_after_it() {
    let u = HookUrl::parse(&format!("https://hooks.slack.com/services/{TOKEN}")).unwrap();
    assert_eq!(u.to_string(), "https://hooks.slack.com/...");
    assert_eq!(HookUrl::parse("http://127.0.0.1:7998/hooks/x?k=v").unwrap().to_string(), "http://127.0.0.1:7998/...");
    assert_eq!(HookUrl::parse("http://[::1]:80/x").unwrap().to_string(), "http://[::1]/...");
    assert_eq!(HookUrl::parse("http://h:8080").unwrap().port(), 8080);
    assert_eq!(HookUrl::parse("https://h/").unwrap().port(), 443);
    assert!(!format!("{u:?}").contains("T0ken") && !format!("{u}").contains("services"));
    assert_eq!(u.expose(), format!("https://hooks.slack.com/services/{TOKEN}"));
}

#[test]
fn what_is_not_an_http_address_is_refused_without_quoting_it() {
    let secret = "SECRETPART";
    for text in [
        "ftp://h/x",
        "h/x",
        "//h/x",
        &format!("http://user:{secret}@h/x"),
        &format!("http://{secret}@h/x"),
        &format!("http://h/x#{secret}"),
        &format!("http://h/{secret} x"),
        &format!("http://h/{secret}\nX: y"),
        &format!("http://h:99999/{secret}"),
        &format!("http:///{secret}"),
        &format!("file:///{secret}"),
        &format!("javascript:{secret}"),
    ] {
        let error = HookUrl::parse(text).unwrap_err();
        assert!(!error.to_string().contains(secret), "{text}: {error}");
        assert!(!format!("{error:?}").contains(secret), "{text}: {error:?}");
    }
    assert_eq!(HookUrl::parse(""), Err(UrlError::Empty));
    assert_eq!(HookUrl::parse(&format!("http://h/{}", "a".repeat(MAX_URL_BYTES))), Err(UrlError::TooLong));
}

#[test]
fn a_template_proves_its_address_when_it_is_read() {
    let t = UrlTemplate::parse("https://hooks.example.net:8443/p/{stream}?e={event}").unwrap();
    assert_eq!(t.to_string(), "https://hooks.example.net:8443/...");
    assert_eq!(t.authority(), ("hooks.example.net", 8443));
    assert!(UrlTemplate::parse("ftp://h/{stream}").is_err());
    assert!(UrlTemplate::parse("http://u:p@h/{stream}").is_err());
    assert!(UrlTemplate::parse("http://{stream}.example.net/").is_err());
    assert!(UrlTemplate::parse("").is_err());
}

#[test]
fn a_rendered_address_goes_where_the_template_says() {
    let t = UrlTemplate::parse("http://127.0.0.1:7998/hooks/{stream}?e={event}").unwrap();
    let mut vars = Vars::new();
    vars.set(Var::Stream, "../../evil@x.example/?a=b#c").set(Var::Event, "reader.started");
    let url = t.render(&vars).unwrap();
    assert_eq!((url.host(), url.port()), ("127.0.0.1", 7998));
    assert!(!url.expose().contains('@') && !url.expose().contains('#'));
    assert!(url.expose().ends_with("?e=reader.started"));
}

#[test]
fn a_value_that_makes_the_address_too_long_is_an_error_not_a_panic() {
    let t = UrlTemplate::parse(&format!("http://h/{}{{stream}}{{error}}", "a".repeat(1800))).unwrap();
    let mut vars = Vars::new();
    vars.set(Var::Stream, "x".repeat(500)).set(Var::Error, "y".repeat(500));
    assert_eq!(t.render(&vars), Err(UrlError::TooLong));
}

proptest! {
    #[test]
    fn the_display_of_any_address_holds_no_path_or_query(path in "[a-zA-Z0-9/._~%?=&-]{0,100}") {
        if let Ok(u) = HookUrl::parse(&format!("https://h.example.net/{path}")) {
            let shown = u.to_string();
            prop_assert_eq!(shown.as_str(), "https://h.example.net/...");
            let debug = format!("{u:?}");
            prop_assert_eq!(debug.as_str(), "HookUrl(https://h.example.net/...)");
        }
    }

    #[test]
    fn no_text_makes_the_parser_panic(text in "\\PC{0,300}") {
        let _ = HookUrl::parse(&text);
        let _ = UrlTemplate::parse(&text);
    }
}
