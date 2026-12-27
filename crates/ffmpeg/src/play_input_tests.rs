//! Tests of the input classifier: what a request may ask to be played, and
//! that FFmpeg is only ever handed one checked argument.

use std::fs;

use super::*;
use crate::paths::plain;

fn policy(dir: &Path) -> InputPolicy {
    InputPolicy { media_dirs: vec![dir.to_owned()], ..InputPolicy::default() }
}

fn classify(text: &str, policy: &InputPolicy) -> Result<PlayInput, InputError> {
    PlayInput::classify(text, Pacing::Auto, policy)
}

fn media() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello.wav"), b"RIFF").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub").join("deep.mp3"), b"ID3").unwrap();
    dir
}

#[test]
fn a_url_of_the_four_schemes_is_handed_over_as_the_one_argument_it_is() {
    let policy = InputPolicy::default();
    for url in [
        "http://example.com/a.mp3",
        "https://example.com:8443/a b".replace(' ', "%20").as_str(),
        "rtsp://127.0.0.1:8554/stream?audio",
        "rtsps://cam.example.org/x",
        "http://[2001:db8::1]:80/a.wav",
        "http://user:pa%24s@example.com/a.wav?token=1&x=2;y=3|z",
    ] {
        let input = classify(url, &policy).unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(input.argument(), url);
        assert!(!input.is_file());
        assert!(input.path().is_none());
    }
    // The scheme is written in lower case, the rest as it came.
    assert_eq!(classify("HTTP://Example.com/A.mp3", &policy).unwrap().argument(), "http://Example.com/A.mp3");
}

#[test]
fn every_other_protocol_is_refused_by_name_before_ffmpeg_starts() {
    let dir = media();
    let policy = InputPolicy { any_path: true, ..policy(dir.path()) };
    for text in [
        "file:///etc/passwd",
        "file:hello.wav",
        "concat:a.wav|b.wav",
        "pipe:0",
        "pipe:",
        "data:audio/wav;base64,UklGRg==",
        "lavfi:sine=f=440",
        "udp://127.0.0.1:1234",
        "tcp://127.0.0.1:1234",
        "rtmp://example.com/live",
        "ftp://example.com/a.mp3",
        "gopher://example.com/",
        "async:http://example.com/a",
        "cache:http://example.com/a",
        "crypto:http://example.com/a",
        "tee:a|b",
        "ffconcat:x",
        "unix:/tmp/x",
        "mmsh://example.com/x",
        "sftp://example.com/x",
        "srt://127.0.0.1:1",
        "x-y.z+1:rest",
    ] {
        let error = classify(text, &policy).unwrap_err();
        assert!(matches!(error, InputError::Scheme(_)), "{text}: {error:?}");
    }
    // A scheme in capitals is the scheme.
    assert!(matches!(classify("FILE:///etc/passwd", &policy), Err(InputError::Scheme(s)) if s == "file"));
    assert!(matches!(classify("Concat:a|b", &policy), Err(InputError::Scheme(s)) if s == "concat"));
}

#[test]
fn what_is_not_text_a_player_may_be_given_is_refused() {
    let policy = InputPolicy::default();
    assert_eq!(classify("", &policy), Err(InputError::Empty));
    assert_eq!(classify("   ", &policy), Err(InputError::Empty));
    for text in ["http://example.com/a\n.mp3", "a\r\nb", "http://example.com/\0", "x\x1b[0m", "http://example.com/\ta"]
    {
        let text = text.replace("\\n", "\n").replace("\\r", "\r");
        assert_eq!(classify(&text, &policy), Err(InputError::Control), "{text:?}");
    }
    assert_eq!(classify("http://example.com/a\nb", &policy), Err(InputError::Control));
    assert_eq!(classify("http://example.com/a\u{85}b", &policy), Err(InputError::Control));
    let long = format!("http://example.com/{}", "a".repeat(MAX_INPUT_BYTES));
    assert_eq!(classify(&long, &policy), Err(InputError::TooLong(long.len())));
    let exact = format!("http://example.com/{}", "a".repeat(MAX_INPUT_BYTES - "http://example.com/".len()));
    assert_eq!(exact.len(), MAX_INPUT_BYTES);
    assert!(classify(&exact, &policy).is_ok());
}

#[test]
fn a_url_that_is_not_one_is_refused_with_its_reason() {
    let policy = InputPolicy::default();
    for text in [
        "http://",
        "http:///a.mp3",
        "http:/a",
        "http:a",
        "http://exa mple.com/a",
        "http://example.com/a b",
        "http://example.com/a\\b",
        "http://example.com/\"x\"",
        "http://example.com/<x>",
        "http://[::1/a",
        "http://[zz]/a",
        "http://example.com:0/a",
        "http://example.com:99999/a",
        "http://example.com:80x/a",
        "http://h\u{e9}.example/a",
        "http://:80/a",
    ] {
        assert!(matches!(classify(text, &policy), Err(InputError::BadUrl(_))), "{text}: {:?}", classify(text, &policy));
    }
    let off = InputPolicy { allow_urls: false, ..InputPolicy::default() };
    assert_eq!(classify("http://example.com/a.mp3", &off), Err(InputError::UrlsOff));
}

#[test]
fn private_addresses_are_refused_in_every_spelling_when_the_policy_says_so() {
    let open = InputPolicy::default();
    let closed = InputPolicy { allow_private_urls: false, ..InputPolicy::default() };
    for url in [
        "http://127.0.0.1/a",
        "http://127.1/a",
        "http://2130706433/a",
        "http://0x7f.1/a",
        "http://0177.0.0.1:8080/a",
        "http://localhost/a",
        "http://LOCALHOST./a",
        "http://[::1]/a",
        "http://[::ffff:7f00:1]/a",
        "http://169.254.169.254/latest/meta-data/",
        "http://metadata.google.internal/",
        "http://10.0.0.5/a",
        "http://192.168.1.10:8123/api/tts",
        "http://nas/a",
        "rtsp://172.16.0.1/x",
        "http://user@127.0.0.1/a",
        "http://example.com@127.0.0.1/a",
        // FFmpeg ends the authority at / or ? only: this one reaches 127.0.0.1.
        "http://example.com#@127.0.0.1/a",
        "http://example.com:80#@127.0.0.1:81/a",
    ] {
        assert!(classify(url, &open).is_ok(), "{url}");
        assert!(
            matches!(classify(url, &closed), Err(InputError::PrivateUrl(_))),
            "{url}: {:?}",
            classify(url, &closed)
        );
    }
    for url in
        ["http://8.8.8.8/a", "https://example.com/a", "http://127.0.0.1@example.com/a", "http://[2606:4700::1111]/a"]
    {
        assert!(classify(url, &closed).is_ok(), "{url}");
    }
}

#[test]
fn a_secret_of_a_url_is_not_in_its_display_or_debug() {
    let input = classify("rtsp://admin:hunter2@example.com/s?token=abc123&x=1", &InputPolicy::default()).unwrap();
    for shown in [input.to_string(), format!("{input:?}")] {
        assert!(!shown.contains("hunter2") && !shown.contains("abc123"), "{shown}");
        assert!(shown.contains("example.com"), "{shown}");
    }
    // The argument is what FFmpeg needs: the secret is in it.
    assert!(input.argument().contains("hunter2"));
}

#[test]
fn pacing_follows_the_kind_of_input_and_what_the_caller_says() {
    let dir = media();
    let policy = policy(dir.path());
    let pace = |text: &str, pacing| PlayInput::classify(text, pacing, &policy).unwrap().realtime();
    // go2rtc: a bare `ffmpeg:<url>` is live, `#input=file` is read at its rate.
    assert!(pace("http://example.com/a.mp3", Pacing::Auto), "a file over HTTP is read at its own rate");
    assert!(!pace("rtsp://127.0.0.1:8554/cam", Pacing::Auto), "another stream is live");
    assert!(!pace("http://example.com/stream", Pacing::Live));
    assert!(pace("rtsp://127.0.0.1:8554/cam", Pacing::Realtime));
    for pacing in [Pacing::Auto, Pacing::Realtime, Pacing::Live] {
        assert!(pace("hello.wav", pacing), "a local file is never read at the speed of the disk");
    }
}

#[test]
fn no_local_path_is_read_unless_the_policy_names_a_directory() {
    let dir = media();
    let file = dir.path().join("hello.wav");
    let file = file.to_str().unwrap();
    assert_eq!(classify(file, &InputPolicy::default()), Err(InputError::FilesOff));
    assert_eq!(classify("hello.wav", &InputPolicy::default()), Err(InputError::FilesOff));
    assert_eq!(classify("/etc/passwd", &InputPolicy::default()), Err(InputError::FilesOff));
    let input = classify(file, &policy(dir.path())).unwrap();
    assert!(input.is_file() && input.realtime());
    assert!(input.path().unwrap().ends_with("hello.wav"));
    assert_eq!(input.argument(), input.path().unwrap().to_str().unwrap());
}

#[test]
fn a_relative_path_is_read_from_the_directories_and_never_out_of_them() {
    let dir = media();
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("secret.wav"), b"RIFF").unwrap();
    let policy = policy(dir.path());
    assert!(classify("hello.wav", &policy).is_ok());
    assert!(classify("sub/deep.mp3", &policy).is_ok());
    assert!(classify("./hello.wav", &policy).is_ok());
    assert_eq!(classify("nothing.wav", &policy), Err(InputError::NotFound));
    assert_eq!(classify("sub", &policy), Err(InputError::NotAFile));
    assert_eq!(classify(".", &policy), Err(InputError::NotAFile));
    // Out of the directory by `..`, by an absolute path, by a drive.
    let up = format!("../{}/secret.wav", other.path().file_name().unwrap().to_str().unwrap());
    assert_eq!(classify(&up, &policy), Err(InputError::OutsideMediaDirs), "{up}");
    assert_eq!(classify("sub/../../no-such-sibling-of-the-media-dir", &policy), Err(InputError::NotFound));
    let secret = other.path().join("secret.wav");
    assert_eq!(classify(secret.to_str().unwrap(), &policy), Err(InputError::OutsideMediaDirs));
    // The file may or may not exist on this machine: either way it is not served.
    assert!(matches!(classify("/etc/passwd", &policy), Err(InputError::OutsideMediaDirs | InputError::NotFound)));
    // The name of a directory beside the media directory that starts the same.
    let sibling = format!("{}-evil", dir.path().display());
    fs::create_dir_all(&sibling).unwrap();
    fs::write(format!("{sibling}/x.wav"), b"RIFF").unwrap();
    assert_eq!(classify(&format!("{sibling}/x.wav"), &policy), Err(InputError::OutsideMediaDirs));
    fs::remove_dir_all(&sibling).unwrap();
}

#[cfg(unix)]
#[test]
fn a_link_that_leaves_the_directory_is_refused() {
    let dir = media();
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("secret.wav"), b"RIFF").unwrap();
    std::os::unix::fs::symlink(other.path().join("secret.wav"), dir.path().join("link.wav")).unwrap();
    std::os::unix::fs::symlink(other.path(), dir.path().join("dirlink")).unwrap();
    let policy = policy(dir.path());
    assert_eq!(classify("link.wav", &policy), Err(InputError::OutsideMediaDirs));
    assert_eq!(classify("dirlink/secret.wav", &policy), Err(InputError::OutsideMediaDirs));
    // A link that stays inside is the file it names.
    std::os::unix::fs::symlink(dir.path().join("hello.wav"), dir.path().join("same.wav")).unwrap();
    assert!(classify("same.wav", &policy).unwrap().path().unwrap().ends_with("hello.wav"));
}

#[test]
fn the_names_that_look_like_options_or_protocols_reach_ffmpeg_as_a_path_or_not_at_all() {
    let dir = media();
    // Names a file system of this machine allows.
    let mut names = vec![
        "-i.wav",
        "--help.wav",
        "-f lavfi.wav",
        "a b.wav",
        "100%.wav",
        "%d.wav",
        "caf\u{e9} \u{4e2d}\u{6587}.wav",
        "a;b.wav",
        "a'b.wav",
        "$(x).wav",
        "&x.wav",
        "lavfi.wav",
        "concat.wav",
        "[0:a].wav",
    ];
    if cfg!(unix) {
        names.extend(["a|b.wav", "a\\b.wav", "x\"y.wav", "<x>.wav", "*.wav", "?.wav"]);
    }
    for name in names {
        fs::write(dir.path().join(name), b"RIFF").unwrap();
        let input = classify(name, &policy(dir.path())).unwrap_or_else(|e| panic!("{name}: {e}"));
        let argument = input.argument();
        assert!(!argument.starts_with('-'), "{name}: {argument}");
        assert!(Path::new(argument).is_absolute(), "{name}: {argument}");
        assert!(argument.ends_with(name), "{name}: {argument}");
        assert!(input.path().unwrap().starts_with(plain(fs::canonicalize(dir.path()).unwrap())));
        // The same name, absolute.
        let again = classify(argument, &policy(dir.path())).unwrap();
        assert_eq!(again.argument(), argument);
    }
    // A file name that starts as a protocol (a file system on Unix allows it) is refused as that
    // protocol, never handed to FFmpeg.
    if cfg!(unix) {
        for name in ["pipe:0.wav", "data:x.wav", "concat:a.wav", "file:b.wav"] {
            fs::write(dir.path().join(name), b"RIFF").unwrap();
            let result = classify(name, &policy(dir.path()));
            assert!(matches!(result, Err(InputError::Scheme(_))), "{name}: {result:?}");
        }
    }
    // A name that is not there is not found, whatever it looks like.
    for name in
        ["-i", "--", "-f lavfi -i sine", "lavfi", "pipe:0x", "%s", "x\\..\\..\\y", "subfile,,start,0,end,0,,:hello.wav"]
    {
        let result = classify(name, &policy(dir.path()));
        assert!(
            matches!(result, Err(InputError::NotFound | InputError::Scheme(_) | InputError::OutsideMediaDirs)),
            "{name}: {result:?}"
        );
    }
}

#[test]
fn any_path_is_go2rtc_s_rule_and_reads_what_exists() {
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("x.wav"), b"RIFF").unwrap();
    let policy = InputPolicy { any_path: true, ..InputPolicy::default() };
    let path = other.path().join("x.wav");
    assert!(classify(path.to_str().unwrap(), &policy).is_ok());
    assert_eq!(classify(other.path().join("nope.wav").to_str().unwrap(), &policy), Err(InputError::NotFound));
    assert_eq!(classify(other.path().to_str().unwrap(), &policy), Err(InputError::NotAFile));
    // A protocol is refused all the same.
    assert!(matches!(classify("concat:a|b", &policy), Err(InputError::Scheme(_))));
}

#[cfg(windows)]
#[test]
fn a_windows_path_is_plain_and_a_drive_is_not_a_scheme() {
    let dir = media();
    let input = classify(dir.path().join("hello.wav").to_str().unwrap(), &policy(dir.path())).unwrap();
    assert!(!input.argument().starts_with(r"\\?\"), "{}", input.argument());
    assert!(input.argument().as_bytes().get(1) == Some(&b':'));
    assert_eq!(plain(PathBuf::from(r"\\?\UNC\host\share\a.wav")), PathBuf::from(r"\\host\share\a.wav"));
    assert_eq!(plain(PathBuf::from(r"\\?\C:\a.wav")), PathBuf::from(r"C:\a.wav"));
    assert_eq!(plain(PathBuf::from(r"\\?\GLOBALROOT\a")), PathBuf::from(r"\\?\GLOBALROOT\a"));
}

#[test]
fn the_scheme_of_a_text_is_what_ffmpeg_reads() {
    assert_eq!(scheme_of("http://x"), Some("http"));
    assert_eq!(scheme_of("a1+b-c.d:x"), Some("a1+b-c.d"));
    assert_eq!(scheme_of("C:\\x"), None);
    assert_eq!(scheme_of("1http://x"), None);
    assert_eq!(scheme_of("no colon"), None);
    assert_eq!(scheme_of("a b:c"), None);
    assert_eq!(scheme_of(":x"), None);
}
