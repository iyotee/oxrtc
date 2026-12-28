#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;
use crate::mediamtx;

fn url(text: &str) -> Result<Template, TemplateError> {
    Template::parse(text, Context::Url)
}

#[test]
fn both_spellings_name_the_same_variable() {
    let a = Template::parse("{stream}", Context::Text).unwrap();
    let b = Template::parse("$MTX_PATH", Context::Text).unwrap();
    let c = Template::parse("${MTX_PATH}", Context::Text).unwrap();
    let d = Template::parse("$RTSP_PATH", Context::Text).unwrap();
    for t in [&a, &b, &c, &d] {
        assert_eq!(t.variables().collect::<Vec<_>>(), vec![Var::Stream]);
    }
}

#[test]
fn every_variable_of_mediamtx_is_a_variable_here() {
    for row in mediamtx::HOOKS {
        for variable in mediamtx::PATH_VARIABLES.iter().chain(row.variables) {
            if variable.name == "G1..Gn" {
                for n in 1..=9u8 {
                    assert_eq!(Var::from_mtx(&format!("G{n}")), Some(Var::Group(n)));
                }
                continue;
            }
            assert!(Var::from_mtx(variable.name).is_some(), "{}", variable.name);
            let template = Template::parse(&format!("${}", variable.name), Context::Text).unwrap();
            assert_eq!(template.variables().count(), 1, "{}", variable.name);
        }
    }
}

#[test]
fn every_name_round_trips() {
    for name in known_names() {
        let var = Var::from_name(name).unwrap();
        assert_eq!(var.name(), name);
        let t = Template::parse(&format!("{{{name}}}"), Context::Text).unwrap();
        assert_eq!(t.variables().collect::<Vec<_>>(), vec![var]);
    }
}

#[test]
fn an_unknown_name_is_an_error_that_lists_the_known_ones() {
    let error = Template::parse("hello {strem}", Context::Text).unwrap_err();
    let said = error.to_string();
    assert!(said.contains("`strem`") && said.contains("stream") && said.contains("reader_type"), "{said}");
    let error = Template::parse("$MTX_NOPE", Context::Text).unwrap_err();
    assert!(matches!(error, TemplateError::Unknown(_)));
    assert!(Template::parse("$RTSP_NOPE", Context::Text).is_err());
}

#[test]
fn a_hostile_unknown_name_is_not_echoed() {
    let error = Template::parse(&format!("{{{}}}", "a".repeat(100)), Context::Text).unwrap_err();
    assert!(!error.to_string().contains(&"a".repeat(40)));
}

#[test]
fn a_brace_that_opens_no_variable_is_a_literal_so_json_is_written_as_it_is() {
    let t = Template::parse(r#"{"text": "{event} on {stream}", "n": {seq}}"#, Context::Json).unwrap();
    assert_eq!(t.variables().collect::<Vec<_>>(), vec![Var::Event, Var::Stream, Var::Seq]);
    let t = Template::parse("{} { x } {a b} {", Context::Text).unwrap();
    assert!(t.is_static());
    assert_eq!(t.render(&crate::render::Vars::new()), "{} { x } {a b} {");
}

#[test]
fn a_double_brace_writes_a_literal_one() {
    let t = Template::parse("{{stream}", Context::Text).unwrap();
    assert!(t.is_static());
    assert_eq!(t.render(&crate::render::Vars::new()), "{stream}");
}

#[test]
fn a_dollar_that_is_no_mediamtx_name_is_a_literal() {
    for text in ["cost $5", "$", "$$", "$HOME", "a$b", "${HOME}", "$G0", "$g1"] {
        let t = Template::parse(text, Context::Text).unwrap();
        assert!(t.is_static(), "{text}");
        assert_eq!(t.render(&crate::render::Vars::new()), text);
    }
}

#[test]
fn a_group_is_one_digit() {
    let t = Template::parse("$G1x$G2${G3}4", Context::Text).unwrap();
    assert_eq!(t.variables().collect::<Vec<_>>(), vec![Var::Group(1), Var::Group(2), Var::Group(3)]);
}

#[test]
fn an_unclosed_dollar_brace_is_an_error() {
    assert_eq!(Template::parse("${MTX_PATH", Context::Text), Err(TemplateError::Unclosed));
}

#[test]
fn raw_is_refused_in_a_url_and_a_header_and_allowed_in_a_body() {
    assert_eq!(url("http://h/{stream|raw}"), Err(TemplateError::RawNotAllowed));
    assert_eq!(Template::parse("{error|raw}", Context::Header), Err(TemplateError::RawNotAllowed));
    assert!(Template::parse("{error|raw}", Context::Text).is_ok());
    assert!(Template::parse("{error|raw}", Context::Json).is_ok());
    assert_eq!(Template::parse("{error|nope}", Context::Text), Err(TemplateError::UnknownFilter));
}

#[test]
fn a_variable_in_the_scheme_host_or_port_of_a_url_is_refused() {
    for text in [
        "{stream}://h/x",
        "http://{stream}/x",
        "http://h:{rtsp_port}/x",
        "http://h{stream}/x",
        "$MTX_PATH",
        "htt{stream}://h",
        "http://h$MTX_PATH",
    ] {
        assert_eq!(url(text), Err(TemplateError::InAuthority), "{text}");
    }
    for text in ["http://h/{stream}", "http://h?q={stream}", "http://h:80/a?b=$MTX_PATH", "https://h/#{stream}"] {
        assert!(url(text).is_ok(), "{text}");
    }
}

#[test]
fn the_length_and_variable_limits_are_enforced() {
    assert!(url(&format!("http://h/{}", "a".repeat(MAX_URL_BYTES - 9))).is_ok());
    assert!(matches!(url(&format!("http://h/{}", "a".repeat(MAX_URL_BYTES))), Err(TemplateError::TooLong(_))));
    assert!(Template::parse(&"a".repeat(MAX_BODY_BYTES), Context::Text).is_ok());
    assert!(Template::parse(&"a".repeat(MAX_BODY_BYTES + 1), Context::Text).is_err());
    assert!(Template::parse(&"b".repeat(MAX_HEADER_BYTES + 1), Context::Header).is_err());
    let many = "{seq}".repeat(MAX_VARIABLES);
    assert!(Template::parse(&many, Context::Text).is_ok());
    assert_eq!(Template::parse(&format!("{many}{{seq}}"), Context::Text), Err(TemplateError::TooManyVariables));
}

#[test]
fn debug_never_prints_the_text() {
    let t = url("http://h/SECRETTOKEN").unwrap();
    assert!(!format!("{t:?}").contains("SECRETTOKEN"));
}

proptest! {
    #[test]
    fn any_text_parses_or_errors_and_never_panics(text in "\\PC{0,400}") {
        for context in [Context::Url, Context::Header, Context::Json, Context::Form, Context::Text] {
            let _ = Template::parse(&text, context);
        }
    }

    #[test]
    fn a_text_of_template_characters_never_panics(text in "[{}$|a-zA-Z0-9_ /:?#=&]{0,200}") {
        for context in [Context::Url, Context::Text] {
            if let Ok(t) = Template::parse(&text, context) {
                let _ = t.render(&crate::render::Vars::new());
            }
        }
    }
}

#[test]
fn a_header_text_with_a_control_character_is_refused_at_load() {
    for text in ["a\r\nX-Evil: 1", "a\u{1}b", "tab\there", "\0"] {
        assert_eq!(Template::parse(text, Context::Header).unwrap_err(), TemplateError::ControlInHeader, "{text:?}");
    }
    assert!(Template::parse("Bearer {stream}", Context::Header).is_ok());
}
