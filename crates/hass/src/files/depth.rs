//! The nesting depth of a JSON text, found without parsing it.
//!
//! `serde_json` stops at 128 levels on its own; Home Assistant's files nest a
//! handful, so the bound here is [`super::MAX_JSON_DEPTH`] and the check runs
//! first, on the bytes, so that a hostile file is refused before anything is
//! built from it.

/// Whether no array or object of `text` is nested more than `limit` levels
/// deep. Strings (with their escapes) are skipped; the text need not be valid
/// JSON, an unbalanced closer just stops counting below zero.
pub(super) fn within(text: &[u8], limit: usize) -> bool {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &byte in text {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > limit {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::within;

    #[test]
    fn counts_arrays_and_objects_not_strings() {
        assert!(within(br#"{"a":[{"b":[1]}]}"#, 4));
        assert!(!within(br#"{"a":[{"b":[1]}]}"#, 3));
        // Brackets inside a string, escaped quotes included, are not nesting.
        assert!(within(br#"{"a":"[[[[[[[[ \" [[[["}"#, 1));
    }

    #[test]
    fn an_unbalanced_closer_does_not_underflow() {
        assert!(within(b"]]]]{{", 2));
        assert!(!within(b"]]]]{{{", 2));
    }
}
