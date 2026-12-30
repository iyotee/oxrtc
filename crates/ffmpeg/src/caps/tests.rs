//! What the FFmpeg that runs can do: the readers on what three releases of
//! FFmpeg print, the questions the answers decide, and the real probe.

use std::path::{Path, PathBuf};

use super::*;
use crate::process::Launch;

/// Outputs of `ffmpeg -hide_banner <option>` kept under `tests/fixtures/caps/`:
/// 8.0.1 is this PC's essentials build, captured whole; 7.1.5 (Debian 13) and
/// 6.1.1 (Ubuntu 24.04) are reduced to the lines the questions below ask about,
/// in the format of those releases (6.1 indents the library lines and writes
/// three filter flags where 8.0 writes two); the test of the installed FFmpeg
/// below reads the real one on each CI line.
fn fixture(release: &str, option: &str) -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/caps").join(release).join(format!("{option}.txt"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn caps_of(release: &str) -> Caps {
    let some = |option: &str| Some(fixture(release, option));
    Caps::from_listings(&Listings {
        version: some("version"),
        encoders: some("encoders"),
        decoders: some("decoders"),
        filters: some("filters"),
        hwaccels: some("hwaccels"),
        devices: some("devices"),
        protocols: some("protocols"),
        hls: some("hls"),
    })
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn the_release_lines_ffmpeg_prints_are_read() {
    let lines = [
        ("ffmpeg version 8.0.1-full_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers", Some(8)),
        ("ffmpeg version 7.1.5-0+deb13u1 Copyright (c) 2000-2026 the FFmpeg developers", Some(7)),
        ("ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers", Some(6)),
        ("ffmpeg version n8.0 Copyright (c) 2000-2025 the FFmpeg developers", Some(8)),
        ("ffmpeg version N-121000-g0123456789 Copyright (c) 2000-2026", Some(u32::MAX)),
        ("ffmpeg version git-2026-01-01 Copyright", None),
        ("not ffmpeg at all", None),
        ("", None),
    ];
    for (line, expected) in lines {
        let major = parse::release(line).and_then(|release| parse::major(&release));
        assert_eq!(major, expected, "{line}");
    }
    let rate = |major| Caps { major, ..Caps::default() }.reads_framerate();
    assert!(rate(Some(8)) && rate(Some(u32::MAX)));
    assert!(!rate(Some(7)) && !rate(None));
}

#[test]
fn ffmpeg_8_0_1_says_what_this_pcs_build_has() {
    let caps = caps_of("8.0.1");
    assert_eq!(caps.version.as_deref(), Some("8.0.1-essentials_build-www.gyan.dev"));
    assert_eq!((caps.major, caps.libavformat), (Some(8), Some((62, 3))));
    for encoder in ["libx264", "libx265", "libopus", "aac", "h264_nvenc", "hevc_nvenc", "mjpeg", "pcm_alaw"] {
        assert!(caps.has_encoder(encoder), "{encoder}");
    }
    assert!(caps.has_decoder("h264") && caps.has_decoder("hevc") && !caps.has_decoder("libx264"));
    assert!(caps.has_filter("drawtext") && caps.has_filter("scale") && caps.has_filter("testsrc"));
    assert!(!caps.has_filter("flite"), "this build has no libflite");
    for device in ["dshow", "gdigrab", "lavfi", "vfwcap", "openal"] {
        assert!(caps.has_indev(device), "{device}");
    }
    assert!(!caps.has_indev("v4l2"));
    for method in ["cuda", "dxva2", "qsv", "d3d11va"] {
        assert!(caps.has_hwaccel(method), "{method}");
    }
    for protocol in ["file", "http", "https", "srt", "rtmp", "tcp", "udp", "hls"] {
        assert!(caps.has_protocol(protocol), "{protocol}");
    }
    assert!(caps.output_protocols.contains("file") && !caps.has_protocol("Input:"));
    assert!(caps.reads_framerate() && caps.reads_initial_burst());
    assert!(caps.warnings().is_empty(), "{:?}", caps.warnings());
    // The log line says the release, the libraries and what is missing.
    let line = caps.summary();
    for part in ["ffmpeg 8.0.1-essentials", "libavformat 62.3", "libx264", "h264_nvenc", "no flite", "cuda"] {
        assert!(line.contains(part), "{part} in {line}");
    }
}

#[test]
fn ffmpeg_7_1_5_and_6_1_1_are_read_with_their_own_formats() {
    let debian = caps_of("7.1.5");
    assert_eq!((debian.major, debian.libavformat), (Some(7), Some((61, 7))));
    assert!(!debian.reads_framerate() && debian.reads_initial_burst());
    assert!(debian.has_filter("flite") && debian.has_filter("drawtext") && debian.has_filter("scale"));
    assert!(debian.has_encoder("h264_vaapi") && debian.has_hwaccel("vaapi") && debian.has_protocol("srt"));
    // `video4linux2,v4l2` is one device with two names, `alsa` one that also writes.
    assert!(debian.has_indev("v4l2") && debian.has_indev("video4linux2") && debian.has_indev("alsa"));
    assert!(!debian.has_indev("xv"), "an output device is not an input");

    let ubuntu = caps_of("6.1.1");
    assert_eq!((ubuntu.major, ubuntu.libavformat), (Some(6), Some((60, 16))));
    assert!(!ubuntu.reads_framerate() && ubuntu.reads_initial_burst(), "60.16 is the first with the burst");
    assert!(ubuntu.has_filter("drawtext") && ubuntu.has_encoder("libopus") && ubuntu.has_indev("x11grab"));
    assert!(ubuntu.summary().contains("flite"));
}

#[test]
fn what_an_older_or_an_unreadable_ffmpeg_cannot_do_is_not_asked_of_it() {
    let at = |libavformat| Caps { libavformat, ..Caps::default() };
    assert!(!at(Some((60, 15))).reads_initial_burst() && !at(Some((59, 27))).reads_initial_burst());
    assert!(at(Some((60, 16))).reads_initial_burst() && at(Some((61, 1))).reads_initial_burst());
    assert!(at(Some((100, 0))).reads_initial_burst());
    assert!(
        !at(None).reads_initial_burst(),
        "an FFmpeg that did not say its libraries is not given an option it may not know"
    );
    // Nothing read at all: nothing is known, nothing is refused.
    let nothing = Caps::from_listings(&Listings::default());
    assert_eq!(nothing, Caps::default());
    assert!(!nothing.reads_framerate() && nothing.warnings().is_empty());
    assert_eq!(nothing.missing_encoder(&words("-c:v libx264")), None);
    assert!(nothing.summary().starts_with("ffmpeg unknown release"));
}

#[test]
fn the_burst_flag_goes_in_front_of_the_re_of_an_input_and_nowhere_else() {
    let modern = Caps::modern();
    let paced = |text: &str, caps: &Caps| {
        let mut args = words(text);
        caps.pace_inputs(&mut args);
        args.join(" ")
    };
    assert_eq!(
        paced("-hide_banner -re -stream_loop -1 -i clip.mp4 -c copy out", &modern),
        "-hide_banner -readrate_initial_burst 0.001 -re -stream_loop -1 -i clip.mp4 -c copy out"
    );
    // No -re, none; a -re of an output (after the input) is not an input's pace.
    assert_eq!(paced("-i clip.mp4 -c copy out", &modern), "-i clip.mp4 -c copy out");
    assert_eq!(paced("-i clip.mp4 -re out", &modern), "-i clip.mp4 -re out");
    // The operator said a burst: it stays.
    assert_eq!(paced("-readrate_initial_burst 2 -re -i x out", &modern), "-readrate_initial_burst 2 -re -i x out");
    // An FFmpeg older than 6.1 fails on the unknown option; one that said nothing is not risked.
    let old = Caps { libavformat: Some((60, 15)), ..Caps::default() };
    assert_eq!(paced("-re -i x out", &old), "-re -i x out");
    assert_eq!(paced("-re -i x out", &Caps::default()), "-re -i x out");
    // Twice is once.
    let mut args = words("-re -i x out");
    modern.pace_inputs(&mut args);
    modern.pace_inputs(&mut args);
    assert_eq!(args.iter().filter(|arg| *arg == "-readrate_initial_burst").count(), 1);
}

#[test]
fn an_hls_input_turns_the_extension_filter_off_only_where_ffmpeg_has_one() {
    let picky = |release: &str| caps_of(release).extension_picky;
    assert_eq!([picky("8.0.1"), picky("7.1.5"), picky("6.1.1")], [Some(true), Some(true), Some(false)]);
    for not_a_listing in ["", "Unknown format 'hls'.", "Demuxer hls [Apple HTTP Live Streaming]:"] {
        assert_eq!(parse::hls_option(not_a_listing, "-extension_picky"), None, "{not_a_listing:?}");
    }

    let left = |text: &str, extension_picky: Option<bool>| {
        let mut args = words(text);
        Caps { extension_picky, ..Caps::default() }.drop_unknown_options(&mut args);
        args.join(" ")
    };
    let hls = "-extension_picky 0 -rw_timeout 5000000 -i http://cam/a.m3u8 -c copy out";
    assert_eq!(left(hls, Some(false)), "-rw_timeout 5000000 -i http://cam/a.m3u8 -c copy out");
    assert_eq!(left(hls, Some(true)), hls);
    assert_eq!(left(hls, None), hls, "an FFmpeg that did not answer is given the template as it is");
    // What the operator asked for and this FFmpeg cannot do is not hidden from them.
    assert_eq!(left("-extension_picky 1 -i x out", Some(false)), "-extension_picky 1 -i x out");
    assert_eq!(left("-i x -extension_picky 0 out", Some(false)), "-i x -extension_picky 0 out");
    assert_eq!(left("-extension_picky", Some(false)), "-extension_picky");
}

#[test]
fn a_plan_with_a_paced_input_is_given_the_burst_flag_only_where_ffmpeg_has_it() {
    use oxrtc_core::SourceSpec;

    use crate::templates::Templates;
    let templates = std::collections::BTreeMap::from([("paced".to_owned(), "-re -i {input}".to_owned())]);
    let spec = SourceSpec::parse("ffmpeg:rtsp://192.0.2.10/live#input=paced#video=h264").unwrap();
    let plan = crate::args::plan(&spec, &Templates::new(&templates), "127.0.0.1:8554", "camera").unwrap();
    let args = plan.args_reading_as("rtsp://127.0.0.1:8554/out", None, &Caps::modern());
    let at = |name: &str| args.iter().position(|arg| arg == name).unwrap();
    assert_eq!(at("-re"), at("-readrate_initial_burst") + 2, "{args:?}");
    assert_eq!(args[at("-readrate_initial_burst") + 1], "0.001");
    let old = plan.args_reading_as("rtsp://127.0.0.1:8554/out", None, &Caps::default());
    assert!(old.iter().any(|arg| arg == "-re") && !old.iter().any(|arg| arg == "-readrate_initial_burst"), "{old:?}");
}

#[test]
fn the_encoders_a_command_line_asks_for_are_those_after_its_last_input() {
    let args = words(
        "-hide_banner -c:v hevc -i in -c:v libx264 -c:a:1 libopus -c:a copy -vcodec mjpeg -codec:a aac -c:v:1 -x {output}",
    );
    assert_eq!(needed_encoders(&args), ["libx264", "libopus", "mjpeg", "aac"]);
    // Before the input the same option names a decoder; with no input, all of it counts.
    assert!(needed_encoders(&words("-c:v h264 -i in -f rtsp out")).is_empty());
    assert_eq!(needed_encoders(&words("-c:v libx264")), ["libx264"]);
    assert!(needed_encoders(&[]).is_empty() && needed_encoders(&words("-c")).is_empty());
}

#[test]
fn an_encoder_that_is_not_listed_is_named_and_one_that_cannot_be_read_is_not_refused() {
    let mut caps = caps_of("8.0.1");
    let h264 = words("-i in -c:v libx264 -c:a libopus out");
    assert_eq!(caps.missing_encoder(&h264), None);
    caps.encoders.remove("libx264");
    assert_eq!(caps.missing_encoder(&h264).as_deref(), Some("libx264"));
    assert_eq!(caps.warnings().len(), 1, "{:?}", caps.warnings());
    assert!(caps.warnings()[0].contains("libx264") && caps.warnings()[0].contains("H.265 to H.264"));
    caps.encoders.remove("libopus");
    assert_eq!(caps.warnings().len(), 2);
    // A copy and the pictures' own pipe format need nothing listed.
    assert_eq!(caps.missing_encoder(&words("-i in -c copy out")), None);
    assert_eq!(caps.missing_encoder(&words("-i in -c:v mjpeg out")), None);
}

#[test]
fn a_listing_larger_than_ffmpegs_is_cut_and_a_name_that_is_not_one_is_dropped() {
    let mut text = String::from("Input:\n");
    for n in 0..(parse::MAX_NAMES + 50) {
        text.push_str(&format!("  proto{n}\n"));
    }
    text.push_str("  not a name\n  bad/name\n");
    text.push_str(&"x".repeat(parse::MAX_NAME + 1));
    let (input, output) = parse::protocols(&text);
    assert_eq!(input.len(), parse::MAX_NAMES);
    assert!(output.is_empty() && !input.contains("bad/name"));
    assert_eq!(parse::bounded(["ok".to_owned(), "no way".to_owned()].into()).len(), 1);
}

#[test]
fn text_that_is_not_a_listing_gives_no_names() {
    let junk = "Hardware acceleration methods:\n\n(none)\nDevices:\n D. = Demuxing\n .E = Muxing\n --\nFilters:\n T.. = Timeline\n";
    assert!(parse::hwaccels(junk).len() <= 1);
    assert!(parse::input_devices(junk).is_empty() && parse::filters(junk).is_empty());
    assert_eq!(parse::libavformat("libavformat nope"), None);
    assert_eq!(parse::libavformat("  libavformat    62.  3.100 / 62.  3.100"), Some((62, 3)));
    assert_eq!(parse::release("ffmpeg version \n"), None);
    // The release word is bounded and printable, whatever follows `version`.
    let long = format!("ffmpeg version {} Copyright", "9".repeat(500));
    assert_eq!(parse::release(&long).map(|r| r.len()), Some(parse::MAX_NAME));
}

/// The installed FFmpeg, as a launch: `OXRTC_FFMPEG` or Chocolatey's, the `PATH`'s on Linux.
fn installed() -> Option<PathBuf> {
    let default =
        if cfg!(windows) { "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe" } else { "ffmpeg" };
    let bin = PathBuf::from(std::env::var("OXRTC_FFMPEG").unwrap_or_else(|_| default.to_owned()));
    (bin.is_file() || !cfg!(windows)).then_some(bin)
}

/// The libavformat major each FFmpeg major ships (6.1 is 60, 7.1 is 61, 8.0 is 62).
fn libavformat_of(major: u32) -> u32 {
    major + 54
}

#[tokio::test]
async fn the_installed_ffmpeg_says_what_it_can_do() {
    let Some(bin) = installed() else {
        crate::skip("no FFmpeg (set OXRTC_FFMPEG)");
        return;
    };
    let config = crate::FfmpegConfig { bin, ..crate::FfmpegConfig::default() };
    let launch = Launch::new(&config);
    let probe = probe::CapsProbe::default();
    assert!(probe.get().is_none());
    let Some(caps) = probe.caps(&launch).await else {
        crate::skip("the FFmpeg found did not answer -version");
        return;
    };
    assert!(probe.get().is_some(), "kept for the build of a source, which never waits");
    let major = caps.major.expect("a release");
    assert!((6..100).contains(&major) || major == u32::MAX, "{:?}", caps.version);
    if major != u32::MAX {
        assert_eq!(caps.libavformat.map(|(m, _)| m), Some(libavformat_of(major)), "{:?}", caps.version);
    }
    // What the relay's transcodes and the stills need, on every line the CI runs.
    for encoder in ["aac", "mjpeg", "pcm_alaw"] {
        assert!(caps.has_encoder(encoder), "{encoder}: {}", caps.summary());
    }
    assert!(caps.has_decoder("h264") && caps.has_filter("scale") && caps.has_protocol("file"));
    assert!(caps.has_protocol("tcp") && caps.has_indev("lavfi"), "{}", caps.summary());
    // Asked once: the second answer is the first.
    assert!(std::sync::Arc::ptr_eq(&caps, &probe.caps(&launch).await.unwrap()));
}

#[tokio::test]
async fn a_program_that_is_not_ffmpeg_gives_no_answer_and_is_asked_again() {
    let config = crate::FfmpegConfig { bin: PathBuf::from("oxrtc-no-such-ffmpeg"), ..crate::FfmpegConfig::default() };
    let probe = probe::CapsProbe::default();
    assert!(probe.caps(&Launch::new(&config)).await.is_none());
    assert!(probe.get().is_none(), "a failed probe is not kept");
}

/// A program that answers as FFmpeg does, from the listings in `dir`
/// (`<option>.txt`): a shell script, a `.cmd` file on Windows.
pub(crate) fn fake_ffmpeg(dir: &Path, listings: &[(&str, String)]) -> PathBuf {
    for (option, text) in listings {
        std::fs::write(dir.join(format!("{option}.txt")), text).unwrap();
    }
    let here = dir.display().to_string();
    if cfg!(windows) {
        let script = dir.join("ffmpeg.cmd");
        let mut text = String::from("@echo off\r\n");
        for (option, _) in listings {
            text.push_str(&format!("if \"%~2\"==\"-{option}\" type \"{here}\\{option}.txt\"\r\n"));
        }
        std::fs::write(&script, text).unwrap();
        script
    } else {
        let script = dir.join("ffmpeg");
        let mut text = String::from("#!/bin/sh\ncase \"$2\" in\n");
        for (option, _) in listings {
            text.push_str(&format!("-{option}) cat '{here}/{option}.txt';;\n"));
        }
        text.push_str("esac\n");
        std::fs::write(&script, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        script
    }
}

/// The listings of FFmpeg 8.0.1 without the encoder `without`.
pub(crate) fn listings_without(without: &str) -> Vec<(&'static str, String)> {
    ["version", "encoders", "decoders", "filters", "hwaccels", "devices", "protocols"]
        .into_iter()
        .map(|option| {
            let text = fixture("8.0.1", option);
            let kept: Vec<&str> = text
                .lines()
                .filter(|line| option != "encoders" || !line.split_whitespace().any(|w| w == without))
                .collect();
            (option, kept.join("\n") + "\n")
        })
        .collect()
}

#[tokio::test]
async fn a_fake_ffmpeg_without_libx264_is_probed_and_read_like_the_real_one() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), &listings_without("libx264"));
    let config = crate::FfmpegConfig { bin, ..crate::FfmpegConfig::default() };
    let caps = probe::CapsProbe::default().caps(&Launch::new(&config)).await.expect("the fake answers -version");
    assert_eq!(caps.major, Some(8));
    assert!(!caps.has_encoder("libx264") && caps.has_encoder("libx265") && caps.has_filter("drawtext"));
    assert_eq!(caps.warnings().len(), 1, "{:?}", caps.warnings());
}
