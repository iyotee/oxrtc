//! What of a client's address may be shown: the names of its query, and the
//! values of the two that choose tracks. A stream key, a password or a token
//! can sit in any other, under any name, so every other value is blanked.

/// The query names whose values say nothing secret.
const SHOWN: [&str; 2] = ["video", "audio"];

/// The longest query kept.
const MAX_QUERY: usize = 256;

/// The query of `address` (a `tcUrl`, an application with its query), blanked.
pub(super) fn query(address: &str) -> String {
    let Some((_, query)) = address.split_once('?') else {
        return String::new();
    };
    let mut out = String::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').map_or((pair, None), |(name, value)| (name, Some(value)));
        if !out.is_empty() {
            out.push('&');
        }
        let name = printable(name);
        match value {
            // A bare word can be a key pasted without its name.
            None if SHOWN.contains(&name.as_str()) => out.push_str(&name),
            None => out.push_str("***"),
            Some(value) => {
                out.push_str(&name);
                out.push('=');
                let shown = SHOWN.contains(&name.as_str()) && value.bytes().all(plain);
                out.push_str(if shown { value } else { "***" });
            }
        }
        if out.len() >= MAX_QUERY {
            break;
        }
    }
    out.chars().take(MAX_QUERY).collect()
}

/// What a codec list is written with.
fn plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b',' | b'.' | b'_' | b'-')
}

/// A field of a peer as it may be shown: no control character, cut short.
pub(super) fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(128).collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn only_the_track_choices_keep_their_values() {
        assert_eq!(query("rtmp://h/live"), "");
        assert_eq!(query("live?user=u&pass=hunter2&video=h264"), "user=***&pass=***&video=h264");
        assert_eq!(query("live?token=abc&sEcReT-k3y&audio"), "token=***&***&audio");
        assert_eq!(query("live?video=a?pass=x"), "video=***");
        assert_eq!(printable("FMLE\r\n/3.0"), "FMLE/3.0");
        assert_eq!(printable(&"a".repeat(500)).len(), 128);
    }

    proptest! {
        #[test]
        fn no_value_of_another_name_is_ever_shown(
            name in "[a-z]{1,8}",
            secret in "zq[A-Z0-9]{8}",
            before in "[a-z=&?]{0,40}",
        ) {
            prop_assume!(!SHOWN.contains(&name.as_str()));
            let shown = query(&format!("app?{before}&{name}={secret}"));
            prop_assert!(!shown.contains(&secret), "{shown}");
            prop_assert!(shown.chars().count() <= MAX_QUERY);
        }

        #[test]
        fn any_text_is_taken(text in any::<String>()) {
            prop_assert!(query(&text).chars().count() <= MAX_QUERY);
        }
    }
}
