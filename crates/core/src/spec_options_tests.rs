use proptest::prelude::*;

use super::*;

fn spec(raw: &str) -> SourceSpec {
    SourceSpec::parse(raw).unwrap()
}

#[test]
fn media_takes_video_audio_or_both() {
    let filter = |raw: &str| spec(raw).media_filter();
    assert_eq!(filter("rtsp://cam/x"), Ok(MediaFilter::ALL));
    assert_eq!(filter("rtsp://cam/x#media=video"), Ok(MediaFilter { video: true, audio: false }));
    assert_eq!(filter("rtsp://cam/x#media=audio"), Ok(MediaFilter { video: false, audio: true }));
    assert_eq!(filter("rtsp://cam/x#media=video,audio"), Ok(MediaFilter::ALL));
    assert_eq!(filter("rtsp://cam/x#media=audio, video"), Ok(MediaFilter::ALL));
    for bad in ["", "none", "videos", "video,", ",audio", "video;audio", "Video"] {
        assert!(matches!(filter(&format!("rtsp://cam/x#media={bad}")), Err(SpecError::Invalid(_))), "{bad:?}");
    }
    assert!(filter("rtsp://cam/x#media=video#media=audio").is_err(), "given twice");
    let only_audio = MediaFilter { video: false, audio: true };
    assert!(only_audio.allows(MediaKind::Audio) && !only_audio.allows(MediaKind::Video));
}

#[test]
fn headers_are_read_in_order_and_trimmed() {
    let headers = spec("http://cam/x#header=Authorization: Bearer abc==#header=X-Api-Key:k#header=User-Agent:  me ")
        .headers()
        .unwrap();
    let shown: Vec<(&str, &str)> = headers.iter().map(|h| (h.name.as_str(), h.value.as_str())).collect();
    assert_eq!(shown, [("Authorization", "Bearer abc=="), ("X-Api-Key", "k"), ("User-Agent", "me")]);
    assert!(spec("http://cam/x").headers().unwrap().is_empty());
    assert_eq!(spec("http://cam/x#header=X-Empty:").headers().unwrap()[0].value, "");
}

#[test]
fn headers_that_would_break_the_request_are_refused_without_quoting_them() {
    let refused = [
        "http://cam/x#header=NoColon",
        "http://cam/x#header=: value",
        "http://cam/x#header=Bad Name: v",
        "http://cam/x#header=Bad@Name: v",
        "http://cam/x#header=Host: evil.example",
        "http://cam/x#header=content-length: 10",
        "http://cam/x#header=Transfer-Encoding: chunked",
        "http://cam/x#header=Connection: upgrade",
        "http://cam/x#header=X-A: caf\u{e9}",
    ];
    for raw in refused {
        let Err(SpecError::Invalid(why)) = spec(raw).headers() else { panic!("{raw} accepted") };
        assert!(!why.contains("caf") && !why.contains("evil"), "{why}");
    }
    // A CR or LF never reaches the option: the spec itself refuses it.
    for raw in ["http://cam/x#header=X-A: v\r\nX-B: w", "http://cam/x#header=X-A: v\nX-B: w"] {
        assert_eq!(SourceSpec::parse(raw), Err(SpecError::ControlCharacter));
    }
    let long = format!("http://cam/x#header=X: {}", "a".repeat(MAX_HEADER_VALUE_BYTES + 1));
    assert!(spec(&long).headers().is_err());
    let at_the_bound = format!("http://cam/x#header=X: {}", "a".repeat(MAX_HEADER_VALUE_BYTES));
    assert_eq!(spec(&at_the_bound).headers().unwrap()[0].value.len(), MAX_HEADER_VALUE_BYTES);
    let long_name = format!("http://cam/x#header={}: v", "N".repeat(MAX_HEADER_NAME_BYTES + 1));
    assert!(spec(&long_name).headers().is_err());
}

#[test]
fn at_most_eight_headers() {
    let many = |n: usize| format!("http://cam/x{}", (0..n).map(|i| format!("#header=X-{i}: v")).collect::<String>());
    assert_eq!(spec(&many(MAX_HEADERS)).headers().unwrap().len(), MAX_HEADERS);
    assert!(matches!(spec(&many(MAX_HEADERS + 1)).headers(), Err(SpecError::Invalid(_))));
}

#[test]
fn a_header_s_value_is_never_shown() {
    let s = spec("https://cam/x?a=1#header=Authorization: Bearer s3cr3t-token#timeout=5#header=X-Key: other-secret");
    let shown = format!("{s} {s:?} {:?}", s.headers().unwrap());
    for hidden in ["s3cr3t-token", "other-secret"] {
        assert!(!shown.contains(hidden), "{shown} leaks {hidden}");
    }
    assert_eq!(s.redacted(), "https://cam/x?a=1#header=Authorization: ***#timeout=5#header=X-Key: ***");
    // A value that looks like something else is hidden whole.
    let tricky = spec("http://cam/x#header=Referer: http://u:pw@host/?token=abc#timeout=5");
    assert_eq!(tricky.redacted(), "http://cam/x#header=Referer: ***#timeout=5");
    // No colon: the whole option goes.
    assert_eq!(spec("http://cam/x#header=oops").redacted(), "http://cam/x#header=***");
}

#[test]
fn an_option_written_in_other_case_is_not_read_but_its_value_is_still_hidden() {
    // `#Header=` is not `#header=` (options are matched as written), so
    // nothing is sent; the credential typed in it is a credential all the
    // same, and no list or log may show it (the secret options of
    // `SECRET_KEYS` are matched without regard to case, so is this one).
    for key in ["Header", "HEADER", "hEaDeR"] {
        let s = spec(&format!("http://cam/x#{key}=Authorization: Bearer s3cr3t-token#timeout=5"));
        assert!(s.headers().unwrap().is_empty(), "{key}");
        let shown = format!("{s} {s:?}");
        assert!(!shown.contains("s3cr3t-token"), "{key}: {shown}");
        assert_eq!(s.redacted(), format!("http://cam/x#{key}=Authorization: ***#timeout=5"));
    }
}

#[test]
fn a_fingerprint_is_sha256_in_any_of_its_usual_spellings() {
    let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    let expected = Fingerprint::parse(hex).unwrap();
    assert_eq!(expected.as_bytes().first(), Some(&0x00));
    assert_eq!(expected.as_bytes().get(31), Some(&0xff));
    assert_eq!(expected.to_string(), format!("sha256:{hex}"));
    let colons: String =
        hex.as_bytes().chunks(2).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(":");
    for text in [
        hex.to_owned(),
        format!("sha256:{hex}"),
        format!("SHA256:{}", hex.to_uppercase()),
        colons.to_uppercase(),
        format!("sha256:{colons}"),
    ] {
        assert_eq!(Fingerprint::parse(&text), Ok(expected), "{text}");
    }
    for bad in [
        "",
        "sha256:",
        "sha1:00112233445566778899aabbccddeeff00112233",
        "md5:00112233445566778899aabbccddeeff",
        &hex[..62],
        &format!("{hex}00"),
        &format!("{hex}0"),
        &hex.replace('0', "g"),
        "sha256:zz",
    ] {
        assert!(matches!(Fingerprint::parse(bad), Err(SpecError::Invalid(_))), "{bad:?}");
    }
    let s = spec(&format!("rtsps://cam/x#fingerprint=sha256:{hex}"));
    assert_eq!(s.fingerprint(), Ok(Some(expected)));
    assert_eq!(spec("rtsps://cam/x").fingerprint(), Ok(None));
    assert!(spec(&format!("rtsps://cam/x#fingerprint={hex}#fingerprint={hex}")).fingerprint().is_err());
}

#[test]
fn the_harness_accepts_what_it_is_meant_to() {
    for text in [
        "http://cam/x#header=A: b",
        "rtsp://u:p@cam/x#media=video#timeout=5",
        "rtsps://cam/x#fingerprint=sha256:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "#header=",
        "http://cam/x#header=:#header=",
    ] {
        assert_eq!(options_invariants(text), Ok(()), "{text}");
    }
}

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn options_random_text(text in ".{0,400}") {
        prop_assert_eq!(options_invariants(&text), Ok(()));
    }

    #[test]
    fn options_as_written(
        scheme in prop::sample::select(vec!["http", "https", "rtsp", "rtsps"]),
        fragments in prop::collection::vec(
            prop_oneof![
                "[A-Za-z-]{1,12}: [ -~&&[^#]]{0,40}".prop_map(|h| format!("#header={h}")),
                "(video|audio|video,audio|nothing)".prop_map(|m| format!("#media={m}")),
                "(sha256:)?[0-9a-fA-F:]{0,70}".prop_map(|f| format!("#fingerprint={f}")),
                "[a-z]{1,8}(=[a-z0-9]{0,6})?".prop_map(|o| format!("#{o}")),
            ],
            0..12,
        ),
    ) {
        let text = format!("{scheme}://user:pw@cam.example/x{}", fragments.concat());
        prop_assert_eq!(options_invariants(&text), Ok(()));
    }

    #[test]
    fn a_header_value_never_shows_in_the_redacted_form(value in "[A-Za-z0-9_=.+/-]{8,40}") {
        let text = format!("http://cam/x#header=X-Secret: {value}#timeout=5");
        let s = SourceSpec::parse(&text).unwrap();
        prop_assert!(!s.redacted().contains(&value));
        let shown = format!("{s} {s:?}");
        prop_assert!(!shown.contains(&value));
        prop_assert_eq!(s.headers().unwrap().first().map(|h| h.value.clone()), Some(value));
    }

    #[test]
    fn any_fingerprint_is_read_back_as_written(bytes in prop::array::uniform32(any::<u8>())) {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let parsed = Fingerprint::parse(&hex).unwrap();
        prop_assert_eq!(parsed.as_bytes(), &bytes);
        prop_assert_eq!(Fingerprint::parse(&parsed.to_string()), Ok(parsed));
    }
}
