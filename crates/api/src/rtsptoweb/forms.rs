//! What the RTSPtoWeb routes read: stream ids, the JSON of a stream or a
//! channel, the base64 form of an offer. Every parser here takes bytes from
//! the network and answers a value or a plain reason, never a panic; ids,
//! names and addresses are bounded before anything is built from them.

use oxrtc_core::spec::MAX_SPEC_LEN;

/// Longest stream id, in characters.
pub const MAX_ID_LEN: usize = 64;
/// Longest stream or channel name a body may carry, in characters.
pub const MAX_LABEL_LEN: usize = 128;
/// Longest channel number the routes read (`/channel/<n>/...`).
const MAX_CHANNEL_LEN: usize = 8;

/// A stream id: 1 to [`MAX_ID_LEN`] characters of letters, digits and
/// `- _ . :` (a Home Assistant id, a base32 digest or an entity id).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        // `.`, `..` and `:` are not names (a dot segment), nor is `_publish`.
        && oxrtc_core::hub::validate_name(&stream_name(id)).is_ok()
}

/// The name of the hub stream an id stands for: the id itself, a `:` (which
/// no stream name may hold) written `.`. Two ids that give the same name
/// cannot both be made (the second is refused as a name taken).
pub fn stream_name(id: &str) -> String {
    id.replace(':', ".")
}

/// Whether the channel of a route is the only one there is: `0`.
pub fn is_first_channel(channel: &str) -> bool {
    channel == "0"
}

/// A channel number as the routes spell it: digits only, bounded.
pub fn valid_channel(channel: &str) -> bool {
    !channel.is_empty() && channel.len() <= MAX_CHANNEL_LEN && channel.bytes().all(|b| b.is_ascii_digit())
}

/// What a stream's or channel's body defines.
#[derive(Clone, PartialEq, Eq)]
pub struct Definition {
    /// The stream's name as the client gave it (shown back, never a stream name).
    pub name: Option<String>,
    /// Channel 0's name.
    pub channel_name: Option<String>,
    /// Channel 0's source address, credentials included: never shown.
    pub url: String,
}

impl std::fmt::Debug for Definition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Definition")
            .field("name", &self.name)
            .field("channel_name", &self.channel_name)
            .field("url", &oxrtc_core::spec::redact(&self.url))
            .finish()
    }
}

fn label(value: Option<&serde_json::Value>, what: &str) -> Result<Option<String>, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(text)) => {
            if text.chars().count() > MAX_LABEL_LEN || text.chars().any(char::is_control) {
                return Err(format!("{what} is at most {MAX_LABEL_LEN} characters, none of them a control"));
            }
            Ok((!text.is_empty()).then(|| text.clone()))
        }
        Some(_) => Err(format!("{what} is a string")),
    }
}

fn url(value: Option<&serde_json::Value>) -> Result<String, String> {
    let text = match value {
        Some(serde_json::Value::String(text)) if !text.trim().is_empty() => text.trim(),
        _ => return Err("the channel's url is required".to_owned()),
    };
    if text.len() > MAX_SPEC_LEN || text.chars().any(char::is_control) {
        return Err(format!("the channel's url is at most {MAX_SPEC_LEN} bytes, with no control character"));
    }
    Ok(text.to_owned())
}

fn object(body: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    match serde_json::from_slice(body) {
        Ok(serde_json::Value::Object(map)) => Ok(map),
        _ => Err("the body is not a JSON object".to_owned()),
    }
}

/// The body of `POST /stream/<id>/add` and `/edit`:
/// `{"name": ..., "channels": {"0": {"name": ..., "url": ...}}}`. Channel `0`
/// is the only one a stream here has (one source a stream); any other is
/// refused with the reason. Fields RTSPtoWeb has and this does not use
/// (`on_demand`, `debug`, `audio`) are left out of the reading.
pub fn definition(body: &[u8]) -> Result<Definition, String> {
    let map = object(body)?;
    let name = label(map.get("name"), "name")?;
    let channels = match map.get("channels") {
        Some(serde_json::Value::Object(channels)) if !channels.is_empty() => channels,
        _ => return Err("channels is required: {\"0\": {\"url\": ...}}".to_owned()),
    };
    if channels.keys().any(|key| !is_first_channel(key)) {
        return Err("a stream has one channel, 0: one source a stream".to_owned());
    }
    let Some(serde_json::Value::Object(zero)) = channels.get("0") else {
        return Err("channels.0 is required".to_owned());
    };
    Ok(Definition { name, channel_name: label(zero.get("name"), "the channel's name")?, url: url(zero.get("url"))? })
}

/// The body of `POST /stream/<id>/channel/<n>/add` and `/edit`:
/// `{"name": ..., "url": ...}`.
pub fn channel_definition(body: &[u8]) -> Result<Definition, String> {
    let map = object(body)?;
    Ok(Definition { name: None, channel_name: label(map.get("name"), "name")?, url: url(map.get("url"))? })
}

/// The SDP of the form of `POST /stream/<id>/channel/<n>/webrtc`: the offer
/// in base64 in the field `data` (RTSPtoWeb's, which the client library of
/// Home Assistant sends).
pub fn offer(body: &[u8]) -> Result<String, String> {
    let data = form_urlencoded::parse(body).find(|(key, _)| key == "data").map(|(_, value)| value.into_owned());
    let data = data.ok_or_else(|| "the form has no data".to_owned())?;
    let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data.trim())
        .map_err(|_| "data is not base64".to_owned())?;
    String::from_utf8(decoded).map_err(|_| "the offer is not UTF-8".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_bounded_and_plain() {
        for good in ["a", "camera.front", "ABC-123_x:y", &"a".repeat(MAX_ID_LEN)] {
            assert!(valid_id(good), "{good}");
        }
        for bad in
            ["", "a b", "a/b", "a?b", "é", "../x", "a\n", ".", "..", ":", "::", "_publish", &"a".repeat(MAX_ID_LEN + 1)]
        {
            assert!(!valid_id(bad), "{bad:?}");
        }
        assert_eq!(stream_name("camera:front"), "camera.front");
    }

    #[test]
    fn a_stream_body_is_read_as_rtsptoweb_writes_it() {
        let body =
            br#"{"name":"cam","channels":{"0":{"name":"ch1","url":"rtsp://u:p@h/x","on_demand":true}},"debug":false}"#;
        let read = definition(body).unwrap();
        assert_eq!(read.name.as_deref(), Some("cam"));
        assert_eq!(read.channel_name.as_deref(), Some("ch1"));
        assert_eq!(read.url, "rtsp://u:p@h/x");
        assert!(!format!("{read:?}").contains("p@h"), "the credential is not in a Debug");
    }

    #[test]
    fn a_body_that_is_not_a_stream_is_refused_with_its_reason() {
        for (body, reason) in [
            (&b"[]"[..], "not a JSON object"),
            (b"{", "not a JSON object"),
            (b"{}", "channels is required"),
            (br#"{"channels":{}}"#, "channels is required"),
            (br#"{"channels":{"1":{"url":"rtsp://h/x"}}}"#, "one channel"),
            (br#"{"channels":{"0":{"url":"rtsp://h/x"},"1":{"url":"rtsp://h/y"}}}"#, "one channel"),
            (br#"{"channels":{"0":{}}}"#, "url is required"),
            (br#"{"channels":{"0":{"url":3}}}"#, "url is required"),
            (br#"{"name":3,"channels":{"0":{"url":"rtsp://h/x"}}}"#, "name is a string"),
            (br#"{"channels":{"0":"rtsp://h/x"}}"#, "channels.0 is required"),
        ] {
            let error = definition(body).unwrap_err();
            assert!(error.contains(reason), "{}: {error}", String::from_utf8_lossy(body));
        }
        let long = format!(r#"{{"channels":{{"0":{{"url":"{}"}}}}}}"#, "a".repeat(MAX_SPEC_LEN + 1));
        assert!(definition(long.as_bytes()).unwrap_err().contains("at most"));
        let named =
            format!(r#"{{"name":"{}","channels":{{"0":{{"url":"rtsp://h/x"}}}}}}"#, "n".repeat(MAX_LABEL_LEN + 1));
        assert!(definition(named.as_bytes()).is_err());
    }

    #[test]
    fn an_offer_is_the_base64_in_data() {
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "v=0\r\n");
        assert_eq!(offer(format!("data={}", data.replace('=', "%3D")).as_bytes()).unwrap(), "v=0\r\n");
        for bad in ["", "x=1", "data=%%%", "data=a"] {
            assert!(offer(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(offer(&[b'd', b'a', b't', b'a', b'=', 0xff]).is_err() || offer(&[0xff]).is_err());
    }

    #[test]
    fn a_channel_body_has_a_url() {
        let read = channel_definition(br#"{"name":"main","url":"rtsp://h/x"}"#).unwrap();
        assert_eq!((read.channel_name.as_deref(), read.url.as_str()), (Some("main"), "rtsp://h/x"));
        assert!(channel_definition(br#"{"name":"main"}"#).is_err());
        assert!(valid_channel("0") && valid_channel("12") && !valid_channel("") && !valid_channel("a"));
    }
}
