//! The identifier of a `/v3` route, read as MediaMTX reads it: with Go's
//! `github.com/google/uuid` `Parse`, whose five forms it accepts and whose
//! refusals (`invalid UUID length: 5`, `invalid UUID format`) it answers
//! verbatim - a client written for MediaMTX tells them apart.

use crate::paths_query::go_quote;

/// Reads `text` as `uuid.Parse` does: `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`,
/// the same with a `urn:uuid:` prefix (any case), in braces (the braces are
/// not checked, as in Go), or 32 hex digits with no hyphen. The refusal is
/// Go's message, which names a length or the prefix and never echoes more of
/// the value than the nine bytes of a wrong prefix.
pub(crate) fn parse(text: &str) -> Result<[u8; 16], String> {
    let invalid = || "invalid UUID format".to_owned();
    let bytes = text.as_bytes();
    let body: &[u8] = match bytes.len() {
        36 => bytes,
        45 => {
            let (prefix, rest) = bytes.split_at(9);
            if !prefix.eq_ignore_ascii_case(b"urn:uuid:") {
                return Err(format!("invalid urn prefix: {}", go_quote(&String::from_utf8_lossy(prefix))));
            }
            rest
        }
        38 => bytes.get(1..).unwrap_or_default(),
        32 => {
            let mut out = [0u8; 16];
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = bytes.get(i * 2..i * 2 + 2).and_then(byte).ok_or_else(invalid)?;
            }
            return Ok(out);
        }
        other => return Err(format!("invalid UUID length: {other}")),
    };
    if [8, 13, 18, 23].iter().any(|at| body.get(*at) != Some(&b'-')) {
        return Err(invalid());
    }
    let mut out = [0u8; 16];
    const AT: [usize; 16] = [0, 2, 4, 6, 9, 11, 14, 16, 19, 21, 24, 26, 28, 30, 32, 34];
    for (slot, at) in out.iter_mut().zip(AT) {
        *slot = body.get(at..at + 2).and_then(byte).ok_or_else(invalid)?;
    }
    Ok(out)
}

fn byte(pair: &[u8]) -> Option<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok());
    Some((digit(*pair.first()?)? << 4) | digit(*pair.get(1)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b4a6c1e-9d3f-4a2b-8c5d-123456789abc";

    #[test]
    fn the_five_forms_read_the_same_bytes() {
        let plain = parse(ID).unwrap();
        assert_eq!(parse(&format!("urn:uuid:{ID}")).unwrap(), plain);
        assert_eq!(parse(&format!("URN:UUID:{ID}")).unwrap(), plain);
        assert_eq!(parse(&format!("{{{ID}}}")).unwrap(), plain);
        assert_eq!(parse(&ID.replace('-', "")).unwrap(), plain);
        assert_eq!(parse(&ID.to_uppercase()).unwrap(), plain);
        assert_eq!(plain[0], 0x0b);
        assert_eq!(plain[15], 0xbc);
    }

    #[test]
    fn the_refusals_are_the_words_of_the_go_library() {
        assert_eq!(parse("").unwrap_err(), "invalid UUID length: 0");
        assert_eq!(parse("abc").unwrap_err(), "invalid UUID length: 3");
        assert_eq!(parse(&format!("{ID}0")).unwrap_err(), "invalid UUID length: 37");
        assert_eq!(parse(&ID.replace('-', "_")).unwrap_err(), "invalid UUID format");
        assert_eq!(parse(&ID.replace('9', "z")).unwrap_err(), "invalid UUID format");
        assert_eq!(parse(&"g".repeat(32)).unwrap_err(), "invalid UUID format");
        assert_eq!(parse(&format!("urn:uuix:{ID}")).unwrap_err(), r#"invalid urn prefix: "urn:uuix:""#);
    }

    #[test]
    fn a_multibyte_value_is_a_length_never_a_panic() {
        assert!(parse(&"é".repeat(18)).is_err());
        assert!(parse(&"é".repeat(16)).is_err());
        assert!(parse(&format!("{}é", "a".repeat(35))).is_err());
    }
}
