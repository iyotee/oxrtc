//! What the FFmpeg that runs can do (F16 FFIN2): its release, its libavformat,
//! and the encoders, decoders, filters, hardware methods, input devices and
//! protocols it was built with, asked once per factory ([`probe::CapsProbe`]).
//!
//! It replaces `version.rs`, which asked only for the major release (W4, D36):
//! the relay's input flags still read it ([`Caps::reads_framerate`]), and a
//! source whose arguments name an encoder this FFmpeg lacks is refused when it
//! is built, naming it ([`Caps::missing_encoder`]), instead of failing at run
//! time with FFmpeg's text. go2rtc 1.9.15 reads the libavformat line too
//! (`pkg/ffmpeg`, `ParseVersion`) and for `-re` inputs on 60.16 and later adds
//! `-readrate_initial_burst 0.001` ([`Caps::reads_initial_burst`]); it checks
//! nothing else, and MediaMTX 1.21.3 runs no FFmpeg of its own.

use std::collections::BTreeSet;

pub(crate) mod parse;
pub(crate) mod probe;

#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzz;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
pub(crate) mod tests;

/// The first release that reads `a=framerate` from an RTSP description.
const READS_FRAMERATE_FROM: u32 = 8;

/// The first libavformat (FFmpeg 6.1) whose `-re` starts with a half-second
/// burst of the file (`-readrate_initial_burst` defaults to 0.5), which skips
/// the first seconds a live viewer would see.
const BURST_FROM: (u32, u32) = (60, 16);

/// The option that turns the burst off.
const BURST_OFF: [&str; 2] = ["-readrate_initial_burst", "0.001"];

/// The HLS demuxer's filter on segment names, which the `hls` template turns off.
const EXTENSION_PICKY: &str = "-extension_picky";

/// The text each listing printed, `None` for a command that did not answer.
#[derive(Debug, Default, Clone)]
pub(crate) struct Listings {
    pub(crate) version: Option<String>,
    pub(crate) encoders: Option<String>,
    pub(crate) decoders: Option<String>,
    pub(crate) filters: Option<String>,
    pub(crate) hwaccels: Option<String>,
    pub(crate) devices: Option<String>,
    pub(crate) protocols: Option<String>,
    pub(crate) hls: Option<String>,
}

/// What one FFmpeg build can do. Every set is empty when its listing could not
/// be read, and the questions then answer "no" without refusing anything
/// ([`Caps::missing_encoder`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caps {
    /// The release word of `-version` (`8.0.1-essentials_build-www.gyan.dev`).
    pub version: Option<String>,
    /// Its major number, the largest for a development build.
    pub major: Option<u32>,
    /// libavformat's major and minor (`62.3`).
    pub libavformat: Option<(u32, u32)>,
    /// `-encoders`.
    pub encoders: BTreeSet<String>,
    /// `-decoders`.
    pub decoders: BTreeSet<String>,
    /// `-filters`.
    pub filters: BTreeSet<String>,
    /// `-hwaccels` (`cuda`, `vaapi`, `dxva2`, `qsv`...).
    pub hwaccels: BTreeSet<String>,
    /// The input devices of `-devices` (`dshow`, `gdigrab`, `lavfi`, `v4l2`...).
    pub indevs: BTreeSet<String>,
    /// The input protocols of `-protocols` (`file`, `http`, `srt`...).
    pub protocols: BTreeSet<String>,
    /// The output protocols of `-protocols`.
    pub output_protocols: BTreeSet<String>,
    /// Whether `-h demuxer=hls` lists `-extension_picky`; `None` when it could
    /// not be read. No release number says it: the option came with 7.1.1 and
    /// was carried back to older branches, which Ubuntu 24.04's 6.1.1 predates.
    pub extension_picky: Option<bool>,
}

#[cfg(test)]
impl Caps {
    /// An FFmpeg 8.0 (libavformat 62.3) with no listing read: what the argument
    /// tests ask the plan for.
    pub(crate) fn modern() -> Self {
        Self { major: Some(8), libavformat: Some((62, 3)), ..Self::default() }
    }
}

impl Caps {
    /// Reads what the eight commands printed. Nothing here panics, whatever the text.
    pub(crate) fn from_listings(listings: &Listings) -> Self {
        let text = |listing: &Option<String>| listing.as_deref().unwrap_or_default().to_owned();
        let version_text = text(&listings.version);
        let version = parse::release(&version_text);
        let (protocols, output_protocols) = parse::protocols(&text(&listings.protocols));
        Self {
            major: version.as_deref().and_then(parse::major),
            version,
            libavformat: parse::libavformat(&version_text),
            encoders: parse::bounded(crate::hardware::run::parse_encoders(&text(&listings.encoders))),
            decoders: parse::bounded(crate::hardware::run::parse_encoders(&text(&listings.decoders))),
            filters: parse::filters(&text(&listings.filters)),
            hwaccels: parse::hwaccels(&text(&listings.hwaccels)),
            indevs: parse::input_devices(&text(&listings.devices)),
            protocols,
            output_protocols,
            extension_picky: parse::hls_option(&text(&listings.hls), EXTENSION_PICKY),
        }
    }

    /// Whether `ffmpeg -encoders` lists `name` (`h264_nvenc`).
    #[must_use]
    pub fn has_encoder(&self, name: &str) -> bool {
        self.encoders.contains(name)
    }

    /// Whether `ffmpeg -decoders` lists `name`.
    #[must_use]
    pub fn has_decoder(&self, name: &str) -> bool {
        self.decoders.contains(name)
    }

    /// Whether `ffmpeg -filters` lists `name` (`drawtext`).
    #[must_use]
    pub fn has_filter(&self, name: &str) -> bool {
        self.filters.contains(name)
    }

    /// Whether `ffmpeg -hwaccels` lists `name` (`cuda`).
    #[must_use]
    pub fn has_hwaccel(&self, name: &str) -> bool {
        self.hwaccels.contains(name)
    }

    /// Whether `ffmpeg -devices` lists an input device `name` (`dshow`).
    #[must_use]
    pub fn has_indev(&self, name: &str) -> bool {
        self.indevs.contains(name)
    }

    /// Whether `ffmpeg -protocols` lists an input protocol `name` (`srt`).
    #[must_use]
    pub fn has_protocol(&self, name: &str) -> bool {
        self.protocols.contains(name)
    }

    /// Whether FFmpeg reads the rate the relay says (`a=framerate`, 8.0 and later).
    #[must_use]
    pub fn reads_framerate(&self) -> bool {
        self.major.is_some_and(|major| major >= READS_FRAMERATE_FROM)
    }

    /// Whether `-re` starts with a burst (libavformat 60.16 and later) that
    /// `-readrate_initial_burst` must turn off, and which an older FFmpeg
    /// refuses as an unknown option. Not known, not said.
    #[must_use]
    pub fn reads_initial_burst(&self) -> bool {
        self.libavformat.is_some_and(|found| found >= BURST_FROM)
    }

    /// `args` with `-readrate_initial_burst 0.001` in front of the `-re` of an
    /// input, where this FFmpeg has the burst (go2rtc's `Args.String`): the
    /// first seconds of a file reach the viewer. Left as they are when the
    /// operator already said a burst, or when no `-re` comes before the first
    /// `-i`.
    pub(crate) fn pace_inputs(&self, args: &mut Vec<String>) {
        if !self.reads_initial_burst() || args.iter().any(|arg| arg == BURST_OFF[0]) {
            return;
        }
        let first_input = args.iter().position(|arg| arg == "-i").unwrap_or(args.len());
        let Some(at) = args.iter().take(first_input).position(|arg| arg == "-re") else { return };
        args.splice(at..at, BURST_OFF.map(str::to_owned));
    }

    /// `args` without the `-extension_picky 0` of an HLS input where this FFmpeg
    /// is known not to have the option: it refuses the whole command line for
    /// it, and has no such filter to turn off. Any other value stays, for
    /// FFmpeg to say that it does not know it.
    pub(crate) fn drop_unknown_options(&self, args: &mut Vec<String>) {
        if self.extension_picky != Some(false) {
            return;
        }
        let first_input = args.iter().position(|arg| arg == "-i").unwrap_or(args.len());
        let off = |pair: &[String]| matches!(pair, [name, value] if name == EXTENSION_PICKY && value == "0");
        if let Some(at) = args.get(..first_input).and_then(|input| input.windows(2).position(off)) {
            args.drain(at..at + 2);
        }
    }

    /// The first encoder `args` name (`-c:v libx264`, `-c:a:1 libopus`, `-vcodec`)
    /// after the last input that this FFmpeg does not list, `None` when all are
    /// there or when `-encoders` could not be read (nothing is refused on a guess).
    #[must_use]
    pub fn missing_encoder(&self, args: &[String]) -> Option<String> {
        if self.encoders.is_empty() {
            return None;
        }
        needed_encoders(args).into_iter().find(|name| !self.has_encoder(name)).map(str::to_owned)
    }

    /// What a missing component breaks, said once when the probe is read.
    pub(crate) fn warnings(&self) -> Vec<String> {
        if self.encoders.is_empty() {
            return Vec::new();
        }
        let mut said = Vec::new();
        for (encoder, breaks) in [
            ("libx264", "#video=h264 transcodes (H.265 to H.264, the openIVR relay) cannot run"),
            ("libopus", "#audio=opus transcodes cannot run"),
        ] {
            if !self.has_encoder(encoder) {
                said.push(format!("this FFmpeg has no {encoder}: {breaks}"));
            }
        }
        said
    }

    /// The one line logged when the probe is read.
    pub(crate) fn summary(&self) -> String {
        let release = self.version.as_deref().unwrap_or("unknown release");
        let format =
            self.libavformat.map_or_else(String::new, |(major, minor)| format!(" libavformat {major}.{minor}"));
        let encoders: Vec<&str> = ["libx264", "libx265", "libopus", "aac", "h264_nvenc", "hevc_nvenc", "mjpeg"]
            .into_iter()
            .filter(|name| self.has_encoder(name))
            .collect();
        let flite = if self.has_filter("flite") { "flite" } else { "no flite" };
        let hwaccels: Vec<&str> = self.hwaccels.iter().map(String::as_str).collect();
        format!(
            "ffmpeg {release}{format}: {}; {flite}; {} encoders, {} filters, {} input devices, {} input protocols; hwaccels {}",
            if encoders.is_empty() { "none of the usual encoders".to_owned() } else { encoders.join(" ") },
            self.encoders.len(),
            self.filters.len(),
            self.indevs.len(),
            self.protocols.len(),
            if hwaccels.is_empty() { "none".to_owned() } else { hwaccels.join(" ") },
        )
    }
}

/// The options that name an encoder, with or without a stream specifier
/// (`-c:v`, `-c:a:1`, `-codec:v`, `-vcodec`, `-acodec`, `-c`).
fn names_encoder(option: &str) -> bool {
    let base = option.split(':').next().unwrap_or_default();
    matches!(base, "-c" | "-codec" | "-vcodec" | "-acodec")
}

/// The encoders `args` ask for: the value of every codec option after the last
/// `-i` (before it, the same option names a decoder), but `copy`.
pub(crate) fn needed_encoders(args: &[String]) -> Vec<&str> {
    let last_input = args.iter().rposition(|arg| arg == "-i").map_or(0, |at| at + 1);
    let mut names = Vec::new();
    let mut tail = args.iter().skip(last_input);
    while let Some(arg) = tail.next() {
        if names_encoder(arg)
            && let Some(value) = tail.next()
            && value != "copy"
            && !value.starts_with('-')
            && !value.contains('{')
            && !names.contains(&value.as_str())
        {
            names.push(value.as_str());
        }
    }
    names
}
