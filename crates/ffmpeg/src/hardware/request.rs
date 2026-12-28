//! What a source's `#hardware` asks for (F16 FFHW3).

use super::Engine;

/// `#hardware` and `#hardware=<engine>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// `#hardware`: the first engine of this platform whose probe worked for
    /// the codec ([`HardwareProbe::auto_engine`](super::HardwareProbe::auto_engine)).
    Auto,
    /// `#hardware=cuda`: that engine, with no probe, as go2rtc runs it. Never
    /// [`Engine::Software`] (that is no request).
    Engine(Engine),
}

impl Request {
    /// The request a `#hardware` value makes: `None` for `software` (go2rtc
    /// matches no engine then and changes nothing), an error naming the
    /// engines for any other word (go2rtc ignores it, and the source runs in
    /// software without anyone being told: D6 refuses what it cannot honour).
    ///
    /// # Errors
    /// The words that are accepted, in the text of the refusal.
    pub fn parse(value: &str) -> Result<Option<Request>, String> {
        if value.is_empty() {
            return Ok(Some(Request::Auto));
        }
        match Engine::parse(value) {
            Some(Engine::Software) => Ok(None),
            Some(engine) => Ok(Some(Request::Engine(engine))),
            None => {
                let names: Vec<&str> = Engine::ALL.iter().skip(1).map(|engine| engine.name()).collect();
                Err(format!(
                    "ffmpeg: #hardware={} is not an engine: use #hardware for the first that works, or one of {}",
                    crate::args::shown(value),
                    names.join(", ")
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_value_is_auto_a_name_is_an_engine_and_software_is_none() {
        assert_eq!(Request::parse(""), Ok(Some(Request::Auto)));
        assert_eq!(Request::parse("cuda"), Ok(Some(Request::Engine(Engine::Cuda))));
        assert_eq!(Request::parse("videotoolbox"), Ok(Some(Request::Engine(Engine::VideoToolbox))));
        assert_eq!(Request::parse("software"), Ok(None));
    }

    #[test]
    fn another_word_is_refused_with_the_list() {
        let why = Request::parse("nvenc").unwrap_err();
        assert!(why.contains("#hardware=nvenc") && why.contains("cuda") && why.contains("rkmpp"), "{why}");
        assert!(!why.contains("software,"), "{why}");
        // Spelled as go2rtc spells it: no case folding.
        assert!(Request::parse("CUDA").is_err());
    }
}
