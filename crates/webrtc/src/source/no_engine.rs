//! The connector of a build that has no WebRTC client engine yet: every
//! session is refused as `unsupported`, with the reason, so a `webrtc:` source
//! is accepted (its address and options are checked) and fails when it runs,
//! saying what is missing, instead of being unknown. Replaced by the engine
//! of `crates/webrtc/src/client` (F29 WP1b) where the binary wires it.

use oxrtc_core::{CancellationToken, PeerConfig, PeerConnector, PeerError, PeerSession, ProducerSink};

/// A [`PeerConnector`] that opens nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoEngine;

impl PeerConnector for NoEngine {
    fn open(
        &self,
        _config: PeerConfig,
        _sink: ProducerSink,
        _cancel: CancellationToken,
    ) -> Result<Box<dyn PeerSession>, PeerError> {
        Err(PeerError::Unsupported(
            "this build has no WebRTC client engine yet (F29 WP1b): a webrtc:, whep:// or wheps:// source cannot connect"
                .to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_session_is_refused_as_unsupported_naming_the_missing_engine() {
        let (sink, _hub, _held) = crate::source::testing::sink().await;
        let Err(error) = NoEngine.open(PeerConfig::default(), sink, CancellationToken::new()) else { panic!("opened") };
        let PeerError::Unsupported(message) = error else { panic!("{error:?}") };
        assert!(message.contains("WP1b"), "{message}");
        assert!(!error_is_retryable(&PeerError::Unsupported(message)), "retrying will not help");
    }

    fn error_is_retryable(error: &PeerError) -> bool {
        error.clone().into_source_error().is_retryable()
    }
}
