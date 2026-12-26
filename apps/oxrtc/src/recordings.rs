//! The playback listeners (`playback.listen`, `playback.tls_listen`, F19):
//! MediaMTX's `/list` and `/get`, bound with the other listeners before
//! anything is served, then served as the API is.

use std::net::SocketAddr;

use oxrtc_api::config::{Config, PlaybackSection};
use oxrtc_api::{ApiState, Binding, Edge, ServeLimits};
use oxrtc_core::CancellationToken;
use oxrtc_net::ServerTls;
use tokio::net::TcpListener;
use tokio_util::task::TaskTracker;

use crate::app::StartError;
use crate::listen;

/// The playback listeners, bound.
#[derive(Debug, Default)]
pub(crate) struct Bound {
    plain: Option<TcpListener>,
    secure: Option<(TcpListener, ServerTls)>,
}

/// `playback.tls_listen`'s address and certificate, when it is set.
type SecureAddress = (SocketAddr, ServerTls);

/// The addresses of `playback:` and its certificate, checked: what a start
/// and `--check` read before anything is bound.
pub(crate) fn addresses(config: &Config) -> Result<(Option<SocketAddr>, Option<SecureAddress>), String> {
    PlaybackSection::check(config).map_err(|e| e.to_string())?;
    let section = &config.playback;
    let plain = section.listen.as_deref().map(|value| listen::parse("playback.listen", value)).transpose()?;
    let tls = section.tls.server("playback", oxrtc_api::ALPN).map_err(|e| e.to_string())?;
    let secure = match (tls, &section.tls.listen) {
        (Some(tls), Some(value)) => Some((listen::parse("playback.tls_listen", value)?, tls)),
        _ => None,
    };
    Ok((plain, secure))
}

/// Binds what [`addresses`] reads.
pub(crate) async fn bind(config: &Config) -> Result<Bound, StartError> {
    let (plain, secure) = addresses(config).map_err(StartError::Config)?;
    let mut bound = Bound::default();
    if let Some(addr) = plain {
        let failed = |source| StartError::Bind { what: "playback.listen", addr, source };
        bound.plain = Some(TcpListener::bind(addr).await.map_err(failed)?);
    }
    if let Some((addr, tls)) = secure {
        let failed = |source| StartError::Bind { what: "playback.tls_listen", addr, source };
        bound.secure = Some((TcpListener::bind(addr).await.map_err(failed)?, tls));
    }
    Ok(bound)
}

impl Bound {
    /// The plain listener's address, then the TLS one's.
    pub(crate) fn local(&self) -> (Option<SocketAddr>, Option<SocketAddr>) {
        let plain = self.plain.as_ref().and_then(|l| l.local_addr().ok());
        let secure = self.secure.as_ref().and_then(|(l, _)| l.local_addr().ok());
        (plain, secure)
    }

    /// Serves the recordings of `api` until `cancel` fires, under the same
    /// bounds of connections as the API's listeners.
    pub(crate) fn serve(
        self,
        api: &ApiState,
        config: &Config,
        limits: ServeLimits,
        cancel: &CancellationToken,
        tasks: &TaskTracker,
    ) {
        let section = &config.playback;
        let router = oxrtc_api::playback_router(api.clone(), section.origin.clone(), section.trusted_proxies.clone());
        let plain = self.plain.map(|listener| (listener, None));
        let secure = self.secure.map(|(listener, tls)| (listener, Some(tls)));
        for (listener, tls) in plain.into_iter().chain(secure) {
            let what = if tls.is_some() { "playback (https)" } else { "playback" };
            tracing::info!(addr = ?listener.local_addr().ok(), "{what}: listen");
            let edge = Edge { tls, trusted_proxies: section.trusted_proxies.clone() };
            let (router, token) = (router.clone(), cancel.child_token());
            tasks.spawn(async move {
                if let Err(error) = oxrtc_api::serve_on(Binding::Tcp(listener), router, token, limits, edge).await {
                    tracing::error!("{what}: server stopped: {error}");
                }
            });
        }
    }
}
