//! The `a=fmtp` line's `key=value` pairs, as the families of [`super`] read them.

/// The value of `key` in an fmtp parameter string (`a; b=c; d = e`), compared
/// without case; the first occurrence wins.
pub(super) fn param<'a>(fmtp: &'a str, key: &str) -> Option<&'a str> {
    fmtp.split(';').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        name.trim().eq_ignore_ascii_case(key).then(|| value.trim())
    })
}

/// The bytes of a hexadecimal string (`0a1B`), or `None` for an odd length or
/// a character that is not a digit.
pub(super) fn hex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    let (pairs, _) = digits.as_chunks::<2>();
    pairs
        .iter()
        .map(|&[high, low]| {
            let high = char::from(high).to_digit(16)?;
            let low = char::from(low).to_digit(16)?;
            u8::try_from(high * 16 + low).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pairs_in_either_order_and_spacing() {
        let fmtp = "profile-level-id=1; config=000001B0F1";
        assert_eq!(param(fmtp, "config"), Some("000001B0F1"));
        assert_eq!(param(fmtp, "CONFIG"), Some("000001B0F1"));
        assert_eq!(param("config = 40;cpresent=0", "cpresent"), Some("0"));
        assert_eq!(param(fmtp, "object"), None);
        assert_eq!(param("config", "config"), None);
    }

    #[test]
    fn hex_decodes_and_refuses() {
        assert_eq!(hex("000001B0f1"), Some(vec![0, 0, 1, 0xB0, 0xF1]));
        assert_eq!(hex(""), Some(vec![]));
        assert_eq!(hex("abc"), None);
        assert_eq!(hex("zz"), None);
        assert_eq!(hex("é1"), None);
    }
}
