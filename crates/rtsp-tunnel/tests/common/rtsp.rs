//! Enough of an RTSP server for a client to reach `SETUP`.

/// One video track, its parameter sets those MediaMTX described in the capture.
const SDP: &str = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=tunnel\r\nc=IN IP4 0.0.0.0\r\nt=0 0\r\n\
m=video 0 RTP/AVP 96\r\na=control:trackID=0\r\na=rtpmap:96 H264/90000\r\n\
a=fmtp:96 packetization-mode=1; profile-level-id=F4000C; sprop-parameter-sets=Z/QADJGWgUH7ARAAAAMAEAAAAwHo8UKq,aM4PGSA=\r\n";

/// Takes the next complete request (none of these has a body).
pub fn take_request(buffer: &mut Vec<u8>) -> Option<String> {
    let end = buffer.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let rest = buffer.split_off(end);
    let request = std::mem::replace(buffer, rest);
    Some(String::from_utf8(request).expect("an RTSP request is text"))
}

/// The answer to `OPTIONS` or `DESCRIBE`.
pub fn answer(request: &str) -> Vec<u8> {
    let header = |name: &str| {
        request
            .lines()
            .find_map(|l| l.split_once(':').filter(|(n, _)| n.eq_ignore_ascii_case(name)))
            .map(|(_, v)| v.trim())
    };
    let cseq = header("CSeq").expect("a CSeq");
    let url = request.split(' ').nth(1).expect("a URL");
    if request.starts_with("DESCRIBE ") {
        return format!(
            "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Base: {url}/\r\nContent-Type: application/sdp\r\n\
             Content-Length: {}\r\n\r\n{SDP}",
            SDP.len()
        )
        .into_bytes();
    }
    format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nPublic: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN\r\n\r\n").into_bytes()
}

/// An `OPTIONS` request for a server on the loopback.
pub fn options(port: u16) -> Vec<u8> {
    format!("OPTIONS rtsp://127.0.0.1:{port}/cam RTSP/1.0\r\nCSeq: 1\r\n\r\n").into_bytes()
}
