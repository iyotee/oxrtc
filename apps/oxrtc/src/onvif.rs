//! The `onvif://` scheme's wiring (`F18`, `OVB2`): what an ONVIF camera's
//! stream address is played with.
//!
//! `oxrtc-onvif-client` asks the camera and knows no media protocol; this
//! module hands the address it resolves to the factory that owns its scheme,
//! the RTSP and the HTTP ones the registry already holds, so the media path,
//! the depacketizers, the supervision and the backoff of an ONVIF source are
//! those of `rtsp://` and `http://`, not a second copy.

use std::collections::HashMap;
use std::sync::Arc;

use oxrtc_core::{FactoryCtx, SourceDriver, SourceFactory, SourceSpec, SpecError};
use oxrtc_onvif_client::Delegate;

/// Builds the source a camera's address makes with the factory of its scheme.
pub struct FollowedFactories {
    by_scheme: HashMap<String, Arc<dyn SourceFactory>>,
}

impl FollowedFactories {
    /// The schemes of `factories`, each served by the factory that lists it.
    #[must_use]
    pub fn new(factories: impl IntoIterator<Item = Arc<dyn SourceFactory>>) -> Self {
        let mut by_scheme = HashMap::new();
        for factory in factories {
            for scheme in factory.schemes() {
                by_scheme.insert((*scheme).to_ascii_lowercase(), factory.clone());
            }
        }
        Self { by_scheme }
    }
}

impl Delegate for FollowedFactories {
    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let factory = self
            .by_scheme
            .get(spec.scheme())
            .ok_or_else(|| SpecError::Invalid(format!("no source reads {}:// addresses", spec.scheme())))?;
        factory.build(spec, ctx)
    }
}

#[cfg(test)]
#[path = "onvif_tests.rs"]
mod tests;
