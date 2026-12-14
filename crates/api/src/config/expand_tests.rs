//! `${NAME}` substitution: go2rtc's grammar, and what a value may not do.

use std::collections::HashMap;

use serde_norway::Value;

use super::*;

fn context(vars: &[(&str, &str)]) -> Context {
    let map: HashMap<String, String> = vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    Context::new(None, Box::new(move |name| map.get(name).cloned()))
}

fn expanded(text: &str, vars: &[(&str, &str)]) -> String {
    expand(text, &context(vars)).map(|e| e.text).unwrap_or_else(|e| format!("ERROR {e}"))
}

fn parsed(text: &str) -> Value {
    serde_norway::from_str(text).unwrap_or(Value::Null)
}

fn field<'a>(tree: &'a Value, key: &str) -> &'a Value {
    tree.get(key).unwrap_or(&Value::Null)
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxrtc-expand-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).ok();
    dir
}

#[test]
fn go2rtcs_grammar_is_read_as_it_is() {
    let text = "a: ${A}\nb: ${B:dflt}\nc: ${C:}\nd: ${D:x:y}\ne: ${E:-b}\n";
    let tree = parsed(&expanded(text, &[("A", "one")]));
    assert_eq!(field(&tree, "a").as_str(), Some("one"));
    assert_eq!(field(&tree, "b").as_str(), Some("dflt"));
    assert_eq!(field(&tree, "c").as_str(), Some(""), "an empty default is an empty text, not null");
    assert_eq!(field(&tree, "d").as_str(), Some("x:y"), "a default may hold a colon");
    assert_eq!(field(&tree, "e").as_str(), Some("-b"), "${{A:-b}} is the default -b, as in go2rtc");
}

#[test]
fn a_set_variable_wins_over_the_default() {
    assert_eq!(expanded("a: ${A:no}\n", &[("A", "yes")]), "a: yes\n");
}

#[test]
fn an_unset_name_without_a_default_stays_as_written_and_is_said() {
    let done = expand("x: 1\ny: ${G2PASS}\n", &context(&[])).unwrap();
    assert_eq!(done.text, "x: 1\ny: ${G2PASS}\n");
    assert_eq!(done.warnings, ["${G2PASS} is not set and has no default, line 2"]);
}

#[test]
fn strict_makes_an_unset_name_an_error_that_names_it_and_its_line() {
    let mut strict = context(&[]);
    strict.strict = true;
    let error = expand("a: 1\nb: ${NOPE}\n", &strict).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(error.contains("${NOPE}") && error.contains("line 2"), "{error}");
}

#[test]
fn two_on_a_line_and_in_a_key_and_in_quotes() {
    let vars = [("U", "admin"), ("P", "s3"), ("K", "garden")];
    let text = "streams:\n  ${K}: rtsp://${U}:${P}@h/x\n  q1: \"${U}\"\n  q2: '${P}'\n";
    let tree = parsed(&expanded(text, &vars));
    let streams = field(&tree, "streams");
    assert_eq!(field(streams, "garden").as_str(), Some("rtsp://admin:s3@h/x"));
    assert_eq!(field(streams, "q1").as_str(), Some("admin"));
    assert_eq!(field(streams, "q2").as_str(), Some("s3"));
}

#[test]
fn a_comment_is_never_substituted() {
    let text = "# ${A} here\na: 1 # and ${A} there\n";
    assert_eq!(expanded(text, &[("A", "secret-value")]), text);
}

#[test]
fn a_block_scalar_takes_the_value_as_it_is_and_indents_its_line_breaks() {
    let text = "a: |\n  one ${A}\n  two\nb: 2\n";
    let out = expanded(text, &[("A", "x\ny")]);
    assert_eq!(out, "a: |\n  one x\n  y\n  two\nb: 2\n");
    assert_eq!(field(&parsed(&out), "a").as_str(), Some("one x\ny\ntwo\n"));
    assert_eq!(field(&parsed(&out), "b").as_i64(), Some(2));
}

#[test]
fn a_number_or_boolean_that_stood_alone_stays_typed() {
    let tree = parsed(&expanded("port: ${PORT:8080}\nflag: ${F:true}\n", &[("F", "false")]));
    assert_eq!(field(&tree, "port").as_i64(), Some(8080));
    assert_eq!(field(&tree, "flag").as_bool(), Some(false));
}

#[test]
fn a_value_cannot_change_the_structure_in_a_plain_scalar() {
    // Each of these would, pasted in, end the line, add a key or close a map.
    for hostile in [
        "a #b",
        "x: y\nz: 1",
        "x: y",
        "k: v # c",
        "- item",
        "[1, 2]",
        "{a: 1}",
        "a, b",
        "'q'",
        "\"q\"",
        "&anchor",
        "*alias",
        "!tag",
        "|",
        ">",
        "@x",
        "`x`",
        "---",
        "...",
        " lead",
        "trail ",
        ":",
        "?x: 1",
        "}",
    ] {
        if hostile.contains('\n') {
            continue;
        }
        let text = "pw: ${P}\nafter: kept\nurl: rtsp://u:${P}@host/x\n";
        let tree = parsed(&expanded(text, &[("P", hostile)]));
        assert_eq!(field(&tree, "pw").as_str(), Some(hostile), "{hostile:?}");
        assert_eq!(field(&tree, "after").as_str(), Some("kept"), "{hostile:?}");
        let url = format!("rtsp://u:{hostile}@host/x");
        assert_eq!(field(&tree, "url").as_str(), Some(url.as_str()), "{hostile:?}");
        assert_eq!(tree.as_mapping().map(serde_norway::Mapping::len), Some(3), "{hostile:?}");
    }
}

#[test]
fn a_value_cannot_change_the_structure_in_a_flow_collection() {
    for hostile in ["a,b", "a]", "a}", "{x: 1}", "p: q", "a #b", "[x"] {
        let text = "m: {pw: ${P}, other: 1}\nl: [${P}, 2]\n";
        let tree = parsed(&expanded(text, &[("P", hostile)]));
        let map = field(&tree, "m");
        assert_eq!(field(map, "pw").as_str(), Some(hostile), "{hostile:?}");
        assert_eq!(field(map, "other").as_i64(), Some(1), "{hostile:?}");
        let list = field(&tree, "l").as_sequence().cloned().unwrap_or_default();
        assert_eq!(list.len(), 2, "{hostile:?}");
        assert_eq!(list.first().and_then(Value::as_str), Some(hostile), "{hostile:?}");
    }
}

#[test]
fn a_quote_in_the_value_is_escaped_for_the_quote_it_stands_in() {
    let hostile = "a\"b'c\\d";
    let tree = parsed(&expanded("d: \"${P}\"\ns: '${P}'\n", &[("P", hostile)]));
    assert_eq!(field(&tree, "d").as_str(), Some(hostile));
    assert_eq!(field(&tree, "s").as_str(), Some(hostile));
}

#[test]
fn a_line_break_is_refused_outside_a_block_scalar_and_escaped_in_double_quotes() {
    let error = expanded("a: ${P}\n", &[("P", "x\ny")]);
    assert!(error.starts_with("ERROR") && error.contains("line break") && error.contains("line 1"), "{error}");
    assert!(!error.contains('y') || !error.contains("x\n"), "{error}");
    let tree = parsed(&expanded("a: \"${P}\"\n", &[("P", "x\ny\tz")]));
    assert_eq!(field(&tree, "a").as_str(), Some("x\ny\tz"));
    assert!(expanded("a: '${P}'\n", &[("P", "x\ny")]).starts_with("ERROR"));
}

#[test]
fn a_control_character_is_refused_whatever_the_context() {
    for text in ["a: ${P}\n", "a: \"${P}\"\n", "a: |\n  ${P}\n"] {
        let error = expanded(text, &[("P", "x\u{7}y")]);
        assert!(error.starts_with("ERROR") && error.contains("U+0007") && !error.contains("xy"), "{error}");
    }
}

#[test]
fn nothing_is_expanded_twice() {
    let tree = parsed(&expanded("a: ${A}\n", &[("A", "${B}"), ("B", "again")]));
    assert_eq!(field(&tree, "a").as_str(), Some("${B}"));
}

#[test]
fn a_name_that_is_not_a_name_is_never_looked_up() {
    for name in ["../../etc/passwd", "a/b", "a b", "..", ".", &"n".repeat(MAX_NAME + 1)] {
        let text = format!("a: ${{{name}}}\n");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = std::sync::Arc::clone(&seen);
        let context = Context::new(
            Some(PathBuf::from("/nonexistent-credentials")),
            Box::new(move |n| {
                log.lock().map(|mut l| l.push(n.to_owned())).ok();
                Some("found".to_owned())
            }),
        );
        let done = expand(&text, &context).unwrap();
        assert_eq!(done.text, text, "{name}: left as written");
        assert_eq!(done.warnings.len(), 1, "{name}");
        assert!(seen.lock().map(|l| l.is_empty()).unwrap_or(false), "{name} was looked up");
    }
}

#[test]
fn the_env_section_of_an_earlier_file_is_seen_by_a_later_one() {
    let mut context = context(&[("PASS", "from-process")]);
    assert!(context.learn_env("env:\n  PASS: from-env-section\n  PORT: 8554\n").is_empty());
    assert_eq!(expand("a: ${PASS}\nb: ${PORT}\n", &context).unwrap().text, "a: from-env-section\nb: 8554\n");
}

#[test]
fn an_env_section_that_does_not_parse_or_is_not_a_map_adds_nothing() {
    let mut context = context(&[]);
    assert!(context.learn_env("env: [a, b\n").is_empty());
    assert!(context.learn_env("env: just text\n").is_empty());
    assert_eq!(expand("a: ${A}\n", &context).unwrap().text, "a: ${A}\n");
}

#[test]
fn the_env_section_is_read_by_name_not_by_a_bad_name() {
    let mut context = context(&[]);
    let said = context.learn_env("env:\n  GOOD_1: value-one\n  ../bad: value-two\n  LIST: [a]\n");
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(expand("a: ${GOOD_1}\n", &context).unwrap().text, "a: value-one\n");
}

#[test]
fn a_credential_file_comes_before_the_process_and_after_the_env_section() {
    let dir = temp("order");
    std::fs::write(dir.join("PASS"), "  from-credential\n").unwrap();
    std::fs::write(dir.join("ONLY"), "only-in-credential").unwrap();
    let mut context = Context::new(Some(dir.clone()), Box::new(|_| Some("from-process".to_owned())));
    assert_eq!(
        expand("a: ${PASS}\nb: ${ONLY}\nc: ${NOFILE}\n", &context).unwrap().text,
        "a: from-credential\nb: only-in-credential\nc: from-process\n"
    );
    context.learn_env("env:\n  PASS: from-env\n");
    assert_eq!(expand("a: ${PASS}\n", &context).unwrap().text, "a: from-env\n");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_credential_that_is_too_large_or_not_a_file_is_refused_and_the_process_answers() {
    let dir = temp("refused");
    std::fs::write(dir.join("BIG"), vec![b'x'; usize::try_from(MAX_CREDENTIAL_BYTES).unwrap_or(0) + 1]).unwrap();
    std::fs::create_dir(dir.join("DIR")).unwrap();
    let context = Context::new(Some(dir.clone()), Box::new(|_| None));
    for name in ["BIG", "DIR"] {
        let done = expand(&format!("a: ${{{name}}}\n"), &context).unwrap();
        assert_eq!(done.text, format!("a: ${{{name}}}\n"));
        assert_eq!(done.warnings.len(), 2, "{name}: {:?}", done.warnings);
        assert!(done.warnings.first().is_some_and(|w| w.contains(name)), "{:?}", done.warnings);
    }
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
#[test]
fn a_symlink_that_leaves_the_credentials_directory_is_not_followed() {
    let dir = temp("link");
    let outside = temp("link-outside");
    std::fs::write(outside.join("secret"), "outside").unwrap();
    std::fs::write(dir.join("real"), "inside").unwrap();
    std::os::unix::fs::symlink(outside.join("secret"), dir.join("ESCAPE")).unwrap();
    std::os::unix::fs::symlink(dir.join("real"), dir.join("INSIDE")).unwrap();
    let context = Context::new(Some(dir.clone()), Box::new(|_| None));
    assert_eq!(expand("a: ${ESCAPE}\n", &context).unwrap().text, "a: ${ESCAPE}\n");
    assert_eq!(expand("a: ${INSIDE}\n", &context).unwrap().text, "a: inside\n");
    std::fs::remove_dir_all(dir).ok();
    std::fs::remove_dir_all(outside).ok();
}

#[test]
fn every_substituted_value_is_hidden_from_now_on() {
    let value = "hidden-by-expand-7731";
    expand("a: ${H}\n", &context(&[("H", value)])).unwrap();
    assert_eq!(oxrtc_core::spec::redact(&format!("failed with {value}")), "failed with ***");
}

#[test]
fn the_number_of_expressions_and_the_size_are_bounded() {
    let many = "a: ${X:1}\n".repeat(MAX_EXPRESSIONS + 1);
    assert!(expanded(&many, &[]).starts_with("ERROR"));
    let big = "a: ${X}\n";
    let value = "v".repeat(MAX_EXPANDED_BYTES);
    assert!(expanded(big, &[("X", &value)]).starts_with("ERROR"));
}

#[test]
fn expressions_are_found_as_go2rtcs_pattern_finds_them() {
    assert_eq!(expression_at("${A}", 0).map(|e| (e.name, e.default, e.end)), Some(("A", None, 4)));
    assert_eq!(expression_at("${A:b}", 0).map(|e| (e.name, e.default)), Some(("A", Some("b"))));
    assert_eq!(
        expression_at("${:b}", 0).map(|e| (e.name, e.default)),
        Some((":b", None)),
        "a colon at 0 is part of the name"
    );
    assert!(expression_at("${}", 0).is_none());
    assert!(expression_at("${a{b}", 0).is_none());
    assert!(expression_at("${a\nb}", 0).is_none());
    assert!(expression_at("$ {a}", 0).is_none());
    assert_eq!(expression_at("x${A}", 1).map(|e| e.start), Some(1));
}

#[test]
fn a_multibyte_text_survives() {
    let tree = parsed(&expanded("n: \"é${A}ü\"\nm: x${A}é\n", &[("A", "ß")]));
    assert_eq!(field(&tree, "n").as_str(), Some("éßü"));
    assert_eq!(field(&tree, "m").as_str(), Some("xßé"));
}

/// Found by the fuzz harness: `[0:?, z]` is not a flow sequence of two
/// scalars to YAML, so a colon in a value quotes it in a flow collection.
#[test]
fn a_colon_in_a_value_is_quoted_in_a_flow_collection() {
    for value in ["0:?", "a:b", "rtsp://h:554/x", "?!", "-x"] {
        let tree = parsed(&expanded("k: [${V}, z]\nm: {a: ${V}}\n", &[("V", value)]));
        assert_eq!(field(&tree, "k").get(0).and_then(Value::as_str), Some(value), "{value}");
        assert_eq!(field(field(&tree, "m"), "a").as_str(), Some(value), "{value}");
    }
}
