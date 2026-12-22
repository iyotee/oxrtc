//! RTSP over TLS: the connection retina is handed for an `rtsps://` source.
//!
//! retina reads from a TCP socket of its own and has no TLS. The copy of it in
//! `third_party/retina` (D20) takes a [`Connector`] instead: this one connects
//! (every address of the camera's name in turn), runs the TLS handshake, and
//! hands retina the secured stream. retina uses it for the session's
//! connection and, should the session need one, for the fresh connections of
//! its background TEARDOWN, so no plain socket is ever opened to a camera
//! that was named `rtsps`.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use oxrtc_core::Fingerprint;
use oxrtc_net::{Tls, TlsStream};
use retina::client::{ConnectedStream, Connector};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use url::{Host, Url};

/// The share of a source's stall timeout the connection (TCP and TLS together)
/// may take: the rest is left to the session's own bound, so that a camera
/// that stops answering in the middle of the handshake is reported as that,
/// with its reason, and not as a DESCRIBE with no answer.
const CONNECT_SHARE_PERCENT: u32 = 80;

/// Connects to one camera over TLS.
pub(crate) struct TlsConnector {
    tls: Arc<Tls>,
    /// Whether the camera's certificate is checked (`#verify`, D20).
    verify: bool,
    /// The one certificate the camera may present (`#fingerprint`, D67).
    pin: Option<Fingerprint>,
    /// Bound on connecting and handshaking.
    budget: Duration,
    /// The port a URL that names none dials: `rtsps`'s 322 (D20), `rtspx`'s 554.
    default_port: u16,
}

impl TlsConnector {
    pub(crate) fn new(
        tls: Arc<Tls>,
        verify: bool,
        pin: Option<Fingerprint>,
        stall_timeout: Duration,
        default_port: u16,
    ) -> Self {
        Self { tls, verify, pin, budget: stall_timeout * CONNECT_SHARE_PERCENT / 100, default_port }
    }

    async fn open(&self, url: &Url) -> Result<ConnectedStream, String> {
        let host = host_of(url)?;
        self.dial(&host, port_of(url, self.default_port)).await
    }

    /// Connects to `host:port` (every address of the name in turn) and runs the
    /// TLS handshake: the secured connection, within this connector's budget.
    /// A tunnel of `rtsps+ws` or `rtsps+http` is carried by one of these.
    pub(crate) async fn dial(&self, host: &str, port: u16) -> Result<ConnectedStream, String> {
        let started = Instant::now();
        let tcp = oxrtc_net::connect(host, port, self.budget).await?;
        // RTSP is small requests and answers: do not wait to merge them.
        let _ = tcp.set_nodelay(true);
        let (local_addr, peer_addr) =
            tcp.local_addr().and_then(|l| tcp.peer_addr().map(|p| (l, p))).map_err(|e| e.to_string())?;
        let left = self.budget.saturating_sub(started.elapsed());
        let secured = match &self.pin {
            Some(pin) => self.tls.handshake_pinned(host, *pin.as_bytes(), tcp, left).await?,
            None => self.tls.handshake(host, self.verify, tcp, left).await?,
        };
        Ok(ConnectedStream { stream: Box::new(Secured(secured)), local_addr, peer_addr })
    }
}

/// The host a URL names, as a name or an address without brackets.
pub(crate) fn host_of(url: &Url) -> Result<String, String> {
    Ok(match url.host().ok_or("the URL has no host")? {
        Host::Domain(name) => name.to_owned(),
        Host::Ipv4(addr) => addr.to_string(),
        Host::Ipv6(addr) => addr.to_string(),
    })
}

impl Connector for TlsConnector {
    fn connect<'a>(&'a self, url: &'a Url) -> Pin<Box<dyn Future<Output = io::Result<ConnectedStream>> + Send + 'a>> {
        // The reason is a sentence for the operator and carries no URL.
        Box::pin(async move { self.open(url).await.map_err(io::Error::other) })
    }
}

/// The TLS stream, with one thing said in words: a camera that closes the
/// connection without TLS's goodbye (a reboot, a crash, nearly every camera)
/// reads in `sources[].error` as rustls words it, a sentence ending in the link
/// of a documentation page.
struct Secured(TlsStream<TcpStream>);

/// What an operator reads when the camera drops the connection.
const CLOSED_WITHOUT_GOODBYE: &str = "the camera closed the TLS connection without ending it (no close_notify)";

impl AsyncRead for Secured {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.0).poll_read(cx, buf) {
            Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
                Poll::Ready(Err(io::Error::new(io::ErrorKind::UnexpectedEof, CLOSED_WITHOUT_GOODBYE)))
            }
            other => other,
        }
    }
}

impl AsyncWrite for Secured {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// The port the URL names, else the scheme's own.
fn port_of(url: &Url, default: u16) -> u16 {
    url.port().unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tls_url_with_no_port_is_on_its_schemes_own() {
        use crate::target::{DEFAULT_RTSP_PORT, DEFAULT_RTSPS_PORT};
        let port = |raw: &str, default| port_of(&Url::parse(raw).unwrap(), default);
        assert_eq!(port("rtsps://cam/live", DEFAULT_RTSPS_PORT), 322);
        assert_eq!(port("rtsps://cam:8322/live", DEFAULT_RTSPS_PORT), 8322);
        assert_eq!(port("rtsps://[::1]/live", DEFAULT_RTSPS_PORT), 322);
        // rtspx, which go2rtc dials on 554.
        assert_eq!(port("rtsps://cam/live", DEFAULT_RTSP_PORT), 554);
        assert_eq!(port("rtsps://cam:8322/live", DEFAULT_RTSP_PORT), 8322);
    }
}
