//! The options of a camera source that say how its speaker is reached, decided
//! without any I/O (F12A3): go2rtc's `#backchannel` and oxrtc's `#talk_*`.

use std::time::Duration;

use oxrtc_core::spec::{MAX_TIMEOUT_SECS, timeout_secs};
use oxrtc_core::{SourceSpec, SpecError, TalkFormat};

/// How a camera's speaker is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TalkOptions {
    /// `#backchannel`: whether the camera may be asked for its speaker. On by
    /// default, as go2rtc's is; `0` is for the doorbells that choke on the
    /// request, which is then never made.
    pub(crate) enabled: bool,
    /// `#talk_format=pcma/8000`: the only format of the camera's lines this
    /// source offers, for a camera whose first lines are not the ones that
    /// work.
    pub(crate) format: Option<TalkFormat>,
    /// `#talk_timeout=N`: how long each step of opening the speaker (the
    /// connection, DESCRIBE, SETUP, PLAY) may wait for the camera, and how
    /// long a camera that does not read its line is waited for.
    pub(crate) timeout: Duration,
}

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

/// Reads `#backchannel`, `#talk_transport`, `#talk_format` and `#talk_timeout`.
/// `default_timeout` is the source's stall timeout: what a camera that says
/// nothing of the speaker is given.
pub(crate) fn parse(spec: &SourceSpec, default_timeout: Duration) -> Result<TalkOptions, SpecError> {
    let enabled = match spec.fragment("backchannel") {
        None | Some("" | "1" | "true") => true,
        Some("0" | "false") => false,
        Some(_) => return Err(invalid("#backchannel must be 0 or 1")),
    };
    match spec.fragment("talk_transport") {
        None | Some("tcp") => {}
        Some("udp" | "auto") => {
            return Err(SpecError::Unsupported(
                "#talk_transport=udp and auto are not done yet (step F12A4): the speaker is reached over TCP".into(),
            ));
        }
        Some(_) => return Err(invalid("#talk_transport must be tcp, udp or auto")),
    }
    let format = match spec.fragment("talk_format") {
        None => None,
        Some(name) => Some(
            TalkFormat::parse(name)
                .ok_or_else(|| invalid("#talk_format must be an audio format such as pcma/8000 or opus/48000/2"))?,
        ),
    };
    let timeout = match spec.fragment("talk_timeout") {
        None => default_timeout,
        Some(raw) => timeout_secs(raw)
            .map(Duration::from_secs)
            .ok_or_else(|| invalid(format!("#talk_timeout must be between 1 and {MAX_TIMEOUT_SECS} seconds")))?,
    };
    Ok(TalkOptions { enabled, format, timeout })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxrtc_core::Codec;

    fn read(raw: &str) -> Result<TalkOptions, SpecError> {
        parse(&SourceSpec::parse(raw).unwrap(), Duration::from_secs(15))
    }

    #[test]
    fn a_source_may_be_a_speaker_unless_it_says_not() {
        for on in ["rtsp://c/x", "rtsp://c/x#backchannel=1", "rtsp://c/x#backchannel=true", "rtsp://c/x#backchannel"] {
            assert!(read(on).unwrap().enabled, "{on}");
        }
        for off in ["rtsp://c/x#backchannel=0", "rtsp://c/x#backchannel=false"] {
            assert!(!read(off).unwrap().enabled, "{off}");
        }
        assert!(matches!(read("rtsp://c/x#backchannel=2"), Err(SpecError::Invalid(_))));
    }

    #[test]
    fn the_talk_options_are_read_and_the_default_timeout_is_the_stall_timeout() {
        let options = read("rtsp://c/x#talk_format=pcma/8000#talk_timeout=7#talk_transport=tcp").unwrap();
        assert_eq!(options.format, Some(TalkFormat::new(Codec::Pcma, 8000, 1)));
        assert_eq!(options.timeout, Duration::from_secs(7));
        assert_eq!(read("rtsp://c/x").unwrap().timeout, Duration::from_secs(15));
        assert_eq!(read("rtsp://c/x").unwrap().format, None);
    }

    #[test]
    fn what_is_wrong_is_refused_and_what_is_not_done_names_its_step() {
        for bad in [
            "rtsp://c/x#talk_format=",
            "rtsp://c/x#talk_format=h264/90000",
            "rtsp://c/x#talk_format=pcma",
            "rtsp://c/x#talk_timeout=0",
            "rtsp://c/x#talk_timeout=abc",
            "rtsp://c/x#talk_transport=sctp",
        ] {
            assert!(matches!(read(bad), Err(SpecError::Invalid(_))), "{bad}");
        }
        for step in ["rtsp://c/x#talk_transport=udp", "rtsp://c/x#talk_transport=auto"] {
            let Err(SpecError::Unsupported(why)) = read(step) else { panic!("{step}") };
            assert!(why.contains("F12A4"), "{why}");
        }
    }
}
