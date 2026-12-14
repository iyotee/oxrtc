#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

#[test]
fn the_default_user_agent_names_this_crate_s_own_version() {
    let config = ClientConfig::default();
    assert_eq!(config.user_agent.to_str().unwrap(), format!("oxrtc/{}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn a_url_that_is_not_http_or_https_is_refused_before_anything_is_sent() {
    let client = Client::new(ClientConfig::default());
    assert_eq!(client.get("ftp://host/x").err(), Some(RestError::Invalid("not an HTTP(S) URL".into())));
    assert!(client.get("not a url").is_err());
    assert!(client.get("https://host/x").is_ok());
}

#[tokio::test]
async fn a_bearer_token_is_marked_sensitive_and_never_shows_in_a_debug_of_the_header() {
    let client = Client::new(ClientConfig::default());
    let built = client.get("https://host/x").unwrap().bearer("top-secret-token").unwrap();
    let (_, value) = built.headers.iter().find(|(n, _)| *n == AUTHORIZATION).unwrap();
    assert!(value.is_sensitive());
    assert!(!format!("{value:?}").contains("top-secret-token"));
}

#[test]
fn a_json_body_sets_the_content_type_and_a_form_body_encodes_pairs() {
    let client = Client::new(ClientConfig::default());
    let json = client.get("https://host/x").unwrap().json_body(&serde_json::json!({"a": 1})).unwrap();
    assert!(matches!(&json.body, Body::Bytes { content_type, .. } if content_type == "application/json"));
    let form = client.get("https://host/x").unwrap().form_body(&[("a", "1"), ("b", "x y")]);
    let Body::Bytes { bytes, content_type } = &form.body else { panic!("expected a body") };
    assert_eq!(content_type, "application/x-www-form-urlencoded");
    assert_eq!(bytes.as_ref(), b"a=1&b=x+y");
}
