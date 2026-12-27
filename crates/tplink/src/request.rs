//! The JSON session request this crate sends once authenticated (subtype,
//! channel, `deviceId`), the multipart framing it travels in, and the
//! `session_id` read back from the camera's JSON answer.

use crate::config::Subtype;

/// Longest a camera's JSON answer may be before this reader gives up
/// looking for `session_id` in it: a malformed or hostile answer is bounded
/// the same way a part's body already is.
const MAX_JSON_BYTES: usize = 4 * 1024;

/// The body go2rtc's own client sends to open the preview stream:
/// `{"params":{"preview":{"audio":["default"],"channels":[N],"resolutions":["HD"|"VGA"]},"method":"get"},"seq":1,"type":"request"}`.
pub(crate) fn preview_request_body(channel: u8, subtype: Subtype) -> String {
    format!(
        "{{\"params\":{{\"preview\":{{\"audio\":[\"default\"],\"channels\":[{channel}],\
         \"resolutions\":[\"{resolution}\"]}},\"method\":\"get\"}},\"seq\":1,\"type\":\"request\"}}",
        resolution = subtype.as_str(),
    )
}

/// `body` framed as one part of the `--client-stream-boundary--` multipart
/// request this crate's own connection sends (go2rtc's `Client.Request`):
/// the delimiter line, a `Content-Type`/`Content-Length` header block, a
/// blank line, the body, and a trailing CRLF.
pub(crate) fn frame_client_part(content_type: &str, body: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"----client-stream-boundary--\r\n");
    out.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
    out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"\r\n");
    out
}

/// The `params.session_id` string value of a JSON object in `body`, read
/// without a JSON parser (this crate adds none): looks for the literal key,
/// then the next quoted string after its colon. Bounded to
/// [`MAX_JSON_BYTES`] of `body`; a value no quote closes, or none found at
/// all, is `None`.
pub(crate) fn session_id(body: &[u8]) -> Option<String> {
    let bounded = body.get(..body.len().min(MAX_JSON_BYTES))?;
    let text = String::from_utf8_lossy(bounded);
    let key = "\"session_id\"";
    let after_key = text.find(key).map(|at| at + key.len())?;
    let rest = text.get(after_key..)?;
    let after_colon = rest.get(rest.find(':')? + 1..)?.trim_start();
    let value_start = after_colon.strip_prefix('"')?;
    let value = value_start.get(..value_start.find('"')?)?;
    Some(value.to_owned())
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
