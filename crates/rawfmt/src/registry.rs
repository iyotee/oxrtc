//! Which reader a format has: a table the formats of this crate are put in and
//! the lanes of the other protocols add to (FLV from the RTMP lane, the pipes
//! of FFmpeg and exec from theirs).

use std::collections::HashMap;
use std::sync::Arc;

use crate::format::Format;
use crate::reader::{RawError, RawReader, ReaderOptions};

/// Builds a reader of a format. The format carries its parameters (a
/// transport stream's stride, a raw PCM's rate).
pub type Factory = Arc<dyn Fn(&Format, &ReaderOptions) -> Result<Box<dyn RawReader>, RawError> + Send + Sync>;

/// The said reason a format has no reader, from this one place: the pump's
/// refusal, the API's, the docs' tests.
pub fn unsupported_text(format: &Format) -> String {
    format!("{} is not supported by this build", format.name())
}

/// Readers by format family ([`Format::family`]).
#[derive(Clone, Default)]
pub struct Registry {
    by_family: HashMap<&'static str, Factory>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<_> = self.by_family.keys().collect();
        names.sort_unstable();
        f.debug_struct("Registry").field("families", &names).finish()
    }
}

impl Registry {
    /// A registry with no reader at all.
    pub fn empty() -> Self {
        Self::default()
    }

    /// A registry with the readers this crate has: the formats of RAWF2 to
    /// RAWF7 are registered here as they land. FLV and the rest are left to
    /// the crates that read them (`register`, from the binary).
    pub fn builtin() -> Self {
        let mut registry = Self::empty();
        registry.register(Format::H264.family(), crate::bitstream::factory());
        registry.register(Format::H265.family(), crate::bitstream::factory());
        registry.register(Format::Adts.family(), crate::adts::factory());
        registry.register(Format::Wav.family(), crate::wav_source::factory());
        registry.register("pcm", crate::pcm::factory());
        registry.register(Format::Mjpeg.family(), crate::mjpeg::factory());
        registry.register(Format::MultipartJpeg.family(), crate::mjpeg::factory());
        registry
    }

    /// Registers the reader of a format family (`Format::family`), replacing
    /// the one it had.
    pub fn register(&mut self, family: &'static str, factory: Factory) -> Option<Factory> {
        self.by_family.insert(family, factory)
    }

    /// Whether the format has a reader.
    pub fn has(&self, format: &Format) -> bool {
        self.by_family.contains_key(format.family())
    }

    /// The families that have a reader, sorted.
    pub fn families(&self) -> Vec<&'static str> {
        let mut families: Vec<_> = self.by_family.keys().copied().collect();
        families.sort_unstable();
        families
    }

    /// A reader of the format, or why there is none.
    pub fn build(&self, format: &Format, options: &ReaderOptions) -> Result<Box<dyn RawReader>, RawError> {
        match self.by_family.get(format.family()) {
            Some(factory) => factory(format, options),
            None => Err(RawError::Unsupported(unsupported_text(format))),
        }
    }
}
