#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

#[test]
fn builds_the_preview_request_go2rtc_sends() {
    let body = preview_request_body(0, Subtype::Hd);
    assert_eq!(
        body,
        r#"{"params":{"preview":{"audio":["default"],"channels":[0],"resolutions":["HD"]},"method":"get"},"seq":1,"type":"request"}"#
    );
}

#[test]
fn a_substream_channel_is_reflected() {
    let body = preview_request_body(2, Subtype::Vga);
    assert!(body.contains("\"channels\":[2]"));
    assert!(body.contains("\"resolutions\":[\"VGA\"]"));
}

#[test]
fn frames_a_part_with_its_length_and_trailing_crlf() {
    let framed = frame_client_part("application/json", "{}");
    assert_eq!(
        framed,
        b"----client-stream-boundary--\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}\r\n"
    );
}

#[test]
fn reads_the_session_id_out_of_the_camera_s_answer() {
    let body = br#"{"error_code":0,"params":{"session_id":"abc123"}}"#;
    assert_eq!(session_id(body), Some("abc123".to_owned()));
}

#[test]
fn a_missing_session_id_is_none() {
    assert_eq!(session_id(br#"{"error_code":-1}"#), None);
}

#[test]
fn an_unterminated_value_is_none() {
    assert_eq!(session_id(br#"{"session_id":"abc"#), None);
}
