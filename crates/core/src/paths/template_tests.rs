use super::*;

fn ctx(name: &str, captures: &[&str], query: &str) -> PathContext {
    PathContext::new(name, captures.iter().map(|c| (*c).to_owned()).collect(), query)
}

fn expand(template: &str, context: &PathContext) -> String {
    Template::parse(template).unwrap().expand(context).unwrap()
}

#[test]
fn groups_are_replaced_from_the_highest_down() {
    let groups: Vec<String> = (1..=12).map(|n| format!("g{n}")).collect();
    let refs: Vec<&str> = groups.iter().map(String::as_str).collect();
    let context = ctx("x", &refs, "");
    // `$G12` is group 12, not group 1 followed by a 2.
    assert_eq!(expand("$G12", &context), "g12");
    assert_eq!(expand("$G1", &context), "g1");
    assert_eq!(expand("$G1/$G12/$G2", &context), "g1/g12/g2");
    // With two groups only, `$G12` is group 1 and a `2`, as MediaMTX replaces.
    assert_eq!(expand("$G12", &ctx("x", &["a", "b"], "")), "a2");
}

#[test]
fn a_group_the_pattern_does_not_have_stays_as_written() {
    let context = ctx("x", &["a", "b"], "");
    assert_eq!(expand("rtsp://h/$G7/$G0/$G01/$G", &context), "rtsp://h/$G7/$G0/$G01/$G");
    assert_eq!(expand("$G3", &context), "$G3");
    assert_eq!(expand("$G2", &context), "b");
}

#[test]
fn a_group_that_took_no_part_is_empty() {
    assert_eq!(expand("rtsp://h/$G1/x", &ctx("x", &[""], "")), "rtsp://h//x");
}

#[test]
fn the_path_is_pasted_and_what_a_client_cannot_have_is_encoded() {
    assert_eq!(expand("rtsp://h/$MTX_PATH", &ctx("a/b.c-d_e", &[], "")), "rtsp://h/a/b.c-d_e");
    // A configured name may hold characters that mean something in a URL.
    assert_eq!(expand("rtsp://h/$MTX_PATH", &ctx("a b:c@d", &[], "")), "rtsp://h/a%20b%3Ac%40d");
    assert_eq!(expand("$G1", &ctx("x", &["a@b#c"], "")), "a%40b%23c");
}

#[test]
fn the_query_is_encoded_and_only_after_a_question_mark() {
    let context = ctx("cam", &[], "token=abc&x=1#video=h264 \\y\u{e9}");
    assert_eq!(expand("rtsp://h/c?$MTX_QUERY", &context), "rtsp://h/c?token=abc&x=1%23video=h264%20%5Cy%C3%A9");
    assert_eq!(expand("rtsp://h/c?a=1&$MTX_QUERY", &context), "rtsp://h/c?a=1&token=abc&x=1%23video=h264%20%5Cy%C3%A9");
    // The measured hazard (M7): `?x=1#video=h264` must not add an option.
    let hostile = ctx("cam", &[], "x=1#video=h264");
    assert!(!expand("rtsp://h/c?$MTX_QUERY", &hostile).contains('#'));
    for bad in ["rtsp://h/$MTX_QUERY", "$MTX_QUERY?a", "rtsp://h/$MTX_QUERY?a=$MTX_QUERY"] {
        assert_eq!(Template::parse(bad), Err(TemplateError::QueryOutsideQuery), "{bad}");
    }
    // A control byte in the query is encoded too.
    assert_eq!(expand("rtsp://h/c?$MTX_QUERY", &ctx("c", &[], "a\r\nb\u{0}")), "rtsp://h/c?a%0D%0Ab%00");
}

#[test]
fn a_query_over_1024_bytes_refuses_a_template_that_uses_it_and_none_other() {
    let long = ctx("cam", &[], &"a".repeat(1025));
    assert_eq!(Template::parse("rtsp://h/c?$MTX_QUERY").unwrap().expand(&long), Err(TemplateError::QueryTooLong));
    assert_eq!(expand("rtsp://h/$MTX_PATH", &long), "rtsp://h/cam");
    let fits = ctx("cam", &[], &"a".repeat(1024));
    assert_eq!(expand("c?$MTX_QUERY", &fits).len(), 1026);
}

#[test]
fn the_output_is_at_most_4096_bytes() {
    let template = Template::parse(&"$G1".repeat(1000)).unwrap();
    let big = ctx("x", &[&"a".repeat(256)], "");
    assert_eq!(template.expand(&big), Err(TemplateError::ExpansionTooLong));
    assert_eq!(Template::parse(&"a".repeat(4097)), Err(TemplateError::TooLong));
    assert_eq!(expand(&"a".repeat(4096), &ctx("x", &[], "")).len(), 4096);
    // A query of 1024 control bytes is 3072 bytes encoded: it fits.
    let controls = ctx("x", &[], &"\u{1}".repeat(1024));
    assert_eq!(expand("c?$MTX_QUERY", &controls).len(), 2 + 3072);
    assert_eq!(
        Template::parse("c?$MTX_QUERY$MTX_QUERY").unwrap().expand(&controls),
        Err(TemplateError::ExpansionTooLong)
    );
}

#[test]
fn what_the_template_names_is_known_before_a_client_arrives() {
    let template = Template::parse("rtsp://h/$G3/$G1/$MTX_PATH").unwrap();
    assert_eq!(template.highest_group(), 3);
    assert!(template.has_placeholders());
    assert!(!Template::parse("rtsp://h/cam").unwrap().has_placeholders());
    assert_eq!(Template::parse("rtsp://h/cam").unwrap().highest_group(), 0);
}

#[test]
fn a_placeholder_in_the_authority_is_found() {
    for in_authority in [
        "rtsp://$G1:554/x",
        "rtsp://host:$G2/x",
        "rtsp://user:$G1@host/x",
        "rtsp://$MTX_PATH/x",
        "rtsp://host$G1/x",
        "$G1://host/x",
        "$G1",
    ] {
        assert!(Template::parse(in_authority).unwrap().placeholder_in_authority(), "{in_authority}");
    }
    for elsewhere in [
        "rtsp://host:554/$G1",
        "rtsp://host/x?a=$G1",
        "rtsp://host/$MTX_PATH",
        "rtsp://host/cam",
        "http://h/a#$G1",
        "rtsp://host?$G1",
    ] {
        assert!(!Template::parse(elsewhere).unwrap().placeholder_in_authority(), "{elsewhere}");
    }
}

#[test]
fn a_group_beyond_the_kept_captures_is_not_read() {
    let many: Vec<String> = (1..=40).map(|n| n.to_string()).collect();
    let context = PathContext::new("x", many, "");
    assert_eq!(context.captures().len(), MAX_CAPTURES);
    assert_eq!(expand("$G32", &context), "32");
    // Group 33 does not exist: group 3 and a `3`.
    assert_eq!(expand("$G33", &context), "33");
}
