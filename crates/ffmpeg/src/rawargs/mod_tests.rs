//! The checker against go2rtc's own lines (all accepted, in go2rtc's order) and
//! against hostile ones (all refused, the first bad token named).

use super::{Checker, RawError};
use crate::split::quote_split;

/// Lines go2rtc 1.9.15's templates, README, wiki and tests write after `#raw=`.
const RAW_ACCEPTED: &[&str] = &[
    "-vf transpose=1",
    "-ss 00:00:20",
    "-r 10",
    "-c:v libx264 -g 50 -profile:v high -level:v 4.1 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p",
    "-c:v libx265 -g 50 -profile:v main -x265-params level=5.1:high-tier=0 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p",
    "-c:v mjpeg",
    "-c:v rawvideo -pix_fmt:v gray8",
    "-c:a libopus -application:a lowdelay -min_comp 0",
    "-c:a libopus -application:a lowdelay -min_comp 0 -ar:a 16000 -ac:a 1",
    "-c:a pcm_mulaw -ar:a 8000 -ac:a 1",
    "-c:a pcm_alaw -ar:a 16000 -ac:a 1",
    "-c:a aac",
    "-c:a libmp3lame -q:a 8",
    "-c:a pcm_s16be -ar:a 48000 -ac:a 1",
    "-c:v h264_vaapi -g 50 -bf 0 -profile:v high -level:v 4.1 -sei:v 0",
    "-c:v hevc_vaapi -g 50 -bf 0 -profile:v main -level:v 5.1 -sei:v 0",
    "-c:v h264_v4l2m2m -g 50 -bf 0",
    "-c:v h264_rkmpp -g 50 -bf 0 -profile:v high -level:v 4.1",
    "-c:v h264_nvenc -g 50 -bf 0 -profile:v high -level:v auto -preset:v p2 -tune:v ll",
    "-c:v hevc_nvenc -g 50 -bf 0 -profile:v main -level:v auto",
    "-c copy",
    "-an",
    "-vn",
    "-vf \"scale=1280:720\"",
    "-vf scale=-2:720,transpose=2",
    "-vf transpose=1,transpose=1",
    "-vf hflip",
    "-af volume=2",
    "-af \"aresample=16000,volume=0.5dB\"",
    "-af highpass=frequency=200,lowpass=3000",
    "-t 2",
    "-ss 00:00:01 -t 2",
    "-map 0:v:0 -map 0:a:0",
    "-b:v 2M -maxrate 2M -bufsize 2M",
    "-vf fps=10",
    "-vf \"crop=iw:ih*0.8:0:0\"",
    "-s 640x360",
    "-crf 23 -preset veryfast",
    "-vf format=yuv420p,setpts=PTS-STARTPTS",
    "-af atempo=1.5",
    "-vf \"eq=brightness=0.1:contrast=1.2,hue=s=0\"",
    "-vf yadif=0:-1:0",
    "-fps_mode vfr",
    "-vf unsharp=5:5:1.0",
    "-flags +low_delay -fflags +nobuffer",
    "-pix_fmt yuv420p -threads 2",
    "-vf scale=trunc(iw/2)*2:trunc(ih/2)*2",
    "-af pan=mono|c0=0.5*c0+0.5*c1",
    "-ss 1:30 -to 2:00:00.5",
    "-vf trim=start=1:duration=5,setpts=PTS-STARTPTS",
];

/// Lines of `#input=`.
const INPUT_ACCEPTED: &[&str] = &[
    "-fflags nobuffer -flags low_delay -i {input}",
    "-fflags nobuffer -flags low_delay -timeout {timeout} -user_agent go2rtc/ffmpeg -rtsp_flags prefer_tcp -i {input}",
    "-fflags nobuffer -flags low_delay -timeout {timeout} -user_agent go2rtc/ffmpeg -i {input}",
    "-timeout {timeout} -i {input}",
    "-format_code Hp29 -f decklink -i \"{input}\"",
    "-re -i {input}",
    "-rtsp_transport udp -i {input}",
    "-use_wallclock_as_timestamps 1 -i {input}",
    "-analyzeduration 1000000 -probesize 500000 -i {input}",
    "-f v4l2 -video_size 640x480 -framerate 30 -i {input}",
    "-stream_loop -1 -re -i {input}",
    "-readrate 1 -readrate_initial_burst 0.001 -i {input}",
    "-i {input}",
    "-timeout 5000000 -i {input}",
];

fn raw(text: &str) -> Result<Vec<String>, RawError> {
    Checker::new().raw(text)
}

fn input(text: &str) -> Result<Vec<String>, RawError> {
    Checker::new().input(text)
}

#[test]
fn go2rtc_raw_lines_are_accepted_in_go2rtcs_order() {
    for line in RAW_ACCEPTED {
        let out = raw(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert_eq!(out, quote_split(line).unwrap(), "{line}");
    }
    assert!(RAW_ACCEPTED.len() >= 40);
}

#[test]
fn go2rtc_input_lines_are_accepted_in_go2rtcs_order() {
    for line in INPUT_ACCEPTED {
        let out = input(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert_eq!(out, quote_split(line).unwrap(), "{line}");
    }
}

/// Everything below is refused, and the sentence says which token.
const RAW_HOSTILE: &[(&str, &str)] = &[
    ("-i /etc/passwd", "-i"),
    ("-filter_complex \"movie=/etc/passwd[o]\"", "-filter_complex"),
    ("-vf movie=/etc/passwd", "movie"),
    ("-vf \"subtitles=/etc/passwd\"", "subtitles"),
    ("-y out.mp4", "-y"),
    ("-f mp4 out.mp4", "-f"),
    ("-vf \"scale=1:1,movie=x\"", "movie"),
    ("-metadata title=x", "-metadata"),
    ("-protocol_whitelist file,http", "-protocol_whitelist"),
    ("-headers \"X: y\"", "-headers"),
    ("-attach /etc/passwd", "-attach"),
    ("-ss", "-ss"),
    ("-ss -t 5", "-ss"),
    ("-ss 1e3", "1e3"),
    ("-ss 00:99:00", "00:99:00"),
    ("-t 100:00:00", "100:00:00"),
    ("-g 99999", "99999"),
    ("-crf 52", "52"),
    ("-b:v 5G", "5G"),
    ("-s 1x1", "1x1"),
    ("-s 640x", "640x"),
    ("-c:v \"libx264;rm\"", "libx264;rm"),
    ("-c:v ../x", "../x"),
    ("-map 1:v:0", "1:v:0"),
    ("-map 0:s:0", "0:s:0"),
    ("-map 0:v:10", "0:v:10"),
    ("-vf \"drawtext=text=a\"", "font"),
    ("-vf \"scale=iw:ih,\"", "empty"),
    ("-af \"amovie=x\"", "amovie"),
    ("-vf \"scale=w=1:file=/x\"", "file"),
    ("-vf \"scale=\\x\"", "scale"),
    ("-vf \"scale='1':2\"", "scale"),
    ("-vf \"geq=r=1\"", "geq"),
    ("-vf \"sendcmd=f=/x\"", "sendcmd"),
    ("-vf \"lut3d=/x\"", "lut3d"),
    ("-vf \"scale=system(1):1\"", "function"),
    ("-vf \"scale=iw/(:1\"", "expression"),
    ("-an extra", "extra"),
    ("libx264", "libx264"),
    ("-unknown_opt 1", "-unknown_opt"),
    ("-c copy -c copy", "-c"),
    ("-vf scale=1:1 -vf scale=2:2", "-vf"),
    ("-ac 100", "100"),
    ("-ar 1", "-ar"),
    ("-r 0", "-r"),
    ("-r 5000", "-r"),
    ("-level:v 99", "99"),
    ("-user_agent x", "-user_agent"),
    ("-timeout 5", "-timeout"),
    ("-re", "-re"),
    ("-i {input}", "-i"),
    ("-hwaccel cuda", "-hwaccel"),
    ("-report", "-report"),
    ("-pass 1", "-pass"),
    ("-vf transpose=5", "transpose"),
    ("-c:v \"", "unterminated"),
    ("-pix_fmt \"yuv420p -y\"", "yuv420p -y"),
    ("-x264-params \"keyint=1;x=2\"", "keyint"),
    ("-flags +bogus", "-flags"),
    ("-af pan=stereo|c0=system(c0)", "pan"),
    ("-vf fps=0", "fps"),
    ("-vf scale=iw/2:{input}", "scale"),
    ("", "empty"),
    ("-an \u{1}", "control"),
    // Encoder settings that write or read a file in the server's directory
    // (measured on FFmpeg 8.0.1: each made or replaced one).
    ("-x264-params dump-yuv=oxrtc.yaml", "dump-yuv"),
    ("-x264-params dump_yuv=oxrtc.yaml", "dump_yuv"),
    ("-x264opts stats=s.log:pass=1", "stats"),
    ("-x264-params cqmfile=oxrtc.yaml", "cqmfile"),
    ("-x264-params opencl-clbin=a.bin", "opencl-clbin"),
    ("-x264-params no-dump-yuv=a", "no-dump-yuv"),
    ("-x265-params csv=oxrtc.yaml", "csv"),
    ("-x265-params analysis-save=a.dat", "analysis-save"),
    ("-x265-params stats=a:pass=1", "stats"),
    ("-x265-params scaling-list=a", "scaling-list"),
];

#[test]
fn encoder_settings_that_name_no_file_pass_in_both_spellings() {
    for line in [
        "-x265-params level=5.1:high-tier=0",
        "-x265-params keyint=50:min_keyint=50:no-sao=1:log-level=error",
        "-x264-params keyint=50:min-keyint=50:scenecut=0:no-mbtree=1",
        "-x264opts bframes=0:sliced_threads=1:vbv-maxrate=2000:vbv-bufsize=4000",
    ] {
        raw(line).unwrap_or_else(|e| panic!("{line}: {e}"));
    }
}

#[test]
fn hostile_raw_lines_are_refused_and_name_their_token() {
    assert!(RAW_HOSTILE.len() >= 60);
    for (line, word) in RAW_HOSTILE {
        let err = raw(line).err().unwrap_or_else(|| panic!("accepted: {line:?}"));
        let said = err.to_string();
        assert!(said.contains(word), "{line:?}: {said:?} does not name {word:?}");
    }
}

#[test]
fn hostile_input_lines_are_refused() {
    let lines = [
        "-i {input} -y out",
        "-i /etc/passwd",
        "-fflags nobuffer",
        "-i {input} -i {input}",
        "-f lavfi -i {input}",
        "-f concat -i {input}",
        "-ss 5 -to 6 -i {input}",
        "-protocol_whitelist file -i {input}",
        "-timeout abc -i {input}",
        "-c:v libx264 -i {input}",
        "-vf scale=1:1 -i {input}",
        "-user_agent \"a b\" -i {input}",
        "-i {input} {input}",
        "-readrate 1 -f lavfi -i \"flite=text='1 2 3'\"",
        "-i \"{input} \"",
        "-an -i {input}",
        "{input}",
        "-f decklink",
    ];
    for line in lines {
        assert!(input(line).is_err(), "accepted: {line:?}");
    }
}

#[test]
fn size_limits() {
    let long = format!("-user_agent {}", "a".repeat(121));
    assert!(matches!(Checker::new().input(&format!("{long} -i {{input}}")), Err(RawError::Size(_))));
    assert!(matches!(raw(&"-an ".repeat(300)), Err(RawError::Size(_))));
    let maps = "-map 0:v:0 ".repeat(40);
    assert!(matches!(raw(&maps), Err(RawError::Size(_))));
    assert!(raw(&"-map 0:v:0 ".repeat(30)).is_ok());
}

#[test]
fn credentials_in_a_refused_value_are_not_repeated() {
    let said = raw("-ss rtsp://user:hunter2@host/x").unwrap_err().to_string();
    assert!(!said.contains("hunter2") && !said.contains("user"), "{said}");
    let said = raw("-vf movie=rtsp://user:hunter2@host/x").unwrap_err().to_string();
    assert!(!said.contains("hunter2"), "{said}");
}

#[test]
fn a_known_codec_list_narrows_codec_names() {
    let checker = Checker::new().with_codecs(["libx264".to_owned()]);
    assert!(checker.raw("-c:v libx264").is_ok());
    assert!(checker.raw("-c:v copy").is_ok());
    let said = checker.raw("-c:v libx265").unwrap_err().to_string();
    assert!(said.contains("libx265") && said.contains("1 known"), "{said}");
}

#[test]
fn drawtext_goes_through_the_builder_only() {
    let font = std::env::temp_dir().join("Arial.ttf");
    let checker = Checker::new().with_fonts(crate::filters::drawtext::FontSet::new([font]));
    let out = checker.raw("-vf \"drawtext=text=hello world:fontsize=20,scale=1:1\"").unwrap();
    assert_eq!(out.first().map(String::as_str), Some("-vf"));
    let chain = out.get(1).unwrap();
    assert!(chain.starts_with("drawtext=") && chain.ends_with(",scale=1:1"), "{chain}");
    for refused in ["drawtext=textfile=/etc/passwd", "drawtext=text=a:fontfile=/etc/passwd", "drawtext=text=a:reload=1"]
    {
        assert!(checker.raw(&format!("-vf \"{refused}\"")).is_err(), "{refused}");
    }
}
