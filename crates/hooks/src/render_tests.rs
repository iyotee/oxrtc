#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

fn vars(stream: &str) -> Vars {
    let mut v = Vars::new();
    v.set(Var::Stream, stream).set(Var::Event, "reader.started").set(Var::Seq, "7");
    v
}

fn render(text: &str, context: Context, v: &Vars) -> String {
    Template::parse(text, context).unwrap().render(v)
}

#[test]
fn a_value_is_encoded_for_where_it_lands() {
    let v = vars("a\"b c/d\n");
    assert_eq!(render("http://h/{stream}", Context::Url, &v), "http://h/a%22b%20c%2Fd%0A");
    assert_eq!(render(r#"{"s": "{stream}"}"#, Context::Json, &v), r#"{"s": "a\"b c/d\n"}"#);
    assert_eq!(render("s={stream}", Context::Form, &v), "s=a%22b+c%2Fd%0A");
    assert_eq!(render("{stream}", Context::Header, &v), "a\"b c/d ");
    assert_eq!(render("{stream}", Context::Text, &v), "a\"b c/d\n");
}

#[test]
fn filters_override_the_context() {
    let v = vars("a b\"");
    assert_eq!(render("{stream|raw}", Context::Json, &v), "a b\"");
    assert_eq!(render("{stream|json}", Context::Text, &v), "a b\\\"");
    assert_eq!(render("{stream|url}", Context::Text, &v), "a%20b%22");
}

#[test]
fn a_missing_value_is_empty() {
    assert_eq!(render("[{source_id}]", Context::Text, &Vars::new()), "[]");
}

#[test]
fn a_long_value_is_cut_at_a_character_boundary() {
    let mut v = Vars::new();
    v.set(Var::Error, "é".repeat(MAX_VALUE_BYTES));
    let out = render("{error}", Context::Text, &v);
    assert!(out.len() <= MAX_VALUE_BYTES && out.chars().all(|c| c == 'é'));
}

#[test]
fn mediamtxs_query_is_escaped_once_and_oxrtcs_is_encoded_by_context() {
    let mut v = Vars::new();
    v.set(Var::Query, "pq=1&x=a b");
    // MediaMTX: url.QueryEscape, measured as `pq%3D1`.
    assert_eq!(render("http://h/?q=$MTX_QUERY", Context::Url, &v), "http://h/?q=pq%3D1%26x%3Da+b");
    assert_eq!(render("http://h/?q=${MTX_QUERY}", Context::Url, &v), "http://h/?q=pq%3D1%26x%3Da+b");
    assert_eq!(render("$MTX_QUERY", Context::Json, &v), "pq%3D1%26x%3Da+b");
    // oxrtc's: the raw query, encoded for where it lands.
    assert_eq!(render("http://h/?q={query}", Context::Url, &v), "http://h/?q=pq%3D1%26x%3Da%20b");
    assert_eq!(render("{query}", Context::Text, &v), "pq=1&x=a b");
}

#[test]
fn groups_fill_g1_to_g9_and_the_rest_are_dropped() {
    let mut v = Vars::new();
    let groups: Vec<String> = (1..=12).map(|n| format!("v{n}")).collect();
    v.set_groups(&groups);
    assert_eq!(render("$G1-{g2}-${G9}", Context::Text, &v), "v1-v2-v9");
}

#[test]
fn a_pasted_mediamtx_line_renders_as_its_shell_would_for_plain_values() {
    let mut v = Vars::new();
    v.set(Var::Stream, "cam1").set(Var::ReaderType, "rtspSession").set(Var::RtspPort, "8554");
    assert_eq!(
        render("http://x/webhook?path=$MTX_PATH&reader_type=$MTX_READER_TYPE&port=$RTSP_PORT", Context::Url, &v),
        "http://x/webhook?path=cam1&reader_type=rtspSession&port=8554"
    );
}

#[test]
fn json_escape_keeps_a_body_valid_json() {
    for hostile in ["\"", "\\", "\n\r\t", "\u{0}\u{1f}\u{7f}", "}\",\"x\":\"", "é\u{2028}"] {
        let body = format!("{{\"v\": \"{}\"}}", json_escape(hostile));
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["v"], hostile, "{hostile:?}");
    }
}

proptest! {
    #[test]
    fn a_rendered_url_keeps_the_templates_scheme_host_and_port(
        stream in "\\PC{0,200}", query in "\\PC{0,200}", error in "\\PC{0,200}",
    ) {
        let t = Template::parse("https://hooks.example.net:8443/p/{stream}/$MTX_QUERY?e={error}&q={query}#", Context::Url);
        let t = t.unwrap_or_else(|_| Template::parse("https://hooks.example.net:8443/p/{stream}/$MTX_QUERY?e={error}&q={query}", Context::Url).unwrap());
        let mut v = Vars::new();
        v.set(Var::Stream, stream).set(Var::Query, query).set(Var::Error, error);
        let out = t.render(&v);
        let parsed = url::Url::parse(&out).unwrap();
        prop_assert_eq!(parsed.scheme(), "https");
        prop_assert_eq!(parsed.host_str(), Some("hooks.example.net"));
        prop_assert_eq!(parsed.port(), Some(8443));
        prop_assert!(!out.bytes().any(|b| b <= b' ' || b == 0x7f));
    }

    #[test]
    fn a_header_value_never_holds_a_line_break(value in "\\PC{0,200}") {
        let mut v = Vars::new();
        v.set(Var::Error, format!("{value}\r\nX: y"));
        let out = Template::parse("a {error} b", Context::Header).unwrap().render(&v);
        prop_assert!(!out.contains(['\r', '\n']));
    }

    #[test]
    fn a_json_string_holds_any_value(value in "\\PC{0,200}") {
        let mut v = Vars::new();
        v.set(Var::Stream, value.clone());
        let out = Template::parse(r#"{"s":"{stream}"}"#, Context::Json).unwrap().render(&v);
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        let cut: String = value.chars().scan(0usize, |n, c| { *n += c.len_utf8(); (*n <= MAX_VALUE_BYTES).then_some(c) }).collect();
        prop_assert_eq!(parsed["s"].as_str(), Some(cut.as_str()));
    }
}
