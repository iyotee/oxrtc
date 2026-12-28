//! The `hass` scheme: a factory that builds a driver with no I/O, and a driver
//! whose run connects (through the shared [`Pool`]), logs in, resolves the
//! camera and asks for its capabilities. Fetching a picture is the stream
//! modes' work (HASAPI3 WebRTC, HASAPI4 the legacy protocol, HASAPI5 HLS,
//! MJPEG and snapshots): until they land, a run that got this far ends with
//! the reason `no stream mode yet`, which is an `Unsupported` (retrying does
//! not help).
//!
//! A camera named in Home Assistant's own files (`hass.config`, [`crate::index`])
//! is served first from there, as a child source ([`FactoryCtx::child`]) built
//! at each run, so that an address changed in the files is the one the next
//! connection uses ([`crate::static_run`]); the live API takes what the files
//! cannot serve, unless the source says `#static` or `#live`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, FactoryCtx, ProducerSink, SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError,
};
use tokio_util::sync::CancellationToken;

use crate::api::HassApi;
use crate::error::HassError;
use crate::modes::webrtc::{self, Dial, Peers};
use crate::pool::Pool;
use crate::seam::StaticSources;
use crate::settings::Supervisor;
use crate::spec::{Force, HassSpec, Mode, Target, is_camera_entity};
use crate::static_run::{self, Decision};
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
    /// Why the live API cannot be reached (no `hass.url`...), when the source
    /// is served by the files alone: the three fields above are then unused.
    no_live: Option<String>,
}

/// The factory of the `hass` scheme.
pub struct HassFactory {
    pool: Arc<Pool>,
    files: Option<Arc<dyn StaticSources>>,
    peers: Option<Peers>,
}

impl HassFactory {
    /// A factory whose sources share `pool`'s connections.
    pub fn new(pool: Arc<Pool>) -> Self {
        Self { pool, files: None, peers: None }
    }

    /// The factory with Home Assistant's files behind it (`hass.config`): a
    /// name they hold is served from them.
    #[must_use]
    pub fn with_files(mut self, files: Arc<dyn StaticSources>) -> Self {
        self.files = Some(files);
        self
    }

    /// The WebRTC engine the `webrtc` mode runs on. Without it a source that
    /// would read over WebRTC is refused, naming the cause.
    #[must_use]
    pub fn with_peers(mut self, peers: Peers) -> Self {
        self.peers = Some(peers);
        self
    }

    /// The files this factory resolves names in, if `hass.config` is set.
    pub fn files(&self) -> Option<&Arc<dyn StaticSources>> {
        self.files.as_ref()
    }

    fn plan(&self, source: &SourceSpec) -> Result<Plan, SpecError> {
        let spec = HassSpec::parse(source)?;
        let named = matches!(spec.target, Target::Named(_));
        match (spec.force, named, self.files.is_some()) {
            (Some(Force::Static), false, _) => {
                return Err(SpecError::Invalid(
                    "#static takes a camera name or entity id from Home Assistant's files, not a hass:// address"
                        .to_owned(),
                ));
            }
            (Some(Force::Static), true, false) => {
                return Err(SpecError::Invalid(
                    "#static needs hass.config: Home Assistant's configuration directory".to_owned(),
                ));
            }
            _ => {}
        }
        if named && self.files.is_some() && spec.force != Some(Force::Live) {
            // The files may serve it: the live API is only wanted if they cannot.
            return Ok(self.live_plan(spec.clone()).unwrap_or_else(|why| Plan {
                spec,
                ws_url: String::new(),
                token: TokenSource::from(oxrtc_core::Secret::new("")),
                verify: false,
                no_live: Some(why.to_string()),
            }));
        }
        self.live_plan(spec)
    }

    fn live_plan(&self, spec: HassSpec) -> Result<Plan, SpecError> {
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
        Ok(Plan { spec, ws_url, token, verify, no_live: None })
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

    fn build(&self, source: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(HassDriver {
            plan: self.plan(source)?,
            source: source.clone(),
            pool: self.pool.clone(),
            files: self.files.clone(),
            peers: self.peers.clone(),
            ctx: ctx.clone(),
            current: Mutex::new(None),
        }))
    }
}

/// One `hass:` source.
pub struct HassDriver {
    plan: Plan,
    /// The source as written: the options the resolved address takes come from it.
    source: SourceSpec,
    pool: Arc<Pool>,
    files: Option<Arc<dyn StaticSources>>,
    peers: Option<Peers>,
    ctx: FactoryCtx,
    /// The child source being run, for what the stream says of its connection.
    current: Mutex<Option<Arc<dyn SourceDriver>>>,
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

    /// Who serves this run: the files, the live API, or nobody.
    async fn decide(&self) -> Decision {
        let (Some(files), Target::Named(name)) = (&self.files, &self.plan.spec.target) else { return Decision::Live };
        if self.plan.spec.force == Some(Force::Live) {
            return Decision::Live;
        }
        let live_ok = self.plan.no_live.is_none() && self.plan.spec.force != Some(Force::Static);
        static_run::decide(files, name, live_ok).await
    }

    /// Connects, finds the camera, asks what it can do and reads it in the mode
    /// the source asks for. `Ok` when the source was stopped.
    async fn live(&self, sink: ProducerSink, cancel: CancellationToken) -> Result<(), SourceError> {
        if let Some(why) = &self.plan.no_live {
            return Err(SourceError::Unsupported(why.clone()));
        }
        let lease = self.pool.lease(&self.plan.ws_url, &self.plan.token, self.plan.verify).await?;
        let api = lease.api();
        let entity = self.entity(&api).await?;
        let capabilities = api.capabilities(&entity).await?;
        tracing::info!(
            webrtc = capabilities.webrtc(),
            hls = capabilities.hls(),
            "hass: the camera answered its capabilities"
        );
        match (self.plan.spec.mode, capabilities.webrtc()) {
            (Mode::Auto | Mode::Webrtc, true) => {
                let peers = self.peers.clone().ok_or_else(|| {
                    SourceError::Unsupported("hass: this build has no WebRTC client to read a camera with".to_owned())
                })?;
                let _place = self.pool.session()?;
                let host = WsUrl::parse(&self.plan.ws_url).map(|u| u.host).unwrap_or_default();
                webrtc::run(Dial { api, entity, peers, host, sink, cancel }).await
            }
            (Mode::Webrtc, false) => Err(SourceError::Unsupported(format!(
                "hass: {entity} does not offer WebRTC through Home Assistant (it offers: {})",
                capabilities.names()
            ))),
            (mode, _) => Err(SourceError::Unsupported(format!(
                "hass: no stream mode yet for {entity} (#mode={}; it offers: {}); the HLS, MJPEG and snapshot modes come with HASAPI5",
                mode.name(),
                capabilities.names()
            ))),
        }
    }
}

impl SourceDriver for HassDriver {
    fn stall_timeout(&self) -> Option<Duration> {
        self.plan.spec.timeout
    }

    fn detail(&self) -> Option<oxrtc_core::SourceDetail> {
        let child = self.current.lock().ok()?.clone()?;
        child.detail()
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            match self.decide().await {
                Decision::Refused(error) => return Err(error),
                Decision::Static(found) => {
                    return static_run::run(&found, &self.source, &self.ctx, &self.current, sink, cancel).await;
                }
                Decision::Live => {}
            }
            tokio::select! {
                () = cancel.cancelled() => Ok(()),
                outcome = self.live(sink, cancel.clone()) => outcome,
            }
        })
    }
}

#[cfg(test)]
#[path = "driver_tests.rs"]
mod tests;
