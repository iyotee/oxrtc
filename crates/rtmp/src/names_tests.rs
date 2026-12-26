use super::*;

fn names(app: &str, key: &str) -> Vec<String> {
    resolve(app, key).unwrap().candidates
}

#[test]
fn the_three_addresses_of_the_table_reach_their_candidates() {
    assert_eq!(names("cam", ""), ["cam"], "rtmp://h/cam: both references say cam");
    assert_eq!(names("live", "cam"), ["live/cam", "live", "cam"], "rtmp://h/live/cam and OBS's server and key");
    assert_eq!(names("", "cam"), ["cam"], "no application: the key is the name");
    assert_eq!(names("a/b", "c"), ["a/b/c", "a/b", "c"]);
    assert_eq!(names("/live/", "/cam/"), ["live/cam", "live", "cam"], "slashes at the ends are not part of a name");
}

#[test]
fn a_name_that_is_not_valid_is_left_out_not_guessed() {
    assert_eq!(names("live", ".."), ["live"], "a dot segment is no name");
    assert_eq!(names("_publish", "x"), ["x"], "the reserved namespace is never reachable");
    assert_eq!(resolve("", ""), Err(NameError::Empty));
    assert_eq!(resolve("/", "/"), Err(NameError::Empty));
    assert_eq!(resolve("a\nb", "c\u{7}"), Err(NameError::Invalid));
    assert_eq!(resolve(&"x".repeat(200), ""), Err(NameError::Invalid));
    // Two parts of 100 characters: the joined name is too long, each alone is not.
    let (app, key) = ("a".repeat(100), "b".repeat(100));
    assert_eq!(names(&app, &key), [app, key]);
}

#[test]
fn credentials_leave_the_query_and_the_rest_is_the_readers_wish() {
    let target = resolve("live?user=ann&x=1", "cam?pass=p%40ss+word&video=h264&queue=live").unwrap();
    assert_eq!(target.candidates[0], "live/cam");
    assert_eq!((target.user.as_deref(), target.pass.as_deref()), (Some("ann"), Some("p@ss word")));
    assert_eq!(target.query, "video=h264&queue=live&x=1", "the key's pairs, then the application's");
    let plain = resolve("cam", "").unwrap();
    assert_eq!((plain.user, plain.pass, plain.query.as_str()), (None, None, ""));
    // The key's own credentials win over the application's.
    let both = resolve("live?user=a", "cam?user=b").unwrap();
    assert_eq!(both.user.as_deref(), Some("b"));
}

#[test]
fn a_query_over_the_bound_is_refused() {
    let long = format!("cam?x={}", "y".repeat(3000));
    assert_eq!(resolve("live", &long), Err(NameError::QueryTooLong));
}

#[test]
fn the_error_never_quotes_the_key() {
    for error in [NameError::Empty, NameError::Invalid, NameError::QueryTooLong] {
        assert!(!error.to_string().contains("secret"));
    }
}

#[test]
fn percent_decoding_is_total() {
    assert_eq!(percent_decode("a%2"), "a%2");
    assert_eq!(percent_decode("%zz%41"), "%zzA");
    assert_eq!(percent_decode("%ff"), "\u{fffd}");
    assert_eq!(percent_decode(""), "");
}

#[test]
fn the_application_is_the_connects_app_or_the_path_of_its_tc_url() {
    let with =
        |app: &str, tc_url: &str| ConnectInfo { app: app.into(), tc_url: tc_url.into(), ..ConnectInfo::default() };
    assert_eq!(application(&with("live", "rtmp://h/other")), "live");
    assert_eq!(application(&with("", "rtmp://h:1935/live")), "live");
    assert_eq!(application(&with("", "rtmp://h:1935/live/sub?x=1")), "live/sub?x=1");
    assert_eq!(application(&with("", "rtmp://h")), "");
    assert_eq!(application(&with("", "h/cam")), "cam", "the scheme is optional in practice");
}
