use super::*;

#[test]
fn a_duplicate_key_is_refused_at_every_depth() {
    assert_eq!(parse(br#"{"exp":1,"exp":2}"#), Err(JsonError::DuplicateKey));
    assert_eq!(parse(br#"{"a":{"b":1,"b":1}}"#), Err(JsonError::DuplicateKey));
    assert_eq!(parse(br#"[{"x":1},{"y":1,"y":2}]"#), Err(JsonError::DuplicateKey));
    // the same key in two sibling objects is fine
    assert!(parse(br#"[{"x":1},{"x":2}]"#).is_ok());
}

#[test]
fn a_key_written_with_an_escape_still_collides() {
    // "exp" is "exp": two parsers that compare the raw text would keep both
    assert_eq!(parse(br#"{"exp":1,"exp":2}"#), Err(JsonError::DuplicateKey));
}

#[test]
fn trailing_bytes_and_garbage_are_refused() {
    assert_eq!(parse(br#"{"a":1}x"#), Err(JsonError::Invalid));
    assert_eq!(parse(br#"{"a":1}{"a":2}"#), Err(JsonError::Invalid));
    assert_eq!(parse(b""), Err(JsonError::Invalid));
    assert_eq!(parse(&[0xff, 0xfe]), Err(JsonError::Invalid));
    assert_eq!(parse(br#"{"a":"#), Err(JsonError::Invalid));
}

#[test]
fn a_value_reads_as_serde_json_reads_it() {
    let value = parse(br#" {"a":[1,2.5,"s",null,true],"b":{"c":-3}} "#).unwrap();
    assert_eq!(value["a"][1], 2.5);
    assert_eq!(value["b"]["c"], -3);
    assert!(value["a"][3].is_null());
}

#[test]
fn an_object_is_required_where_one_is_asked() {
    assert!(parse_object(b"[]").is_err());
    assert!(parse_object(b"1").is_err());
    assert!(parse_object(b"{}").is_ok());
}

#[test]
fn deep_nesting_is_refused_without_a_crash() {
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    assert_eq!(parse(deep.as_bytes()), Err(JsonError::Invalid));
}
