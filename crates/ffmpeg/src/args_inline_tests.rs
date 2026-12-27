//! Inline `#raw=` and `#input=` arguments (F16 FFRAW2), against go2rtc 1.9.15's
//! own command lines: `parseArgs(...).String()` split by `QuoteSplit`, which
//! is what go2rtc hands to `exec`. The cases are go2rtc's README (`#raw=-vf
//! transpose=1`, `#input=-timeout {timeout} -i {input}`), its test of issue
//! 509 (`#raw=-ss 00:00:20`) and its DeckLink test.

use std::collections::BTreeMap;

use super::*;

const RELAY: &str = "127.0.0.1:8554";
const OUTPUT: &str = "{output}";
/// What go2rtc runs for `ffmpeg:rtsp://example.com...` up to the input: the
/// `-allowed_media_types` word is oxrtc's own and the same for every case.
const HEAD: &str = "ffmpeg -hide_banner -v error";
const RTSP: &str =
    "-flags low_delay -timeout 5000000 -user_agent go2rtc/ffmpeg -rtsp_flags prefer_tcp -i rtsp://example.com";
const TAIL: &str = "-user_agent ffmpeg/go2rtc -rtsp_transport tcp -f rtsp {output}";

fn plan_of(spec: &str, config: &[(&str, &str)]) -> Result<Plan, SpecError> {
    let map: BTreeMap<String, String> = config.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&map), RELAY, "camera_1")
}

fn ours(spec: &str) -> Vec<String> {
    plan_of(spec, &[]).unwrap().args(OUTPUT)
}

fn go2rtc(line: &str) -> Vec<String> {
    let mut args = quote_split(line.strip_prefix("ffmpeg ").unwrap()).unwrap();
    // x264 with no thread count in the templates is given two (D49).
    if args.iter().any(|a| a == "libx264") {
        let at = args.iter().rposition(|a| a == "-user_agent").unwrap();
        args.splice(at..at, ["-threads:v".to_owned(), "2".to_owned()]);
    }
    args
}

fn refused(spec: &str) -> String {
    match plan_of(spec, &[]) {
        Err(SpecError::Invalid(why)) => why,
        other => panic!("{spec} was not refused: {other:?}"),
    }
}

const H264: &str =
    "-c:v libx264 -g 50 -profile:v high -level:v 4.1 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p";

#[test]
fn go2rtcs_inline_raw_and_input_give_go2rtcs_vector() {
    let cases = [
        // go2rtc issue 509 (`TestParseArgsFile`): the option goes before `-c copy`.
        (
            "ffmpeg:rtsp://example.com#raw=-ss 00:00:20",
            format!("{HEAD} -allowed_media_types video+audio {RTSP} -ss 00:00:20 -c copy {TAIL}"),
        ),
        // internal/ffmpeg/README.md: `#input=-timeout {timeout} -i {input}`.
        (
            "ffmpeg:rtsp://example.com#input=-timeout {timeout} -i {input}",
            format!("{HEAD} -allowed_media_types video+audio -timeout 5000000 -i rtsp://example.com -c copy {TAIL}"),
        ),
        // `TestDeckLink`, with the input a URL (a device name comes with FFIN6).
        (
            "ffmpeg:rtsp://example.com#video=h264#input=-format_code Hp29 -f decklink -i \"{input}\"",
            format!(
                "{HEAD} -allowed_media_types video -format_code Hp29 -f decklink -i rtsp://example.com {H264} -an {TAIL}"
            ),
        ),
        // internal/mjpeg/README.md: `#raw=-r 10` goes before the codec arguments.
        (
            "ffmpeg:rtsp://example.com#video=h264#raw=-r 10",
            format!("{HEAD} -allowed_media_types video {RTSP} -r 10 {H264} -an {TAIL}"),
        ),
        // Two `#raw=` are two lists, in the order written.
        (
            "ffmpeg:rtsp://example.com#raw=-ss 5#raw=-t 3",
            format!("{HEAD} -allowed_media_types video+audio {RTSP} -ss 5 -t 3 -c copy {TAIL}"),
        ),
        // An inline audio option beside a template.
        (
            "ffmpeg:rtsp://example.com#audio=opus#raw=-af volume=2",
            format!(
                "{HEAD} -allowed_media_types audio {RTSP} -af volume=2 -c:a libopus -application:a lowdelay -min_comp 0 -vn {TAIL}"
            ),
        ),
    ];
    for (spec, line) in cases {
        let (got, want) = (ours(spec), go2rtc(&line));
        assert_eq!(got, want, "{spec}");
    }
}

/// go2rtc keeps the last `-vf` of the line and drops the others without a
/// word; here the chains join, the plan's own first.
#[test]
fn an_inline_video_filter_joins_the_plans_own() {
    let alone = ours("ffmpeg:rtsp://example.com#video=h264#raw=-vf transpose=1");
    assert_eq!(
        alone,
        go2rtc(&format!("{HEAD} -allowed_media_types video {RTSP} {H264} -an -vf \"transpose=1\" {TAIL}"))
    );
    let with_width = ours("ffmpeg:rtsp://example.com#video=h264#width=640#raw=-vf transpose=1");
    assert_eq!(
        with_width,
        go2rtc(&format!("{HEAD} -allowed_media_types video {RTSP} {H264} -an -vf \"scale=640:-1,transpose=1\" {TAIL}"))
    );
    let two = ours("ffmpeg:rtsp://example.com#video=h264#raw=-vf hflip#raw=-vf vflip");
    assert_eq!(two.iter().filter(|a| *a == "-vf").count(), 1, "{two:?}");
    assert!(two.iter().any(|a| a == "hflip,vflip"), "{two:?}");
}

#[test]
fn a_template_of_the_file_wins_over_inline_text_and_stays_free() {
    let plan = plan_of("ffmpeg:rtsp://example.com#raw=mine", &[("mine", "-vf negate -f whatever")]).unwrap();
    assert!(plan.args(OUTPUT).windows(2).any(|w| w == ["-f", "whatever"]));
    let plan = plan_of("ffmpeg:rtsp://example.com#input=mine", &[("mine", "-re -i {input}")]).unwrap();
    assert!(plan.args(OUTPUT).iter().any(|a| a == "-re"));
}

#[test]
fn a_bare_word_that_is_no_template_is_told_so() {
    assert!(refused("ffmpeg:rtsp://example.com#raw=h265x").contains("no template named"));
    assert!(refused("ffmpeg:rtsp://example.com#input=nothing").contains("no template named"));
}

#[test]
fn hostile_inline_text_is_refused_naming_the_fragment_and_the_token() {
    for (spec, token) in [
        ("ffmpeg:rtsp://example.com#raw=-y out.mp4", "-y"),
        ("ffmpeg:rtsp://example.com#raw=-vf movie=/etc/passwd", "movie"),
        ("ffmpeg:rtsp://example.com#raw=-filter_complex [0:v]null", "-filter_complex"),
        ("ffmpeg:rtsp://example.com#raw=-f mp4 /tmp/x.mp4", "-f"),
        ("ffmpeg:rtsp://example.com#raw=-i /etc/passwd", "-i"),
        ("ffmpeg:rtsp://example.com#raw=-protocol_whitelist file", "-protocol_whitelist"),
        ("ffmpeg:rtsp://example.com#input=-f lavfi -i {input}", "lavfi"),
        ("ffmpeg:rtsp://example.com#input=-i /etc/passwd", "-i"),
        ("ffmpeg:rtsp://example.com#input=-fflags nobuffer", "-i"),
        ("ffmpeg:rtsp://example.com#input=-i {input} -y out.mp4", "-i"),
    ] {
        let why = refused(spec);
        let fragment = if spec.contains("#raw=") { "#raw" } else { "#input" };
        assert!(why.contains(fragment) && why.contains(token), "{spec}: {why}");
        assert!(why.contains("template"), "the sentence says where anything else goes: {why}");
    }
}

#[test]
fn a_refusal_does_not_repeat_a_credential() {
    let why = refused("ffmpeg:rtsp://example.com#raw=-ss rtsp://admin:hunter2@cam/x");
    assert!(!why.contains("hunter2") && !why.contains("admin"), "{why}");
    let why = refused("ffmpeg:rtsp://example.com#input=rtsp://admin:hunter2@cam/x -i {input}");
    assert!(!why.contains("hunter2"), "{why}");
}

#[test]
fn an_inline_value_is_still_a_transcode() {
    assert!(plan_of("ffmpeg:rtsp://example.com#raw=-an", &[]).unwrap().transcodes());
}
