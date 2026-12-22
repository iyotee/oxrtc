//! The `hass` scheme: a factory that builds a driver with no I/O, and a driver
//! whose run connects (through the shared [`Pool`]), logs in, resolves the
//! camera and asks for its capabilities. Fetching a picture is the stream
//! modes' work (HASAPI3 WebRTC, HASAPI4 the legacy protocol, HASAPI5 HLS,
//! MJPEG and snapshots): until they land, a run that got this far ends with
//! the reason `no stream mode yet`, which is an `Unsupported` (retrying does
//! not help).

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, FactoryCtx, ProducerSink, SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError,
};
use tokio_util::sync::CancellationToken;

use crate::api::{Capabilities, HassApi};
use crate::error::HassError;
use crate::pool::Pool;
use crate::settings::Supervisor;
use crate::spec::{HassSpec, Mode, Target, is_camera_entity};
use crate::token::TokenSource;
use crate::ws::{supervisor_websocket_url, websocket_url};
use oxrtc_net::ws::WsUrl;

/// What a spec resolved to, before any I/O.
#[derive(Clone)]
struct Plan {
    spec: HassSpec,
    ws_url: String,
    token: TokenSource,
    verify: bool,
}

/// The factory of the `hass` scheme.
pub struct HassFactory {
    pool: Arc<Pool>,
}

impl HassFactory {
    /// A factory whose sources share `pool`'s connections.
    pub fn new(pool: Arc<Pool>) -> Self {
        Self { pool }
    }

    fn plan(&self, source: &SourceSpec) -> Result<Plan, SpecError> {
        let spec = HassSpec::parse(source)?;
        let settings = self.pool.settings();
        let verify = settings.verify && !spec.insecure;
        let invalid = |why: &str| SpecError::Invalid(why.to_owned());
        let (ws_url, token) = match &spec.target {
            Target::Named(_) => match (&settings.supervisor, &settings.instance) {
                (Some(proxy), _) if settings.supervisor_first => (supervisor_ws(proxy)?, proxy.token.clone()),
                (_, Some(instance)) => (instance_ws(&instance.url)?, instance.token.clone()),
                _ => {
                    return Err(invalid(
                        "hass:<camera> needs hass.url and hass.token (or hass.token_file) in the configuration, or hass.supervisor, or the hass://host?entity_id=...&token=... spelling",
                    ));
                }
            },
            Target::Remote { host, port, token, .. } => {
                let scheme = if spec.tls { "https" } else { "http" };
                let shown = if host.contains(':') { format!("[{host}]") } else { host.clone() };
                let ws_url = instance_ws(&format!("{scheme}://{shown}:{port}"))?;
                // The configured token goes to the configured host and nowhere else: a spec
                // aimed anywhere else brings its own, so an API caller cannot make this
                // server hand a stored token to a host of his choice.
                let token = match (token, &settings.instance) {
                    (Some(own), _) => TokenSource::from(own.clone()),
                    (None, Some(instance)) if same_host(&instance.url, host, *port, spec.tls) => instance.token.clone(),
                    (None, _) => return Err(invalid("no token for this host: add &token=<long-lived access token>")),
                };
                (ws_url, token)
            }
            Target::Supervisor { .. } => {
                let proxy = settings.supervisor.as_ref().ok_or_else(|| {
                    invalid("hass://supervisor needs the Supervisor's token: SUPERVISOR_TOKEN is not set (this is the Home Assistant add-on's address)")
                })?;
                (supervisor_ws(proxy)?, proxy.token.clone())
            }
        };
        Ok(Plan { spec, ws_url, token, verify })
    }
}

fn instance_ws(base: &str) -> Result<String, SpecError> {
    websocket_url(base).map_err(|e| SpecError::Invalid(e.to_string()))
}

fn supervisor_ws(proxy: &Supervisor) -> Result<String, SpecError> {
    supervisor_websocket_url(&proxy.url).map_err(|e| SpecError::Invalid(e.to_string()))
}

/// Whether `host:port` (with TLS or not) is the instance `url` names. A spec
/// that asks for no TLS where the instance is `https` is another door to the
/// same host, but one that would carry the token in clear: it is not the same.
fn same_host(url: &str, host: &str, port: u16, tls: bool) -> bool {
    let Ok(parsed) = websocket_url(url).and_then(|u| WsUrl::parse(&u).map_err(HassError::from)) else {
        return false;
    };
    parsed.host.eq_ignore_ascii_case(host) && parsed.port == port && (tls || !parsed.tls)
}

impl SourceFactory for HassFactory {
    fn schemes(&self) -> &[&'static str] {
        &["hass"]
    }

    fn build(&self, source: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(HassDriver { plan: self.plan(source)?, pool: self.pool.clone() }))
    }
}

/// One `hass:` source.
pub struct HassDriver {
    plan: Plan,
    pool: Arc<Pool>,
}

impl HassDriver {
    /// The entity the source names, by its id or by its friendly name.
    async fn entity(&self, api: &HassApi) -> Result<String, HassError> {
        let name = match &self.plan.spec.target {
            Target::Remote { entity_id, .. } | Target::Supervisor { entity_id } => return Ok(entity_id.clone()),
            Target::Named(name) if is_camera_entity(name) => return Ok(name.clone()),
            Target::Named(name) => name,
        };
        let cameras = api.cameras().await?;
        let mut hits = cameras.iter().filter(|c| c.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)));
        match (hits.next(), hits.next()) {
            (Some(one), None) => Ok(one.entity_id.clone()),
            (Some(_), Some(_)) => {
                Err(HassError::Unsupported("several cameras have this name: use hass:camera.<id>".to_owned()))
            }
            (None, _) => Err(HassError::NotFound("no camera of this name on the instance".to_owned())),
        }
    }

    async fn work(&self) -> Result<Capabilities, HassError> {
        let lease = self.pool.lease(&self.plan.ws_url, &self.plan.token, self.plan.verify).await?;
        let api = lease.api();
        let entity = self.entity(&api).await?;
        let capabilities = api.capabilities(&entity).await?;
        tracing::info!(
            webrtc = capabilities.webrtc(),
            hls = capabilities.hls(),
            "hass: the camera answered its capabilities"
        );
        Ok(capabilities)
    }
}

impl SourceDriver for HassDriver {
    fn stall_timeout(&self) -> Option<Duration> {
        self.plan.spec.timeout
    }

    fn run(
        self: Arc<Self>,
        _sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let outcome = tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                outcome = self.work() => outcome,
            };
            outcome.map_err(SourceError::from)?;
            let mode = match self.plan.spec.mode {
                Mode::Auto => "auto",
                Mode::Webrtc => "webrtc",
                Mode::Hls => "hls",
                Mode::Mjpeg => "mjpeg",
                Mode::Snapshot => "snapshot",
            };
            Err(SourceError::Unsupported(format!(
                "hass: no stream mode yet (#mode={mode}); the stream modes come with HASAPI3 to 5"
            )))
        })
    }
}

#[cfg(test)]
#[path = "driver_tests.rs"]
mod tests;
