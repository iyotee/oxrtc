//! FFmpeg's command line for playing a sound (D65): a checked input, a
//! fixed set of options, no text from a request but the input as one
//! argument and numbers of this module's own.
//!
//! `-hide_banner -nostdin -v error [-re | live flags] -protocol_whitelist <list> -i <input>
//! -vn -sn -dn -map 0:a:0 [-af volume=V] -ac 1 -ar N -t <max> -f s16le pipe:1`

use std::time::Duration;

use crate::play_input::PlayInput;

/// The protocols FFmpeg may open for a URL input, and for what a playlist or
/// a redirect inside it names: nothing but the network ones (go2rtc names
/// none: any protocol of the build, `file:` and `pipe:` included).
pub(crate) const URL_PROTOCOLS: &str = "http,https,tcp,tls,crypto,rtp,udp,rtsp";

/// The one protocol a local file needs.
pub(crate) const FILE_PROTOCOL: &str = "file";

/// How much of a live input FFmpeg reads, and how much sound it looks at,
/// before it plays: enough to know an MP3 or an AAC stream, little enough to
/// start at once.
const LIVE_PROBE_BYTES: &str = "32768";
const LIVE_PROBE_MICROS: &str = "500000";

/// The loudest a `volume` may be, and the quietest.
pub const MAX_VOLUME: f32 = 4.0;

/// The rates a sound may be asked at.
pub const RATES: std::ops::RangeInclusive<u32> = 8000..=48000;

/// How a sound is read and what comes out of the player.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayLimits {
    /// Samples a second of the PCM that comes out (mono, signed 16-bit
    /// little-endian): the speaker's rate, 16 kHz by default. 8000 to 48000.
    pub rate: u32,
    /// The longest sound played (`-t`); FFmpeg stops there and the byte cap
    /// is this long at the output rate, so a sound that does not end cannot
    /// run on. Within 100 ms and 24 h.
    pub max_duration: Duration,
    /// How long the first sound may take to come (a URL that does not answer,
    /// a file that is decoded very slowly) before the run is given up.
    pub start_timeout: Duration,
    /// How long FFmpeg may give nothing while a sound is playing before the
    /// run is given up (a live input whose source stopped sending).
    pub idle_timeout: Duration,
    /// How far ahead of real time a frame may be handed out: 0 hands each
    /// frame out when its time comes.
    pub lead: Duration,
    /// How much of a live input (one that is not read at its own rate, a
    /// stream of this server) a reader that is behind may be handed: older
    /// frames are dropped, so that a live sound is never held back.
    pub backlog: Duration,
    /// A gain applied by FFmpeg (`volume=`); `None` leaves the sound as it is.
    /// 0 to [`MAX_VOLUME`].
    pub volume: Option<f32>,
    /// Plays a local file again and again until `max_duration` ends it.
    pub looped: bool,
}

impl Default for PlayLimits {
    fn default() -> Self {
        Self {
            rate: 16_000,
            max_duration: Duration::from_secs(600),
            start_timeout: Duration::from_secs(20),
            idle_timeout: Duration::from_secs(10),
            lead: Duration::ZERO,
            backlog: Duration::from_millis(200),
            volume: None,
            looped: false,
        }
    }
}

impl PlayLimits {
    /// Why these limits cannot be played, if they cannot.
    pub(crate) fn check(&self) -> Result<(), String> {
        if !RATES.contains(&self.rate) {
            return Err(format!("a rate of {} Hz: it must be {} to {}", self.rate, RATES.start(), RATES.end()));
        }
        if self.volume.is_some_and(|v| !(0.0..=MAX_VOLUME).contains(&v)) {
            return Err(format!("a volume outside 0 to {MAX_VOLUME}"));
        }
        Ok(())
    }

    /// The frames of a live sound a reader may be behind by.
    pub(crate) fn backlog_frames(&self) -> usize {
        usize::try_from(self.backlog.as_millis() / 20).unwrap_or(usize::MAX).clamp(1, 500)
    }

    /// `max_duration`, held within 100 ms and 24 h.
    pub(crate) fn duration(&self) -> Duration {
        self.max_duration.clamp(Duration::from_millis(100), Duration::from_secs(24 * 3600))
    }

    /// The most bytes the output may be: the duration at the output rate and
    /// a second more. FFmpeg's `-t` ends it first; this ends what does not.
    pub(crate) fn byte_cap(&self) -> u64 {
        (self.duration().as_secs() + 1).saturating_mul(u64::from(self.rate)).saturating_mul(2)
    }
}

/// The arguments of FFmpeg for `input` under `limits`.
pub(crate) fn play_args(input: &PlayInput, limits: &PlayLimits) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-nostats", "-v", "error"].map(String::from).into();
    if input.realtime() {
        args.push("-re".into());
    } else {
        // go2rtc's template for a stream that must not be buffered, and a
        // short look at the stream before the first sound: FFmpeg's default
        // (5 MB or 5 s) held an endless WAV 3.8 s behind the sound that made it.
        args.extend(["-fflags", "nobuffer", "-flags", "low_delay"].map(String::from));
        args.extend(["-probesize", LIVE_PROBE_BYTES, "-analyzeduration", LIVE_PROBE_MICROS].map(String::from));
    }
    if limits.looped && input.is_file() {
        args.extend(["-stream_loop", "-1"].map(String::from));
    }
    if input.is_rtsp() {
        args.extend(["-rtsp_transport", "tcp"].map(String::from));
    }
    let protocols = if input.is_file() { FILE_PROTOCOL } else { URL_PROTOCOLS };
    args.extend(["-protocol_whitelist", protocols].map(String::from));
    if input.is_file() {
        // The demuxers of single files, as for an `ffmpeg:` file (D203): a local
        // playlist or list that names other files is not read, whatever the
        // protocol list says.
        args.extend(["-format_whitelist", crate::protocols::FILE_DEMUXERS].map(String::from));
    }
    args.extend(["-i", input.argument()].map(String::from));
    args.extend(["-vn", "-sn", "-dn", "-map", "0:a:0"].map(String::from));
    if let Some(volume) = limits.volume {
        args.extend(["-af".to_owned(), format!("volume={volume:.3}")]);
    }
    args.extend(["-ac", "1", "-ar"].map(String::from));
    args.push(limits.rate.to_string());
    args.extend(["-t".to_owned(), format!("{:.3}", limits.duration().as_secs_f64())]);
    if !input.realtime() {
        args.extend(["-flush_packets", "1"].map(String::from));
    }
    args.extend(["-f", "s16le", "pipe:1"].map(String::from));
    args
}
