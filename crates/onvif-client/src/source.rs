//! The `onvif://` and `onvifs://` source factory (`OVB2`) and the two seams
//! it is built on.
//!
//! This crate knows ONVIF and no media protocol, and the protocol crates
//! know no ONVIF: the binary joins them. What the camera is asked is behind
//! a [`Resolver`] (the session of `OVB1` and the typed messages of `OVA3`
//! implement it); what the answer is played with is behind a [`Delegate`],
//! which the binary implements over the RTSP and HTTP factories, so that the
//! media path, the depacketizers, the supervision and the backoff are the
//! ones those sources already have.

use std::sync::Arc;

use oxrtc_core::{
    BoxFuture, CancellationToken, FactoryCtx, SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError,
};

use crate::driver::OnvifDriver;
use crate::spec::OnvifTarget;

/// Asks a camera for the address of a stream or of a still.
pub trait Resolver: Send + Sync + 'static {
    /// The address the camera answers for the profile `target` chooses:
    /// `GetStreamUri`, or `GetSnapshotUri` when `target.snapshot`. The text is
    /// the camera's, unchecked: [`crate::uri::finish`] decides what becomes of it.
    ///
    /// A failure is the run's error: [`SourceError::Auth`] for a refused
    /// credential, [`SourceError::Unreachable`] for a camera that does not
    /// answer, [`SourceError::Declined`] for a profile it does not have. It
    /// never carries the credential. Must stop when `cancel` fires.
    fn resolve<'a>(
        &'a self,
        target: &'a OnvifTarget,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, Result<String, SourceError>>;
}

/// Builds the driver of the source an `onvif://` source resolves to.
pub trait Delegate: Send + Sync + 'static {
    /// The driver for `spec` (an `rtsp://`, `rtsps://`, `http://` or `https://`
    /// source with the credential in it), as the registry would build it.
    ///
    /// # Errors
    /// The refusal of the factory that owns the scheme.
    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError>;
}

/// The factory of the `onvif` and `onvifs` schemes.
pub struct OnvifFactory {
    resolver: Arc<dyn Resolver>,
    delegate: Arc<dyn Delegate>,
}

impl OnvifFactory {
    /// A factory that asks `resolver` and plays what `delegate` builds.
    #[must_use]
    pub fn new(resolver: Arc<dyn Resolver>, delegate: Arc<dyn Delegate>) -> Self {
        Self { resolver, delegate }
    }
}

impl SourceFactory for OnvifFactory {
    fn schemes(&self) -> &[&'static str] {
        &["onvif", "onvifs"]
    }

    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let target = OnvifTarget::parse(spec)?;
        Ok(Arc::new(OnvifDriver::new(target, ctx.clone(), self.resolver.clone(), self.delegate.clone())))
    }
}
