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

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, FactoryCtx, SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError,
};

use crate::driver::OnvifDriver;
use crate::spec::OnvifTarget;

/// What a camera answered when asked where a stream or a still is.
///
/// The text is the camera's, unchecked: [`crate::uri::finish`] decides what
/// becomes of it. What the session knows besides it rides along: where the
/// device was reached (so that an answer naming an address the device's name
/// resolves to is not taken for another host) and how the camera says the
/// address behaves (`MediaUri` of the Media services).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Resolved {
    /// The address, as the camera wrote it.
    pub uri: String,
    /// The addresses the device was reached at, and those its name resolves to.
    pub device_addrs: Vec<IpAddr>,
    /// `InvalidAfterConnect`: the address works for one connection. Whatever
    /// `#resolve` says, it is asked for again at the next one.
    pub invalid_after_connect: bool,
    /// `Timeout` of the answer, `None` for `PT0S` (it lasts, as cameras write
    /// it) or a duration that is not one ([`crate::quirks::lifetime`]).
    pub valid_for: Option<Duration>,
    /// The chosen profile has an audio output (Profile T): the source it
    /// makes asks for the camera's back channel unless the user wrote
    /// `#backchannel` themselves.
    pub backchannel: bool,
}

impl Resolved {
    /// An answer that is only an address.
    #[must_use]
    pub fn new(uri: impl Into<String>) -> Self {
        Self { uri: uri.into(), ..Self::default() }
    }
}

/// Asks a camera for the address of a stream or of a still.
pub trait Resolver: Send + Sync + 'static {
    /// The address the camera answers for the profile `target` chooses:
    /// `GetStreamUri`, or `GetSnapshotUri` when `target.snapshot`, for the
    /// profile [`crate::choose`] picks.
    ///
    /// A failure is the run's error: [`SourceError::Auth`] for a refused
    /// credential, [`SourceError::Unreachable`] for a camera that does not
    /// answer, [`SourceError::Declined`] for a profile it does not have. It
    /// never carries the credential. Must stop when `cancel` fires.
    fn resolve<'a>(
        &'a self,
        target: &'a OnvifTarget,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, Result<Resolved, SourceError>>;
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
        if target.all_profiles {
            // Building must not do I/O, and the profiles are the camera's to list:
            // the source is expanded when the stream is added ([`crate::choose::expand`]).
            return Err(SpecError::Invalid(
                "#profiles=all stands for one source per profile of the camera: it is expanded when the stream is added, and until then each profile is a source of its own with #token=".into(),
            ));
        }
        Ok(Arc::new(OnvifDriver::new(target, ctx.clone(), self.resolver.clone(), self.delegate.clone())))
    }
}
