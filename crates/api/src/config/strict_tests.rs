//! `app.strict` and `--strict` (F22LD3): the warnings that name an unknown key
//! or a variable that is not set become errors, and nothing else does.

use super::*;

fn load(pieces: &[&str]) -> Result<LoadedTree, ConfigError> {
    let layers: Vec<Layer> =
        pieces.iter().map(|p| Layer::of_argument(p).unwrap_or(Layer::Inline((*p).to_owned()))).collect();
    load_layers_tree(&layers)
}

#[test]
fn an_unknown_key_is_a_warning_unless_strict() {
    let loose = load(&["{api: {allow_unauthenticated: true}, bogus: 1}"]).expect("go2rtc files run");
    assert_eq!(loose.strict_warnings().len(), 1, "{:?}", loose.warnings);
    let error = load(&["{api: {allow_unauthenticated: true}, bogus: 1, app: {strict: true}}"])
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(error.contains("app.strict") && error.contains("unknown key") && error.contains("bogus"), "{error}");
}

#[test]
fn strict_given_by_a_later_piece_wins_over_a_file_that_says_false() {
    let error = load(&["{app: {strict: false}, api: {allow_unauthenticated: true}, x: 1}", "app.strict=true"])
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(error.contains("unknown key x"), "{error}");
    assert!(load(&["{api: {allow_unauthenticated: true}, x: 1, app: {strict: true}}", "app.strict=false"]).is_ok());
}

#[test]
fn an_unset_variable_is_refused_under_strict_and_names_no_value() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("c.yaml");
    let text = "api: {allow_unauthenticated: true}\nlog: {level: '${OXRTC_LD3_SURELY_UNSET_A}'}\n";
    std::fs::write(&path, text).expect("written");
    let loose = load_layers_tree(&[Layer::File(path.clone())]).expect("a warning");
    assert!(loose.strict_warnings().iter().any(|w| w.contains("OXRTC_LD3_SURELY_UNSET_A")), "{:?}", loose.warnings);
    std::fs::write(&path, format!("{text}app: {{strict: true}}\n")).expect("written");
    let error = load_layers_tree(&[Layer::File(path)]).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(error.contains("OXRTC_LD3_SURELY_UNSET_A") && error.contains("not set"), "{error}");
}

#[test]
fn many_warnings_are_counted_not_all_listed() {
    let keys: String = (0..9).map(|i| format!("k{i}: 1\n")).collect();
    let text = format!("api: {{allow_unauthenticated: true}}\napp: {{strict: true}}\n{keys}");
    let error = load_layers_tree(&[Layer::Inline(text)]).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(error.contains("and 4 more"), "{error}");
}

#[test]
fn a_warning_of_another_kind_is_never_strict() {
    assert!(is_strict_warning("unknown key api.x ignored"));
    assert!(is_strict_warning("source 2 (a.yaml): unknown key log.x ignored"));
    assert!(is_strict_warning("${HOST} is not set and has no default, line 3"));
    assert!(!is_strict_warning("env: FOO is not a name"));
}
