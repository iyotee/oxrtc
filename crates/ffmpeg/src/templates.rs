//! Named argument templates: go2rtc 1.9.15's built-in defaults
//! (`internal/ffmpeg/ffmpeg.go`), overridden by the configuration file's
//! `ffmpeg:` section.
//!
//! Only the operator writes templates (D6): a source may *name* one
//! (`#video=h264`, `#input=dedup_input`, `#raw=my_flags`), never supply one.

use std::collections::BTreeMap;

/// go2rtc's defaults, verbatim (and `hls`, which is oxrtc's), minus `bin` (a separate setting here) and
/// `-fflags nobuffer` in `rtsp` (D11), plus the encoders of `#hardware`
/// (`<codec>/<engine>`: go2rtc's fifteen, then oxrtc's for `qsv`, `amf` and
/// `mf`, F16 FFHW3).
const DEFAULTS: &[(&str, &str)] = &[
    ("global", "-hide_banner"),
    ("timeout", "5"),
    // inputs
    ("file", "-re -i {input}"),
    ("http", "-fflags nobuffer -flags low_delay -i {input}"),
    // Not go2rtc's: an HLS playlist (HSPR2, D223). FFmpeg 8.0.1, measured against an HLS origin that
    // misbehaves on purpose (`bench/hls_src/ffmpeg_path.py`): a segment URL with no extension is refused
    // unless `-extension_picky 0` (token URLs, `/segment/123`), and a segment the origin holds blocks
    // the reader for as long as the origin holds it unless `-rw_timeout` ends it (60 s held: no picture
    // for the rest of a 32 s run, against 7 s of silence). Local files and other protocols stay out of
    // reach: `protocols::HTTP` is the whitelist of every http input, this one included.
    // `-re` (D270): a live playlist hands FFmpeg a whole segment at once, which a viewer's browser
    // then drops most of (9 of 25 pictures a second shown, bench HS01), and an ended one all of it.
    ("hls", "-re -extension_picky 0 -rw_timeout {timeout} -fflags nobuffer -flags low_delay -i {input}"),
    // Without go2rtc's -fflags nobuffer (D11): FFmpeg then discards the
    // packets it read while probing its input, so the keyframe a new
    // subscriber is sent first (the GOP cache) was lost and the transcode
    // waited for the camera's next one. Bench B07, 10 cameras with a 4.8 s
    // GOP, 3 runs each: first frame 6.1 s with it, 1.5 s without; latency
    // 152 ms against 107 ms; steady CPU within 3 %.
    ("rtsp", "-flags low_delay -timeout {timeout} -user_agent go2rtc/ffmpeg -rtsp_flags prefer_tcp -i {input}"),
    ("rtsp/udp", "-fflags nobuffer -flags low_delay -timeout {timeout} -user_agent go2rtc/ffmpeg -i {input}"),
    // output
    ("output", "-user_agent ffmpeg/go2rtc -rtsp_transport tcp -f rtsp {output}"),
    ("output/mjpeg", "-f mjpeg -"),
    ("output/raw", "-f yuv4mpegpipe -"),
    ("output/aac", "-f adts -"),
    ("output/wav", "-f wav -"),
    // video
    (
        "h264",
        "-c:v libx264 -g 50 -profile:v high -level:v 4.1 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p",
    ),
    (
        "h265",
        "-c:v libx265 -g 50 -profile:v main -x265-params level=5.1:high-tier=0 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p",
    ),
    ("mjpeg", "-c:v mjpeg"),
    ("raw", "-c:v rawvideo"),
    ("raw/gray8", "-c:v rawvideo -pix_fmt:v gray8"),
    ("raw/yuv420p", "-c:v rawvideo -pix_fmt:v yuv420p"),
    ("raw/yuv422p", "-c:v rawvideo -pix_fmt:v yuv422p"),
    ("raw/yuv444p", "-c:v rawvideo -pix_fmt:v yuv444p"),
    // audio
    ("opus", "-c:a libopus -application:a lowdelay -min_comp 0"),
    ("opus/16000", "-c:a libopus -application:a lowdelay -min_comp 0 -ar:a 16000 -ac:a 1"),
    ("pcmu", "-c:a pcm_mulaw -ar:a 8000 -ac:a 1"),
    ("pcmu/8000", "-c:a pcm_mulaw -ar:a 8000 -ac:a 1"),
    ("pcmu/16000", "-c:a pcm_mulaw -ar:a 16000 -ac:a 1"),
    ("pcmu/48000", "-c:a pcm_mulaw -ar:a 48000 -ac:a 1"),
    ("pcma", "-c:a pcm_alaw -ar:a 8000 -ac:a 1"),
    ("pcma/8000", "-c:a pcm_alaw -ar:a 8000 -ac:a 1"),
    ("pcma/16000", "-c:a pcm_alaw -ar:a 16000 -ac:a 1"),
    ("pcma/48000", "-c:a pcm_alaw -ar:a 48000 -ac:a 1"),
    ("aac", "-c:a aac"),
    ("aac/16000", "-c:a aac -ar:a 16000 -ac:a 1"),
    ("mp3", "-c:a libmp3lame -q:a 8"),
    ("pcm", "-c:a pcm_s16be -ar:a 8000 -ac:a 1"),
    ("pcm/8000", "-c:a pcm_s16be -ar:a 8000 -ac:a 1"),
    ("pcm/16000", "-c:a pcm_s16be -ar:a 16000 -ac:a 1"),
    ("pcm/48000", "-c:a pcm_s16be -ar:a 48000 -ac:a 1"),
    ("pcml", "-c:a pcm_s16le -ar:a 8000 -ac:a 1"),
    ("pcml/8000", "-c:a pcm_s16le -ar:a 8000 -ac:a 1"),
    ("pcml/16000", "-c:a pcm_s16le -ar:a 16000 -ac:a 1"),
    ("pcml/44100", "-c:a pcm_s16le -ar:a 44100 -ac:a 1"),
    // hardware Intel and AMD on Linux
    // better not to set `-async_depth:v 1` like for QSV, because framedrops
    // `-bf 0` - disable B-frames is very important
    ("h264/vaapi", "-c:v h264_vaapi -g 50 -bf 0 -profile:v high -level:v 4.1 -sei:v 0"),
    ("h265/vaapi", "-c:v hevc_vaapi -g 50 -bf 0 -profile:v main -level:v 5.1 -sei:v 0"),
    ("mjpeg/vaapi", "-c:v mjpeg_vaapi"),
    // hardware Raspberry
    ("h264/v4l2m2m", "-c:v h264_v4l2m2m -g 50 -bf 0"),
    ("h265/v4l2m2m", "-c:v hevc_v4l2m2m -g 50 -bf 0"),
    // hardware Rockchip (hevc has no profile setting)
    ("h264/rkmpp", "-c:v h264_rkmpp -g 50 -bf 0 -profile:v high -level:v 4.1"),
    ("h265/rkmpp", "-c:v hevc_rkmpp -g 50 -bf 0 -profile:v main -level:v 5.1"),
    ("mjpeg/rkmpp", "-c:v mjpeg_rkmpp"),
    // hardware NVidia on Linux and Windows
    // preset=p2 - faster, tune=ll - low latency
    ("h264/cuda", "-c:v h264_nvenc -g 50 -bf 0 -profile:v high -level:v auto -preset:v p2 -tune:v ll"),
    ("h265/cuda", "-c:v hevc_nvenc -g 50 -bf 0 -profile:v main -level:v auto"),
    // hardware Intel on Windows
    ("h264/dxva2", "-c:v h264_qsv -g 50 -bf 0 -profile:v high -level:v 4.1 -async_depth:v 1"),
    ("h265/dxva2", "-c:v hevc_qsv -g 50 -bf 0 -profile:v main -level:v 5.1 -async_depth:v 1"),
    ("mjpeg/dxva2", "-c:v mjpeg_qsv"),
    // hardware macOS
    ("h264/videotoolbox", "-c:v h264_videotoolbox -g 50 -bf 0 -profile:v high -level:v 4.1"),
    ("h265/videotoolbox", "-c:v hevc_videotoolbox -g 50 -bf 0 -profile:v main -level:v 5.1"),
    // oxrtc's: Intel Quick Sync through oneVPL (Windows and Linux), AMD's AMF
    // and Windows Media Foundation (Windows). The pictures are decoded and
    // filtered in system memory, which these encoders read.
    ("h264/qsv", "-c:v h264_qsv -g 50 -bf 0 -profile:v high -level:v 4.1 -async_depth:v 1"),
    ("h265/qsv", "-c:v hevc_qsv -g 50 -bf 0 -profile:v main -level:v 5.1 -async_depth:v 1"),
    ("mjpeg/qsv", "-c:v mjpeg_qsv"),
    ("h264/amf", "-c:v h264_amf -g 50 -bf 0 -profile:v high -level:v 4.1 -usage lowlatency"),
    ("h265/amf", "-c:v hevc_amf -g 50 -profile:v main -level:v 5.1 -usage lowlatency"),
    ("h264/mf", "-c:v h264_mf -g 50 -bf 0"),
    ("h265/mf", "-c:v hevc_mf -g 50 -bf 0"),
];

/// go2rtc's built-in templates as oxrtc keeps them, in their order: what
/// `docs/CONFIGURATION.md` lists (its test compares the two).
pub fn builtin() -> impl Iterator<Item = (&'static str, &'static str)> {
    DEFAULTS.iter().copied()
}

/// FFmpeg's log level, as go2rtc sets it by default (`log.ffmpeg: error`):
/// appended to the global template, overridden or not.
const LOG_LEVEL: &str = " -v error";

/// Default value of `{timeout}`, in seconds, when the `timeout` template does
/// not hold a usable number.
const DEFAULT_TIMEOUT_SECS: u32 = 5;

/// The templates in effect: the defaults, then the configuration on top.
#[derive(Debug, Clone)]
pub(crate) struct Templates {
    map: BTreeMap<String, String>,
}

impl Templates {
    /// The defaults overridden by `config` (the `ffmpeg:` section minus `bin`).
    pub(crate) fn new(config: &BTreeMap<String, String>) -> Self {
        let mut map: BTreeMap<String, String> =
            DEFAULTS.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect();
        for (name, text) in config {
            if name != "bin" {
                map.insert(name.clone(), text.clone());
            }
        }
        if let Some(global) = map.get_mut("global") {
            global.push_str(LOG_LEVEL);
        }
        Self { map }
    }

    /// A template by name; an empty one counts as absent (go2rtc's rule).
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.map.get(name).map(String::as_str).filter(|text| !text.is_empty())
    }

    /// Whether the configuration replaced the built-in template `name` (an operator who wrote their own
    /// `http` template gets it for every http input, playlists too: go2rtc's rule).
    pub(crate) fn is_changed(&self, name: &str) -> bool {
        !self.is_default(name)
    }

    /// Whether the template `name` is go2rtc's built-in one, unchanged by
    /// the configuration: what the native sound transcode encodes as (W5).
    pub(crate) fn is_default(&self, name: &str) -> bool {
        DEFAULTS.iter().find(|(default, _)| *default == name).is_some_and(|(_, text)| self.get(name) == Some(text))
    }

    /// The default socket timeout of the RTSP inputs, in seconds.
    pub(crate) fn timeout_secs(&self) -> u32 {
        self.get("timeout").and_then(|t| t.trim().parse().ok()).filter(|&t| t > 0).unwrap_or(DEFAULT_TIMEOUT_SECS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_overrides_defaults_and_bin_is_not_a_template() {
        let config: BTreeMap<String, String> = [
            ("h264", "-codec:v libx264 -g:v 30"),
            ("dedup_input", "-probesize 32 -i {input}"),
            ("bin", "/usr/bin/ffmpeg"),
            ("opus", ""),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        let t = Templates::new(&config);
        assert_eq!(t.get("h264"), Some("-codec:v libx264 -g:v 30"));
        assert_eq!(t.get("dedup_input"), Some("-probesize 32 -i {input}"));
        assert_eq!(t.get("bin"), None);
        assert_eq!(t.get("opus"), None, "an empty template is no template");
        assert_eq!(t.get("pcma/16000"), Some("-c:a pcm_alaw -ar:a 16000 -ac:a 1"));
        assert_eq!(t.get("global"), Some("-hide_banner -v error"));
    }

    /// What the RTSP server is told an FFmpeg waits is what the plan gives
    /// that FFmpeg: one reading of the template.
    #[test]
    fn the_input_timeout_told_is_the_one_the_plans_are_given() {
        use std::time::Duration;
        for (written, secs) in [(None, 5), (Some("3"), 3), (Some(" 12 "), 12), (Some("soon"), 5), (Some("0"), 5)] {
            let config: BTreeMap<String, String> =
                written.iter().map(|text| ("timeout".to_owned(), (*text).to_owned())).collect();
            assert_eq!(crate::input_timeout(&config), Duration::from_secs(secs), "{written:?}");
            assert_eq!(u64::from(Templates::new(&config).timeout_secs()), secs, "{written:?}");
        }
    }

    /// The RTSP server reads the same `#timeout=` back from the URL of a
    /// stream read by name, to know how long that FFmpeg waits for its answer
    /// (`crates/rtsp-server` `pace.rs`): the first of two, else the template's.
    #[test]
    fn of_two_timeouts_the_first_is_the_one_ffmpeg_is_given() {
        let given = |spec: &str, config: &[(&str, &str)]| {
            let config: BTreeMap<String, String> =
                config.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
            let spec = oxrtc_core::SourceSpec::parse(spec).unwrap();
            let args =
                crate::args::plan(&spec, &Templates::new(&config), "127.0.0.1:8554", "camera_1").unwrap().args("out");
            let at = args.iter().position(|a| a == "-timeout").unwrap();
            (args[at + 1].clone(), args.iter().find(|a| a.starts_with("rtsp://127.0.0.1")).cloned().unwrap())
        };
        let (timeout, url) = given("ffmpeg:camera_1_src#video=h264#timeout=3#timeout=30", &[]);
        assert_eq!(timeout, "3000000");
        assert!(url.contains("source=ffmpeg:camera_1_src%23video%3Dh264%23timeout%3D3%23timeout%3D30"), "{url}");
        assert_eq!(given("ffmpeg:camera_1_src#video=h264", &[]).0, "5000000");
        assert_eq!(given("ffmpeg:camera_1_src#video=h264", &[("timeout", "3")]).0, "3000000");
        assert_eq!(given("ffmpeg:camera_1_src#video=h264#timeout=9", &[("timeout", "3")]).0, "9000000");
    }

    #[test]
    fn timeout_falls_back_to_five_seconds() {
        assert_eq!(Templates::new(&BTreeMap::new()).timeout_secs(), 5);
        let odd: BTreeMap<String, String> = [("timeout".to_owned(), "soon".to_owned())].into();
        assert_eq!(Templates::new(&odd).timeout_secs(), 5);
        let ten: BTreeMap<String, String> = [("timeout".to_owned(), "10".to_owned())].into();
        assert_eq!(Templates::new(&ten).timeout_secs(), 10);
    }
}
