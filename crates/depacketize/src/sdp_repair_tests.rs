use super::*;

fn lines(r: &Repaired) -> Vec<&str> {
    r.text.lines().collect()
}

#[test]
fn a_clean_description_comes_out_the_same_without_what_nothing_reads() {
    let body = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=No Name\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\na=tool:x\r\n\
m=video 0 RTP/AVP 96\r\nb=AS:200\r\na=rtpmap:96 H264/90000\r\na=control:streamid=0\r\n";
    let r = repair(body.as_bytes());
    assert_eq!(
        lines(&r),
        [
            "v=0",
            "o=- 1 1 IN IP4 127.0.0.1",
            "s=No Name",
            "c=IN IP4 127.0.0.1",
            "t=0 0",
            "a=tool:x",
            "m=video 0 RTP/AVP 96",
            "a=rtpmap:96 H264/90000",
            "a=control:streamid=0"
        ]
    );
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    assert_eq!(r.medias, 1);
}

#[test]
fn what_a_strict_reader_refuses_is_put_right() {
    // A second `s=`, a `c=` without its address, a stray line, no `o=` and no
    // `t=`, a bandwidth that is text, bare line feeds.
    let body = "v=0\ns=first\ns=second\nc=IN IP4\nnoise\na=range:npt=0-\nm=audio 0 RTP/AVP 8\nb=AS:fast\nc=0.0.0.0\n\
a=control:trackID=1\n";
    let r = repair(body.as_bytes());
    assert_eq!(
        lines(&r),
        [
            "v=0",
            "o=- 0 0 IN IP4 0.0.0.0",
            "s=first",
            "t=0 0",
            "a=range:npt=0-",
            "m=audio 0 RTP/AVP 8",
            "a=control:trackID=1"
        ]
    );
    for note in [
        "a repeated `s=` was dropped",
        "an unreadable `c=` was dropped",
        "a line that is no `x=value` was dropped",
        "a missing `o=` was added",
        "a missing `t=` was added",
    ] {
        assert!(r.notes.contains(&note), "{note}: {:?}", r.notes);
    }
}

#[test]
fn a_media_line_too_short_goes_with_its_attributes() {
    let r = repair(b"v=0\r\nm=video 0\r\na=rtpmap:96 H264/90000\r\nm=audio 0 RTP/AVP 8\r\na=control:x\r\n");
    assert_eq!(r.medias, 1);
    assert!(!r.text.contains("H264"), "{}", r.text);
    assert!(r.text.contains("m=audio 0 RTP/AVP 8\r\na=control:x"), "{}", r.text);
}

#[test]
fn a_port_that_is_no_number_is_made_zero() {
    let r = repair(b"v=0\r\nm=video none RTP/AVP 96\r\n");
    assert!(r.text.contains("m=video 0 RTP/AVP 96"), "{}", r.text);
    let r = repair(b"v=0\r\nm=video 5004/2 RTP/AVP 96\r\n");
    assert!(r.text.contains("m=video 5004/2 RTP/AVP 96"), "{}", r.text);
}

#[test]
fn the_bounds_hold() {
    let long = format!("v=0\r\nm=video 0 RTP/AVP 96\r\na=fmtp:96 {}\r\na=control:ok\r\n", "x".repeat(MAX_LINE));
    let r = repair(long.as_bytes());
    assert!(!r.text.contains("fmtp") && r.text.contains("a=control:ok"), "line bound");
    let mut many = String::from("v=0\r\n");
    for i in 0..MAX_ATTRIBUTES + 40 {
        many.push_str(&format!("a=x{i}:y\r\n"));
    }
    assert_eq!(repair(many.as_bytes()).text.matches("a=x").count(), MAX_ATTRIBUTES);
    let mut medias = String::from("v=0\r\n");
    for i in 0..MAX_MEDIAS + 5 {
        medias.push_str(&format!("m=audio 0 RTP/AVP 8\r\na=control:t{i}\r\n"));
    }
    let r = repair(medias.as_bytes());
    assert_eq!(r.medias, MAX_MEDIAS);
    assert!(!r.text.contains(&format!("t{MAX_MEDIAS}")));
}

#[test]
fn nothing_is_invented_and_nothing_panics() {
    for body in [&b""[..], b"\xff\xfe\x00", b"=\r\n=x\r\nm=\r\nm= \r\na=", b"v=0\r\nm=a b c d\r\nm=", b"\r\r\n\n"] {
        let r = repair(body);
        assert_eq!(r.medias, r.text.matches("\r\nm=").count());
    }
}

#[test]
fn a_repaired_description_is_stable() {
    let once = repair(b"v=0\r\ns=a\r\ns=b\r\nc=bad\r\nm=audio 0 RTP/AVP 0\r\n");
    let twice = repair(once.text.as_bytes());
    assert_eq!(once.text, twice.text);
}
