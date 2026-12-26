//! The addresses real services give, with keys of their shapes.

use super::*;
use crate::spec::redact;

/// An address, what a listing shows of it, and what it must never show.
const CORPUS: [(&str, &str, &[&str]); 16] = [
    // YouTube.
    (
        "rtmps://a.rtmps.youtube.com:443/live2/abcd-efgh-ijkl-mnop-qrst",
        "rtmps://a.rtmps.youtube.com:443/live2/***",
        &["abcd-efgh-ijkl-mnop-qrst"],
    ),
    // Twitch, with the bandwidth test's query on the key.
    (
        "rtmp://live.twitch.tv/app/live_123456_AbCdEfGhIj?bandwidthtest=true",
        "rtmp://live.twitch.tv/app/***",
        &["live_123456_AbCdEfGhIj"],
    ),
    // Telegram: a colon in the key.
    (
        "rtmps://dc4-1.rtmp.t.me/s/1234567890:AbC-dEf_GhIjKl",
        "rtmps://dc4-1.rtmp.t.me/s/***",
        &["1234567890:AbC-dEf_GhIjKl", "AbC-dEf_GhIjKl"],
    ),
    // Facebook: the signature is in the key's query.
    (
        "rtmps://live-api-s.facebook.com:443/rtmp/FB-10223344?s_bl=1&s_psm=1&s_sw=0&a=AbwXyZsignature",
        "rtmps://live-api-s.facebook.com:443/rtmp/***",
        &["FB-10223344", "AbwXyZsignature"],
    ),
    // Reolink: the camera's password in the query of the key.
    (
        "rtmp://192.168.1.10/bcs/channel0_main.bcs?channel=0&stream=0&user=admin&password=hunter22",
        "rtmp://192.168.1.10/bcs/***",
        &["hunter22"],
    ),
    // A key with a slash in it.
    ("rtmp://ingest.example/live/team/secretkey99", "rtmp://ingest.example/live/***", &["secretkey99"]),
    // One segment: application or key, hidden either way.
    ("rtmp://ingest.example/onlysecret77", "rtmp://ingest.example/***", &["onlysecret77"]),
    // User information and a key.
    (
        "rtmp://user:pa55word@host:1935/live/streamkey42#timeout=10",
        "rtmp://***@host:1935/live/***#timeout=10",
        &["pa55word", "streamkey42"],
    ),
    // The key given as an option.
    ("rtmp://host/app#key=optionsecret#video=h264", "rtmp://host/***#key=***#video=h264", &["optionsecret"]),
    // Through FFmpeg.
    ("ffmpeg:rtmps://host/live/viaffmpeg1#video=copy", "ffmpeg:rtmps://host/live/***#video=copy", &["viaffmpeg1"]),
    // An `@` in a key, or a `/` in a password: which part is the host cannot
    // be told, so none is shown.
    ("rtmp://host/live/key@afterwards", "rtmp://***", &["afterwards", "key@"]),
    ("rtmp://user:pass/word1@host/live/streamkey43", "rtmp://***", &["word1", "streamkey43"]),
    // A space in the key: a spec's URL runs to its first `#`.
    ("rtmpx://host/live/two words#raw", "rtmpx://host/live/***#raw", &["two", "words"]),
    // Mistyped: a slash missing, or no address at all.
    ("rtmp:/ingest.example/app/mistypedsecret", "rtmp:***", &["mistypedsecret"]),
    ("ffmpeg:rtmps:baresecret12#video=copy", "ffmpeg:rtmps:***#video=copy", &["baresecret12"]),
    // A host named `rtmp` is a host.
    ("rtmp://rtmp:1935/live/behindrtmp7", "rtmp://rtmp:1935/live/***", &["behindrtmp7"]),
];

#[test]
fn a_message_that_only_names_rtmp_is_left_as_it_is() {
    for message in [
        "this server cannot push to rtmp: destinations",
        "oxrtc_rtmp::chunk ended",
        "rtsp://user@rtmp:554 unreachable",
        "http://rtmp:8080/x unreachable",
    ] {
        let shown = redact(message);
        assert_eq!(shown.replace("***@", "user@"), message, "{shown}");
    }
}

#[test]
fn the_corpus_is_shown_without_its_keys() {
    for (raw, shown, hidden) in CORPUS {
        let spec = SourceSpec::parse(raw).unwrap();
        assert_eq!(spec.redacted(), shown, "{raw}");
        let all = format!("{spec} {spec:?}");
        for secret in hidden {
            assert!(!all.contains(secret), "{all} shows {secret}");
        }
    }
}

#[test]
fn redacting_twice_changes_nothing() {
    for (_, shown, _) in CORPUS {
        assert_eq!(redact(shown), shown);
        assert_eq!(SourceSpec::parse(shown).unwrap().redacted(), shown);
    }
}

#[test]
fn a_message_that_quotes_an_address_keeps_its_words() {
    assert_eq!(
        redact("cannot publish to rtmps://h/live2/abcd-1234: refused, retrying"),
        "cannot publish to rtmps://h/live2/*** refused, retrying"
    );
    assert_eq!(redact("\"rtmp://h/app/k1k2k3\" said no"), "\"rtmp://h/app/***\" said no");
    assert_eq!(redact("rtmp://h and rtmp://h/ stay"), "rtmp://h and rtmp://h/ stay");
}

#[test]
fn other_protocols_keep_their_paths() {
    for url in ["rtsp://cam/Streaming/Channels/101", "http://cam/live/video.mjpeg?channel=1", "stream:cam"] {
        assert_eq!(redact(url), url);
    }
}

#[test]
fn a_message_that_repeats_a_secret_on_its_own_is_scrubbed() {
    for (raw, _, hidden) in CORPUS {
        let spec = SourceSpec::parse(raw).unwrap();
        for secret in hidden.iter().filter(|s| s.len() >= MIN_SCRUBBED && !matches!(**s, "two" | "words")) {
            let said = scrub(&format!("server says: {secret} is not a known stream"), &spec);
            assert!(!said.contains(secret), "{raw}: {said}");
        }
    }
    let spec = SourceSpec::parse("rtsp://admin:letmein99@cam/x?token=tok123456").unwrap();
    assert_eq!(scrub("bad password letmein99 and tok123456", &spec), "bad password *** and ***");
}

/// A key as the services write them: no `#` (it starts an option).
fn key() -> impl proptest::strategy::Strategy<Value = String> {
    "[A-Za-z0-9_:~.%=&?/-]{6,40}"
}

proptest::proptest! {
    #[test]
    fn no_listing_shows_a_stream_key(
        scheme in "rtmp|rtmps|rtmpx|RTMP",
        host in "[a-z]{1,8}(\\.[a-z]{2,3})?(:[0-9]{2,4})?",
        app in "[a-z0-9]{1,8}",
        key in key(),
        at in "|@|@x/",
    ) {
        let raw = format!("{scheme}://{host}/{app}/Zq9{key}{at}Zq9");
        let spec = SourceSpec::parse(&raw).unwrap();
        let shown = format!("{spec} {spec:?}");
        proptest::prop_assert!(!shown.contains("Zq9"), "{} -> {}", raw, shown);
        let said = redact(&format!("push to {raw} failed"));
        proptest::prop_assert!(!said.contains("Zq9"), "{}", said);
        proptest::prop_assert_eq!(redact(&spec.redacted()), spec.redacted());
    }

    #[test]
    fn nor_that_of_a_mistyped_address(scheme in "rtmp|rtmps|RTMPX", slip in "|/|;|\\\\", key in key()) {
        let raw = format!("{scheme}:{slip}host/app/Zq9{key}");
        let spec = SourceSpec::parse(&raw).unwrap();
        let shown = format!("{spec} {spec:?}");
        proptest::prop_assert!(!shown.contains("Zq9"), "{} -> {}", raw, shown);
        let said = redact(&format!("push to {raw} failed"));
        proptest::prop_assert!(!said.contains("Zq9"), "{}", said);
        proptest::prop_assert_eq!(redact(&spec.redacted()), spec.redacted());
    }

    #[test]
    fn redaction_never_panics(raw in "(rtmp://|rtmp:|#key=|ffmpeg:|@|/|\\?|é| |\"|[a-z]){0,20}") {
        let _ = redact(&raw);
        if let Ok(spec) = SourceSpec::parse(&raw) {
            let _ = (spec.redacted(), secrets_of(&spec), scrub(&raw, &spec));
        }
    }
}
