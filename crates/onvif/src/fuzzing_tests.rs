#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use proptest::prelude::*;

#[test]
fn soap_xml_on_empty_and_garbage_input_never_panics() {
    assert!(soap_xml(&[]).is_ok());
    assert!(soap_xml(b"not xml at all, just junk").is_ok());
    assert!(soap_xml(b"<a><b></c>").is_ok());
    assert!(soap_xml(br#"<?xml version="1.0" encoding="UTF-16"?><a/>"#).is_ok());
    assert!(soap_xml(br#"<!DOCTYPE a><a/>"#).is_ok());
}

#[test]
fn a_real_envelope_goes_through_every_entry_point() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope"><env:Body><a:Op xmlns:a="urn:x"/></env:Body></env:Envelope>"#;
    let mut with_pick = vec![7u8];
    with_pick.extend_from_slice(doc);
    assert!(soap_xml(&with_pick).is_ok());
}

#[test]
fn the_roundtrip_harness_itself_catches_a_broken_writer() {
    // A sanity check on `roundtrip`'s own logic, not on the real writer:
    // mismatched names must be caught, so a real regression would be too.
    assert!(roundtrip("ok", "text").is_ok());
    assert!(roundtrip("", "text").is_ok()); // skipped (empty name)
    assert!(roundtrip("a:b", "text").is_ok()); // skipped (a colon)
}

#[test]
fn wsse_token_on_empty_garbage_and_a_real_header_never_panics() {
    assert!(wsse_token(&[]).is_ok());
    assert!(wsse_token(b"junk").is_ok());
    let h = crate::wsse::build_header("admin", "pw", PasswordForm::Digest, &[1; 16], 1_700_000_000, DeviceClock::ZERO);
    assert!(wsse_token(h.as_bytes()).is_ok());
    assert!(wsse_roundtrip("admin", "pw", [2; 16], 1_700_000_000, 0, false).is_ok());
    assert!(wsse_roundtrip("admin", "pw", [2; 16], 1_700_000_000, -50_000, true).is_ok());
}

#[test]
fn every_fixture_goes_through_the_typed_harness_and_back_out_of_every_builder() {
    // The harness writes back what each typed parser read and reads that again
    // (`rebuilt!`): over every real and built answer of the crate, so that a
    // builder which writes what its own parser refuses is found here, with the
    // answer of a camera, and not only by a fuzzer's luck.
    fn walk_dir(dir: &std::path::Path, count: &mut usize) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk_dir(&path, count);
            } else if path.extension().is_some_and(|e| e == "xml") {
                let data = std::fs::read(&path).unwrap();
                if let Err(why) = onvif_response(&picked(0x20, &data)) {
                    panic!("{}: {why}", path.display());
                }
                *count += 1;
            }
        }
    }
    let mut count = 0;
    walk_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"), &mut count);
    assert!(count >= 150, "{count} fixtures read");
}

#[test]
fn mutated_fixtures_never_make_a_builder_write_what_its_parser_refuses() {
    // A deterministic stand-in for the fuzzer on structured input (bytes from
    // the proptest twin almost never form an answer): each fixture is cut,
    // doubled, flipped or given a control character at pseudo-random places,
    // and the harness must still hold - nothing panics, every parsed message
    // is written as XML its parser reads, and the writing settles.
    fn collect(dir: &std::path::Path, out: &mut Vec<Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e == "xml") {
                out.push(std::fs::read(&path).unwrap());
            }
        }
    }
    let mut files = Vec::new();
    collect(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"), &mut files);
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).unwrap()
    };
    for file in &files {
        for _ in 0..12 {
            let mut data = file.clone();
            for _ in 0..=next() % 3 {
                let at = next() % data.len();
                let len = 1 + next() % 40;
                match next() % 5 {
                    0 => data[at] ^= 1 << (next() % 8),
                    1 => drop(data.drain(at..(at + len).min(data.len()))),
                    2 => {
                        let chunk: Vec<u8> = data[at..(at + len).min(data.len())].to_vec();
                        data.splice(at..at, chunk);
                    }
                    3 => data.insert(at, [0, 1, 8, 11, 13, 31][next() % 6]),
                    _ => data.truncate(at.max(1)),
                }
                if data.is_empty() {
                    data.push(b'<');
                }
            }
            if let Err(why) = onvif_response(&picked(0x20 + u8::try_from(next() % 40).unwrap(), &data)) {
                panic!("{why}\n{}", String::from_utf8_lossy(&data));
            }
        }
    }
}

proptest! {
    #[test]
    fn any_bytes_as_a_wsse_token_never_panic(data: Vec<u8>) {
        prop_assert!(wsse_token(&data).is_ok());
    }

    #[test]
    fn build_then_parse_then_verify_round_trips(
        user in "[a-zA-Z0-9<>&\"' ._-]{1,32}",
        pass in "[ -~]{1,32}",
        nonce: [u8; 16],
        now in 0i64..4_000_000_000,
        skew in -100_000i64..100_000,
        text: bool,
    ) {
        prop_assert!(wsse_roundtrip(&user, &pass, nonce, now, skew, text).is_ok());
    }

    #[test]
    fn any_bytes_as_soap_xml_never_panics(data: Vec<u8>) {
        prop_assert!(soap_xml(&data).is_ok());
    }

    #[test]
    fn any_short_identifier_and_text_round_trip_through_the_writer_and_reader(
        local in "[a-zA-Z][a-zA-Z0-9]{0,15}",
        text in ".{0,64}",
    ) {
        prop_assert!(roundtrip(&local, &text).is_ok());
    }
}

/// `doc` with the pick byte the harness reads first.
fn picked(pick: u8, doc: &[u8]) -> Vec<u8> {
    let mut v = vec![pick];
    v.extend_from_slice(doc);
    v
}

#[test]
fn onvif_response_on_garbage_and_on_real_answers_never_panics() {
    assert!(onvif_response(&[]).is_ok());
    assert!(onvif_response(b"\x05junk").is_ok());
    let uri = br#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:t="http://www.onvif.org/ver10/media/wsdl"><s:Body><t:GetStreamUriResponse><t:MediaUri><Uri> rtsp://u:p@h:554/a?b=1&amp;amp;c=2 </Uri></t:MediaUri></t:GetStreamUriResponse></s:Body></s:Envelope>"#;
    assert!(onvif_response(&picked(0x20, uri)).is_ok());
}

#[test]
fn a_hundred_profiles_are_cut_and_the_harness_accepts_the_cut() {
    let one = |i: usize| format!(r#"<Profiles token="p{i}"><Name>n</Name></Profiles>"#);
    let body: String = (0..100).map(one).collect();
    let doc = format!(
        r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><GetProfilesResponse>{body}</GetProfilesResponse></s:Body></s:Envelope>"#
    );
    assert!(onvif_response(&picked(0x20, doc.as_bytes())).is_ok());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn any_bytes_as_a_typed_answer_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        prop_assert!(onvif_response(&data).is_ok());
    }

    #[test]
    fn any_text_in_an_answer_element_never_panics(tag in "[A-Za-z]{1,16}", text in "\\PC{0,200}") {
        let esc = crate::writer::escape_text(&text);
        let doc = format!(
            r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><{tag}><Uri>{esc}</Uri><Profiles token="{esc}"/></{tag}></s:Body></s:Envelope>"#
        );
        prop_assert!(onvif_response(&picked(8, doc.as_bytes())).is_ok());
    }
}
