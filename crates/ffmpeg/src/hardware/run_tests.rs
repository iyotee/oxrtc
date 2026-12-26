use std::collections::BTreeSet;
use std::time::Instant;

use super::super::real_ffmpeg;
use super::*;
use crate::FfmpegConfig;

const LISTING: &str = "Encoders:
 V..... = Video
 A..... = Audio
 S..... = Subtitle
 .F.... = Frame-level multithreading
 ..S... = Slice-level multithreading
 ------
 V....D libx264              libx264 H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10 (codec h264)
 V....D h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)
 V..... h264_qsv             H.264 / AVC / MPEG-4 AVC (Intel Quick Sync Video acceleration) (codec h264)
 VFS..D mjpeg                MJPEG (Motion JPEG)
 A....D aac_mf               AAC via MediaFoundation (codec aac)
 S..... ssa                  ASS (Advanced SubStation Alpha) subtitle (codec ass)
";

#[test]
fn the_encoder_listing_is_read_by_its_flag_column() {
    let names = parse_encoders(LISTING);
    let expected: BTreeSet<String> =
        ["libx264", "h264_nvenc", "h264_qsv", "mjpeg", "aac_mf", "ssa"].map(String::from).into();
    assert_eq!(names, expected, "the legend lines ('V..... = Video') name no encoder");
    for junk in ["", "\n\n", "Encoders:", " V.... x", " X..... foo", " V....D", "V....D\tname", " VXXXXX nope"] {
        let found = parse_encoders(junk);
        assert!(found.len() <= 1, "{junk:?} -> {found:?}");
    }
    assert!(parse_encoders(" VXXXXX nope").is_empty() && parse_encoders(" V.... x").is_empty());
    assert!(parse_encoders("V....D\tname").contains("name"));
}

#[test]
fn any_text_is_read_without_a_panic() {
    use proptest::prelude::*;
    proptest!(ProptestConfig::with_cases(512), |(text in "\\PC{0,400}")| {
        for name in parse_encoders(&text) {
            prop_assert!(!name.is_empty() && !name.contains(char::is_whitespace));
        }
    });
    proptest!(ProptestConfig::with_cases(256), |(text in "[VAS.FSXBD =\\-a-z0-9_\n]{0,300}")| {
        let names = parse_encoders(&text);
        prop_assert!(!names.contains("="));
    });
}

#[test]
fn a_reason_is_cut_on_a_character_boundary() {
    assert_eq!(cut("abc", 200), "abc");
    assert_eq!(cut(&"x".repeat(500), WHY_BYTES).len(), WHY_BYTES);
    let accents = "é".repeat(300);
    let cut = cut(&accents, WHY_BYTES);
    assert!(cut.len() <= WHY_BYTES && cut.chars().all(|c| c == 'é'));
    assert_eq!(Outcome::failed("x".repeat(1000)).why.unwrap().len(), WHY_BYTES);
}

/// A program that does what a probe's FFmpeg may do, from what any system has.
fn shell(script: &str) -> (Launch, Vec<String>) {
    let (bin, flag) = if cfg!(windows) { ("cmd", "/c") } else { ("sh", "-c") };
    let config = FfmpegConfig { bin: bin.into(), ..FfmpegConfig::default() };
    (Launch::new(&config), vec![flag.to_owned(), script.to_owned()])
}

#[tokio::test]
async fn a_process_that_exits_zero_is_a_success() {
    let (launch, args) = shell("exit 0");
    assert_eq!(run_process(&launch, &args, Duration::from_secs(20)).await, Outcome::OK);
}

#[tokio::test]
async fn a_failure_keeps_its_error_lines_redacted() {
    let script = if cfg!(windows) {
        "echo [h264_nvenc @ 0x000001f97d146600] OpenEncodeSessionEx failed 1>&2 & echo rtsp://admin:hunter2@cam/x 1>&2 & exit 3"
    } else {
        "echo '[h264_nvenc @ 0x000001f97d146600] OpenEncodeSessionEx failed' >&2; echo rtsp://admin:hunter2@cam/x >&2; exit 3"
    };
    let (launch, args) = shell(script);
    let outcome = run_process(&launch, &args, Duration::from_secs(20)).await;
    assert!(!outcome.ok);
    let why = outcome.why.unwrap();
    assert!(why.contains("OpenEncodeSessionEx failed"), "{why}");
    assert!(!why.contains("hunter2") && why.contains("***"), "{why}");
    assert!(why.starts_with("[h264_nvenc] OpenEncodeSessionEx"), "the context address is left out: {why}");
    assert!(why.len() <= WHY_BYTES);
}

#[tokio::test]
async fn a_failure_with_no_words_says_how_it_ended() {
    let (launch, args) = shell("exit 7");
    let why = run_process(&launch, &args, Duration::from_secs(20)).await.why.unwrap();
    assert!(why.contains('7'), "{why}");
}

/// A probe that hangs is killed at its limit, with what it started, and does
/// not hold the pool.
#[tokio::test]
async fn a_hung_probe_is_killed_at_its_limit() {
    let script = if cfg!(windows) { "ping -n 60 127.0.0.1 >nul" } else { "sleep 60" };
    let (launch, args) = shell(script);
    let started = Instant::now();
    let outcome = run_process(&launch, &args, Duration::from_millis(400)).await;
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
    assert!(!outcome.ok);
    assert!(outcome.why.unwrap().contains("killed"));
}

/// A flood on the error output is read and dropped: bounded memory, the
/// verdict still the exit code's, the reason still cut.
#[tokio::test]
async fn a_flood_of_output_is_bounded() {
    let script = if cfg!(windows) {
        "for /l %i in (1,1,3000) do @echo 0123456789012345678901234567890123456789012345678901234567890123456789 1>&2 & exit 1"
    } else {
        "i=0; while [ $i -lt 3000 ]; do echo 0123456789012345678901234567890123456789012345678901234567890123456789 >&2; i=$((i+1)); done; exit 1"
    };
    let (launch, args) = shell(script);
    let outcome = run_process(&launch, &args, Duration::from_secs(60)).await;
    assert!(!outcome.ok);
    assert!(outcome.why.unwrap().len() <= WHY_BYTES);
}

/// The real FFmpeg, the real argument vectors: software encoders answer OK,
/// an encoder FFmpeg lacks and a device this machine lacks answer ERROR with
/// a reason, and the encoder listing is read.
#[tokio::test]
async fn the_real_ffmpeg_answers_for_software_and_for_what_is_missing() {
    let Some(bin) = real_ffmpeg() else { return };
    let config = FfmpegConfig { bin, ..FfmpegConfig::default() };
    let launch = Launch::new(&config);
    let args = |codec: &str| {
        [
            "-hide_banner",
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2",
            "-t",
            "1",
            "-c",
            codec,
            "-f",
            "null",
            "-",
        ]
        .map(String::from)
    };
    assert_eq!(run_process(&launch, &args("mjpeg"), Duration::from_secs(30)).await, Outcome::OK);
    let missing = run_process(&launch, &args("no_such_encoder"), Duration::from_secs(30)).await;
    assert!(!missing.ok);
    assert!(missing.why.unwrap().to_lowercase().contains("no_such_encoder"));

    let runner = Ffmpeg(launch);
    let names = runner.encoders(Duration::from_secs(30)).await.expect("the listing");
    assert!(names.contains("mjpeg"), "{} names", names.len());
}

/// A flood on the error output is read to its end and the reason keeps the
/// cause: the first lines, not the last.
#[tokio::test]
async fn the_reason_is_the_first_lines_not_the_last() {
    let mut text = String::from(
        "[a @ 0x0000000000abcdef] the cause\nthe first consequence\n\n  \nthe second\nthe third\nthe fourth\n",
    );
    for i in 0..5000 {
        text.push_str(&format!("noise {i}\n"));
    }
    let said = first_lines(text.as_bytes()).await.unwrap();
    assert_eq!(said, "[a] the cause | the first consequence | the second | the third");
    assert_eq!(first_lines(&b""[..]).await, None);
    assert_eq!(first_lines(&b" \r\n\r\n"[..]).await, None);
}
