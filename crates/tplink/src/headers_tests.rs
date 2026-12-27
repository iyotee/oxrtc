#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

#[test]
fn parses_ordinary_headers() {
    let headers = parse(b"Content-Type: application/json\r\nContent-Length: 12\r\n", 16).unwrap();
    assert_eq!(get(&headers, "content-type"), Some("application/json"));
    assert_eq!(get(&headers, "Content-Length"), Some("12"));
    assert_eq!(get(&headers, "missing"), None);
}

#[test]
fn an_empty_block_is_no_headers() {
    assert_eq!(parse(b"", 16).unwrap(), Vec::<(String, String)>::new());
}

#[test]
fn too_many_lines_is_refused() {
    let block = b"a: 1\r\nb: 2\r\nc: 3\r\n";
    assert_eq!(parse(block, 2), Err(HeaderError::TooMany(2)));
}

#[test]
fn a_line_without_a_colon_is_malformed() {
    assert_eq!(parse(b"not-a-header-line\r\n", 16), Err(HeaderError::Malformed));
}

#[test]
fn a_line_over_the_bound_is_malformed() {
    let long = "x: ".to_owned() + &"a".repeat(2000);
    assert_eq!(parse(long.as_bytes(), 16), Err(HeaderError::Malformed));
}

#[test]
fn find_subslice_locates_a_needle_anywhere() {
    assert_eq!(find_subslice(b"abcdef", b"cd"), Some(2));
    assert_eq!(find_subslice(b"abcdef", b"zz"), None);
    assert_eq!(find_subslice(b"abc", b""), None);
    assert_eq!(find_subslice(b"ab", b"abc"), None);
    assert_eq!(find_subslice(b"\r\n\r\nbody", b"\r\n\r\n"), Some(0));
}
