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
/// Longest address `POST /stream` takes to make a stream from (HASSHM2): a
/// camera's address is far shorter, and a stream made by a request is the
/// narrow door.
pub const MAX_FORM_URL_LEN: usize = 2048;
/// The prefix of the name of a stream `POST /stream` made.
pub const EPHEMERAL_PREFIX: &str = "rtspw_";
/// Ids the routes of the older server own as a path segment
/// (`/stream/receiver/<id>`, `/stream/codec/<id>`): no stream is made under them.
const RESERVED_IDS: [&str; 2] = ["receiver", "codec"];

/// What an id may be, for the answer that refuses one.
pub const ID_RULE: &str = "a stream id is 1 to 64 characters of letters, digits, - _ . and :";

/// A stream id: 1 to [`MAX_ID_LEN`] characters of letters, digits and
/// `- _ . :` (a Home Assistant id, a base32 digest or an entity id).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !RESERVED_IDS.contains(&id)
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
    definition_of(&object(body)?)
}

/// A stream's definition read from its JSON object (one entry of a batch).
pub fn definition_of(map: &serde_json::Map<String, serde_json::Value>) -> Result<Definition, String> {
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

/// One stream of a batch: its id and its definition, or why it is not readable.
pub type BatchItem = (String, Result<Definition, String>);

/// Most streams one batch request may carry.
pub const MAX_BATCH: usize = 256;

/// The body of `POST /streams/multi/control/add`: `{"streams": {"<id>":
/// <a stream's body>, ...}}`, at most [`MAX_BATCH`] of them. A stream whose
/// body is not readable is carried with its reason, so that the others are
/// still made, as RTSPtoWeb answers each.
pub fn batch_add(body: &[u8]) -> Result<Vec<BatchItem>, String> {
    let map = object(body)?;
    let Some(serde_json::Value::Object(streams)) = map.get("streams") else {
        return Err("streams is required: {\"<id>\": {\"channels\": ...}}".to_owned());
    };
    if streams.is_empty() {
        return Err("streams is empty".to_owned());
    }
    if streams.len() > MAX_BATCH {
        return Err(format!("at most {MAX_BATCH} streams in one request"));
    }
    Ok(streams
        .iter()
        .map(|(id, value)| {
            let read = match value {
                serde_json::Value::Object(map) => definition_of(map),
                _ => Err("a stream is a JSON object".to_owned()),
            };
            (id.clone(), read)
        })
        .collect())
}

/// The body of `POST /streams/multi/control/delete`: an array of ids (or an
/// object with them in `streams`), at most [`MAX_BATCH`].
pub fn batch_delete(body: &[u8]) -> Result<Vec<String>, String> {
    let value: serde_json::Value = serde_json::from_slice(body).map_err(|_| "the body is not JSON".to_owned())?;
    let list = match value {
        serde_json::Value::Array(list) => list,
        serde_json::Value::Object(mut map) => match map.remove("streams") {
            Some(serde_json::Value::Array(list)) => list,
            _ => return Err("the body is an array of stream ids".to_owned()),
        },
        _ => return Err("the body is an array of stream ids".to_owned()),
    };
    if list.is_empty() {
        return Err("streams is empty".to_owned());
    }
    if list.len() > MAX_BATCH {
        return Err(format!("at most {MAX_BATCH} streams in one request"));
    }
    list.into_iter()
        .map(|id| match id {
            serde_json::Value::String(id) => Ok(id),
            _ => Err("a stream id is a string".to_owned()),
        })
        .collect()
}

/// The body of `POST /stream/<id>/channel/<n>/add` and `/edit`:
/// `{"name": ..., "url": ...}`.
pub fn channel_definition(body: &[u8]) -> Result<Definition, String> {
    let map = object(body)?;
    Ok(Definition { name: None, channel_name: label(map.get("name"), "name")?, url: url(map.get("url"))? })
}

/// The text of a form field that holds base64 of an SDP: decoded, UTF-8.
fn base64_field(body: &[u8], field: &str) -> Result<String, String> {
    let data = form_urlencoded::parse(body).find(|(key, _)| key == field).map(|(_, value)| value.into_owned());
    let data = data.ok_or_else(|| format!("the form has no {field}"))?;
    let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data.trim())
        .map_err(|_| format!("{field} is not base64"))?;
    String::from_utf8(decoded).map_err(|_| "the offer is not UTF-8".to_owned())
}

/// The SDP of the form of `POST /stream/<id>/channel/<n>/webrtc`: the offer
/// in base64 in the field `data` (RTSPtoWeb's, which the client library of
/// Home Assistant sends).
pub fn offer(body: &[u8]) -> Result<String, String> {
    base64_field(body, "data")
}

/// The form of `POST /stream`, the older RTSPtoWebRTC server's: the address of
/// the camera in `url` and the offer in base64 in `sdp64`. Other fields (the
/// library sends its channel data along) are not read.
pub fn stream_form(body: &[u8]) -> Result<(String, String), String> {
    let url = form_urlencoded::parse(body).find(|(key, _)| key == "url").map(|(_, value)| value.trim().to_owned());
    let url = match url {
        Some(url) if !url.is_empty() => url,
        _ => return Err("the form has no url".to_owned()),
    };
    if url.len() > MAX_FORM_URL_LEN || url.chars().any(char::is_control) {
        return Err(format!("the url is at most {MAX_FORM_URL_LEN} bytes, with no control character"));
    }
    Ok((url, base64_field(body, "sdp64")?))
}

/// The name of the stream a request for `url` makes: the same for the same
/// address, so that every viewer of it reads one stream.
pub fn ephemeral_name(url: &str) -> String {
    format!("{EPHEMERAL_PREFIX}{}", crate::streams::fnv_hex(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_bounded_and_plain() {
        for good in ["a", "camera.front", "ABC-123_x:y", &"a".repeat(MAX_ID_LEN)] {
            assert!(valid_id(good), "{good}");
        }
        for bad in [
            "",
            "a b",
            "a/b",
            "a?b",
            "é",
            "../x",
            "a\n",
            ".",
            "..",
            ":",
            "::",
            "_publish",
            "receiver",
            "codec",
            &"a".repeat(MAX_ID_LEN + 1),
        ] {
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
