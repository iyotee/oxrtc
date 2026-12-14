#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

const BOUNDARY: &str = "device-stream-boundary--";

fn part(content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"--device-stream-boundary--\r\n");
    out.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
    out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(body);
    out
}

#[test]
fn reads_one_part_fed_whole() {
    let mut reader = PartsReader::new(BOUNDARY);
    reader.feed(&part("video/mp2t", b"hello")).unwrap();
    let got = reader.next_part().unwrap();
    assert_eq!(got.header("content-type"), Some("video/mp2t"));
    assert_eq!(got.body, b"hello");
    assert!(reader.next_part().is_none());
}

#[test]
fn reads_several_parts_fed_whole() {
    let mut reader = PartsReader::new(BOUNDARY);
    let mut wire = part("video/mp2t", b"one");
    wire.extend(part("application/json", b"{}"));
    reader.feed(&wire).unwrap();
    assert_eq!(reader.next_part().unwrap().body, b"one");
    assert_eq!(reader.next_part().unwrap().body, b"{}".to_vec());
    assert!(reader.next_part().is_none());
}

#[test]
fn reads_a_part_fed_one_byte_at_a_time() {
    let mut reader = PartsReader::new(BOUNDARY);
    let wire = part("video/mp2t", b"byte by byte");
    for byte in &wire {
        reader.feed(std::slice::from_ref(byte)).unwrap();
    }
    assert_eq!(reader.next_part().unwrap().body, b"byte by byte");
}

#[test]
fn a_part_with_no_content_length_is_refused() {
    let mut reader = PartsReader::new(BOUNDARY);
    let wire = b"--device-stream-boundary--\r\nContent-Type: video/mp2t\r\n\r\nbody".to_vec();
    assert_eq!(reader.feed(&wire), Err(PartsError::NoLength));
}

#[test]
fn a_content_length_over_the_bound_is_too_large() {
    let mut reader = PartsReader::new(BOUNDARY);
    let wire = format!("--device-stream-boundary--\r\nContent-Length: {}\r\n\r\n", MAX_PART_BODY + 1);
    assert_eq!(reader.feed(wire.as_bytes()), Err(PartsError::TooLarge));
}

#[test]
fn more_than_the_buffered_bound_is_refused() {
    let mut reader = PartsReader::new(BOUNDARY);
    let mut wire = Vec::new();
    for i in 0..MAX_BUFFERED_PARTS + 1 {
        wire.extend(part("video/mp2t", i.to_string().as_bytes()));
    }
    assert_eq!(reader.feed(&wire), Err(PartsError::ConsumerTooSlow(MAX_BUFFERED_PARTS)));
}

#[test]
fn draining_the_queue_lets_more_parts_through() {
    let mut reader = PartsReader::new(BOUNDARY);
    for i in 0..MAX_BUFFERED_PARTS {
        reader.feed(&part("video/mp2t", i.to_string().as_bytes())).unwrap();
    }
    assert_eq!(reader.next_part().unwrap().body, b"0");
    reader.feed(&part("video/mp2t", b"next")).unwrap();
    assert_eq!(reader.next_part().unwrap().body, b"1");
}

#[test]
fn junk_before_the_first_delimiter_is_dropped_once_it_grows_past_the_bound() {
    let mut reader = PartsReader::new(BOUNDARY);
    reader.feed(&vec![b'x'; MAX_HEADERS_BYTES + 100]).unwrap();
    reader.feed(&part("video/mp2t", b"after the junk")).unwrap();
    assert_eq!(reader.next_part().unwrap().body, b"after the junk");
}

#[test]
fn too_many_headers_is_refused() {
    let mut reader = PartsReader::new(BOUNDARY);
    let mut wire = b"--device-stream-boundary--\r\n".to_vec();
    for i in 0..20 {
        wire.extend(format!("X-{i}: {i}\r\n").into_bytes());
    }
    wire.extend(b"Content-Length: 0\r\n\r\n");
    assert!(matches!(reader.feed(&wire), Err(PartsError::Headers(_))));
}

/// A camera's `Content-Type` names the boundary `--device-stream-boundary--`,
/// and a delimiter is `--` before the boundary: four dashes on the wire, with a
/// CRLF after the previous body (go2rtc's reader, which cameras are built
/// against, requires exactly that). The reader's two-dash delimiter is found
/// inside it, and the CRLF before it is dropped with the rest of what is not a part.
#[test]
fn reads_the_four_dash_delimiter_cameras_send_after_a_crlf() {
    let mut wire = Vec::new();
    for body in [&b"first"[..], b"second"] {
        wire.extend_from_slice(b"\r\n----device-stream-boundary--\r\n");
        wire.extend_from_slice(
            format!("Content-Type: video/mp2t\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(),
        );
        wire.extend_from_slice(body);
    }
    for chunk in [wire.len(), 1, 7] {
        let mut reader = PartsReader::new(BOUNDARY);
        let mut bodies = Vec::new();
        for piece in wire.chunks(chunk) {
            reader.feed(piece).unwrap();
            while let Some(part) = reader.next_part() {
                bodies.push(part.body);
            }
        }
        assert_eq!(bodies, [b"first".to_vec(), b"second".to_vec()], "chunk {chunk}");
    }
}
