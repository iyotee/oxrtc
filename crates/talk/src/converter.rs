//! The adapter the binary installs in the hub ([`oxrtc_core::Hub::set_talk_adapter`]):
//! it tells the core which inputs can be turned into which speaker formats
//! and builds one [`Feeder`] per line, wrapped as the core's converter.

use oxrtc_core::BoxFuture;
use oxrtc_core::talk::{ConverterStats, TalkAdapter, TalkConverter, TalkError, TalkFormat, TalkFrame};
use tokio::time::Instant;

use crate::codec::{input_spec, output_spec};
use crate::feeder::{Feeder, FeederStats, Settings};

/// Turns any sound this crate reads into any speaker format it writes.
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioAdapter {
    settings: Settings,
}

impl AudioAdapter {
    /// An adapter whose lines run with `settings`.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self { settings }
    }
}

impl TalkAdapter for AudioAdapter {
    fn accepts(&self, input: &TalkFormat, speaker: &TalkFormat) -> bool {
        // Building the chain is the test that settles it: both formats are
        // known, the rates resample, libopus takes what it is given.
        input_spec(input).is_some()
            && output_spec(speaker).is_some()
            && Feeder::new(input, speaker, &self.settings).is_ok()
    }

    fn converter(&self, input: &TalkFormat, speaker: &TalkFormat) -> Result<Box<dyn TalkConverter>, TalkError> {
        Ok(Box::new(LineConverter { feeder: Feeder::new(input, speaker, &self.settings)? }))
    }
}

/// One line's converter.
pub struct LineConverter {
    feeder: Feeder,
}

impl LineConverter {
    /// What the chain has counted, beyond what the core's listing shows.
    #[must_use]
    pub fn feeder_stats(&self) -> FeederStats {
        self.feeder.stats()
    }
}

impl TalkConverter for LineConverter {
    fn push(&mut self, frame: TalkFrame, now: Instant) -> Result<(), TalkError> {
        self.feeder.push(frame, now)
    }

    fn next(&mut self) -> BoxFuture<'_, Result<TalkFrame, TalkError>> {
        Box::pin(async move {
            loop {
                let now = Instant::now();
                if let Some(frame) = self.feeder.pop(now)? {
                    return Ok(frame);
                }
                match self.feeder.wake_at(now) {
                    Some(at) if at > now => tokio::time::sleep_until(at).await,
                    Some(_) => tokio::task::yield_now().await,
                    None => std::future::pending::<()>().await,
                }
            }
        })
    }

    fn stats(&self) -> ConverterStats {
        self.feeder.converter_stats()
    }
}
