//! oxrtc as an ONVIF device, wired (F18 OVC3, D199): the credential it guards
//! itself with, the identity it gives, the optional listener of its own
//! (`onvif.listen`), and the seam `oxrtc-api` mounts under `/onvif/`.
//!
//! `oxrtc-onvif-server` is the whole device and knows no socket; `oxrtc-api`
//! knows no protocol crate; this module is the one place that knows both.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use oxrtc_api::config::Config;
use oxrtc_api::{Auth, OnvifDevice, OnvifRequest, OnvifResponse};
use oxrtc_core::CancellationToken;
use oxrtc_onvif_server::{
    AuthConfig, Credential, DeviceService, Identity, Limits, Request, Settings, SystemClock, derived_serial,
};
use tokio::net::TcpListener;
use tokio_util::task::TaskTracker;

use crate::app::{StartError, VERSION};
use crate::listen;

/// The device behind the API's seam.
pub(crate) struct Device(DeviceService);

impl OnvifDevice for Device {
    fn handle(&self, request: OnvifRequest) -> OnvifResponse {
        let OnvifRequest { method, target, prefix, headers, body, context } = request;
        let answer = self.0.handle(&Request {
            method,
            target,
            prefix,
            headers,
            body: body.to_vec(),
            peer: context.peer.map(|p| p.ip()),
            local: context.local,
            secure: context.secure,
        });
        let mut headers = answer.headers;
        headers.push(("Content-Type".to_owned(), answer.content_type));
        OnvifResponse { status: answer.status, headers, body: answer.body.into() }
    }
}

/// A user name and password that are both set.
fn pair(user: &Option<String>, password: &Option<String>) -> Option<Credential> {
    match (user, password) {
        (Some(u), Some(p)) => Some(Credential { username: u.clone(), password: p.clone() }),
        _ => None,
    }
}

/// The device's own pair (`onvif.username`, `onvif.password`).
pub(crate) fn own_credential(config: &Config) -> Option<Credential> {
    pair(&config.onvif.username, &config.onvif.password)
}

/// The API's Basic pair, which guards the device when it has none of its own.
fn api_credential(config: &Config) -> Option<Credential> {
    pair(&config.api.username, &config.api.password)
}

/// What a reload moves of a served device (F22RL3): the credential it falls
/// back to is the API's, so a changed `api.username` or `api.password` has to
/// reach it, or the password an operator rotated would go on opening `/onvif/`.
/// A device with a pair of its own (`onvif.username`) keeps it: those keys
/// wait for a restart.
#[derive(Clone)]
pub(crate) struct Guard {
    device: Arc<Device>,
    own: Option<Credential>,
}

impl Guard {
    /// The guard of `device`, served from `started`.
    pub(crate) fn new(device: Arc<Device>, started: &Config) -> Self {
        Self { device, own: own_credential(started) }
    }

    /// The credential the device is to have under `config`, or why it can have
    /// none: a device that was guarded is never left open behind an API that
    /// still has a credential (the start refuses that too).
    pub(crate) fn credential(&self, config: &Config, api_open: bool) -> Result<Option<Credential>, String> {
        let credential = self.own.clone().or_else(|| api_credential(config));
        if credential.is_none() && !api_open {
            return Err("the ONVIF device at /onvif/ is served with the API's Basic pair and this file has none: \
set api.username and api.password, or onvif.username and onvif.password"
                .to_owned());
        }
        Ok(credential)
    }

    /// Guards the device with `credential` from its next request.
    pub(crate) fn apply(&self, credential: Option<Credential>) {
        self.device.0.authenticator().set_credential(credential);
    }
}

/// The host's name, as the system gives it without an operating system call
/// of our own: what a serial number is derived from.
fn host_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|t| t.trim().to_owned()))
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|t| t.trim().to_owned()))
        .unwrap_or_else(|| "oxrtc".to_owned())
}

/// What a start says of a guarded device: HTTP Basic on a listener another
/// machine reaches, and an `rtsp.*` pair that is not the device's (an ONVIF
/// client signs the stream's address with the credential it gave the device).
fn warnings(config: &Config, credential: &Credential) -> Vec<&'static str> {
    let mut out = Vec::new();
    let open_to_others = |key: &str, value: &str| listen::parse(key, value).is_ok_and(|a| !a.ip().is_loopback());
    if open_to_others("api.listen", &config.api.listen)
        || config.onvif.listen.as_deref().is_some_and(|l| open_to_others("onvif.listen", l))
    {
        out.push(
            "onvif: HTTP Basic is taken, and on plain HTTP its password is readable on the network: \
             have the clients use WS-Security or Digest, or keep the listener on a trusted network",
        );
    }
    if let Some(rtsp) = pair(&config.rtsp.username, &config.rtsp.password)
        && rtsp != *credential
    {
        out.push(
            "onvif: rtsp.username and rtsp.password are not the device's credential: an ONVIF client reuses \
             its own for the stream and the RTSP server refuses it",
        );
    }
    out
}

/// The device `config` asks for, or `None` when it serves none.
///
/// The credential is `onvif.username` and `onvif.password`, else the API's
/// Basic pair. With neither the device is open only when the API is
/// (`api.allow_unauthenticated`); otherwise `onvif.enabled: true` stops the
/// start and an unset key serves nothing, with a line that says why - never
/// an open device behind an API that has a credential.
pub(crate) fn build(
    config: &Config,
    auth: &Auth,
    config_path: Option<&Path>,
) -> Result<Option<Arc<Device>>, StartError> {
    let section = &config.onvif;
    if section.enabled == Some(false) {
        return Ok(None);
    }
    let credential = own_credential(config).or_else(|| api_credential(config));
    if credential.is_none() && *auth != Auth::Unauthenticated {
        if section.enabled == Some(true) {
            return Err(StartError::Config(
                "onvif.enabled: true needs a credential: set onvif.username and onvif.password (or api.username and api.password), \
                 or api.allow_unauthenticated"
                    .to_owned(),
            ));
        }
        tracing::warn!(
            "onvif: not served, the device has no credential of its own: set onvif.username and onvif.password (or api.username and api.password)"
        );
        return Ok(None);
    }
    if credential.is_none() {
        tracing::warn!("onvif: no credentials (api.allow_unauthenticated: true): every caller of /onvif/ is taken");
    }
    for warning in credential.iter().flat_map(|c| warnings(config, c)) {
        tracing::warn!("{warning}");
    }
    let seed = format!("{}\0{}", host_name(), config_path.map_or_else(String::new, |p| p.display().to_string()));
    let defaults = Identity::default();
    let name = section.name.clone().unwrap_or(defaults.name);
    let identity = Identity {
        manufacturer: section.manufacturer.clone().unwrap_or(defaults.manufacturer),
        model: section.model.clone().unwrap_or(defaults.model),
        firmware: VERSION.to_owned(),
        serial: section.serial.clone().unwrap_or_else(|| derived_serial(&seed)),
        hardware_id: defaults.hardware_id,
        name,
        location: section.location.clone(),
    };
    let settings = Settings {
        identity,
        auth: AuthConfig { credential, allow_password_text: section.allow_password_text, ..AuthConfig::default() },
        limits: Limits::DEFAULT,
        host: section.host.clone(),
        scopes: section.scopes.clone(),
    };
    Ok(Some(Arc::new(Device(DeviceService::new(settings, Arc::new(SystemClock))))))
}

/// Binds `onvif.listen` when the device is served and the key is set.
pub(crate) async fn bind(
    config: &Config,
    device: Option<&Arc<Device>>,
) -> Result<Option<(TcpListener, SocketAddr)>, StartError> {
    let (Some(_), Some(listen)) = (device, config.onvif.listen.as_deref()) else { return Ok(None) };
    let addr = listen::parse("onvif.listen", listen).map_err(StartError::Config)?;
    let listener =
        TcpListener::bind(addr).await.map_err(|source| StartError::Bind { what: "onvif.listen", addr, source })?;
    let bound = listener.local_addr().unwrap_or(addr);
    Ok(Some((listener, bound)))
}

/// Serves the device alone on `listener`.
pub(crate) fn serve(listener: TcpListener, device: Arc<Device>, cancel: CancellationToken, tasks: &TaskTracker) {
    tasks.spawn(async move {
        if let Err(error) = oxrtc_api::onvif::serve(listener, device, cancel).await {
            tracing::error!("onvif: server stopped: {error}");
        }
    });
}

#[cfg(test)]
#[path = "onvif_device_tests.rs"]
mod tests;
