//! The shapes RTSPtoWeb answers in: `{"status": 1, "payload": ...}` when it
//! worked, `{"status": 0, "payload": "<reason>"}` when it did not. The reason
//! always goes through the redaction of [`crate::routes::text`]: a source's
//! credentials are in no answer.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// A successful answer carrying `payload`.
pub fn ok(payload: Value) -> Response {
    reply(StatusCode::OK, &json!({"status": 1, "payload": payload}))
}

/// The plain `success` of a change.
pub fn success() -> Response {
    ok(Value::String("success".to_owned()))
}

/// A refusal: `status` and the redacted reason, `{"status": 0, ...}`.
pub fn fail(status: StatusCode, reason: &str) -> Response {
    let reason = oxrtc_core::spec::redact(reason);
    reply(status, &json!({"status": 0, "payload": reason}))
}

/// A refusal of the older RTSPtoWebRTC server's routes: `{"error": "<reason>"}`
/// (the one field its client library reads), the reason redacted.
pub fn error(status: StatusCode, reason: &str) -> Response {
    let reason = oxrtc_core::spec::redact(reason);
    reply(status, &json!({"error": reason}))
}

/// A bare JSON value, as the older server's `codec` answers.
pub fn json(status: StatusCode, body: &Value) -> Response {
    reply(status, body)
}

fn reply(status: StatusCode, body: &Value) -> Response {
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response()
}

/// A stream as RTSPtoWeb lists it: its name and its channels, each with its
/// name and address (redacted).
pub fn stream(label: &str, channel: &str, redacted_url: &str) -> Value {
    json!({
        "name": label,
        "channels": {"0": {"name": channel, "url": redacted_url, "on_demand": true, "debug": false, "status": 0}},
    })
}

/// A channel alone (`.../channel/0/info`).
pub fn channel(channel: &str, redacted_url: &str) -> Value {
    json!({"name": channel, "url": redacted_url, "on_demand": true, "debug": false, "status": 0})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_reason_never_carries_a_credential() {
        let response = fail(StatusCode::BAD_REQUEST, "source rtsp://admin:hunter2@cam/x refused");
        let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let body = String::from_utf8_lossy(&bytes).into_owned();
        assert!(!body.contains("hunter2"), "{body}");
        assert!(body.contains("\"status\":0"), "{body}");
    }
}
