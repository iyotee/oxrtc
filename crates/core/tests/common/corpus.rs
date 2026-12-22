//! Reads the tab-separated corpora of `tests/data` (written by
//! `scripts/paths_corpus.py` and `scripts/paths_names.py` from MediaMTX's own
//! validator): `text TAB accepted|refused TAB message`, the text and the
//! message percent-escaped for `%`, tab, newline and the control bytes.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

pub struct Line {
    pub text: String,
    pub accepted: bool,
    pub message: String,
}

fn unescape(escaped: &str) -> String {
    let bytes = escaped.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push(u8::from_str_radix(&escaped[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

pub fn read(file: &str) -> Vec<Line> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.lines()
        .map(|line| {
            let mut columns = line.split('\t');
            let text = unescape(columns.next().unwrap());
            let accepted = match columns.next().unwrap() {
                "accepted" => true,
                "refused" => false,
                other => panic!("{other}"),
            };
            Line { text, accepted, message: unescape(columns.next().unwrap_or("")) }
        })
        .collect()
}
