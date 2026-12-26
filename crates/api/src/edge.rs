//! Where the API listens beyond a plain TCP port: HTTPS (`api.tls_listen`), a
//! Unix socket (`api.unix_listen`), and the trusted proxies in front of them
//! (`api.trusted_proxies`).

use std::io;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use oxrtc_core::{CancellationToken, Refusals};
use oxrtc_net::{ServerTls, TrustedProxies};
use tokio::net::TcpListener;

use crate::listener::{Bounded, ServeLimits, run};
use crate::tls_io::Secured;

/// The protocol HTTPS offers in its handshake: the API speaks HTTP/1.1 only.
pub const ALPN: &[&str] = &["http/1.1"];

/// What a listener is bound to.
#[derive(Debug)]
pub enum Binding {
    /// A TCP port.
    Tcp(TcpListener),
    /// A Unix socket (not on Windows).
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
}

/// What a listener serves besides HTTP.
#[derive(Debug, Clone, Default)]
pub struct Edge {
    /// The certificate to serve (a `Binding::Tcp` is then HTTPS). Load it with
    /// [`ServerTls::load`] and [`ALPN`].
    pub tls: Option<ServerTls>,
    /// The proxies in front of the listener: their connections are counted in
    /// the total alone (what every client behind one shares), the clients by
    /// the routes' own per-address bounds ([`crate::ApiState::with_trusted_proxies`]).
    pub trusted_proxies: TrustedProxies,
}

/// Serves `router` on `binding` as [`crate::serve_with_limits`] does, with
/// the TLS and the proxies of `edge`.
pub async fn serve_on(
    binding: Binding,
    router: Router,
    cancel: CancellationToken,
    limits: ServeLimits,
    edge: Edge,
) -> io::Result<()> {
    let Edge { tls, trusted_proxies } = edge;
    match (binding, tls) {
        (Binding::Tcp(listener), None) => {
            run(Bounded::new(listener, limits, trusted_proxies, cancel.clone()), router, cancel, limits).await
        }
        (Binding::Tcp(listener), Some(tls)) => {
            let secured = Secured {
                inner: Bounded::new(listener, limits, trusted_proxies, cancel.clone()),
                acceptor: tls.acceptor(),
                handshake: limits.handshake_timeout,
                failures: Arc::new(Refusals::new()),
            };
            run(secured, router, cancel, limits).await
        }
        #[cfg(unix)]
        (Binding::Unix(listener), None) => {
            run(Bounded::new(listener, limits, trusted_proxies, cancel.clone()), router, cancel, limits).await
        }
        #[cfg(unix)]
        (Binding::Unix(_), Some(_)) => {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "TLS is not served on a Unix socket"))
        }
    }
}

/// Binds the Unix socket at `path`. A socket left by a server that did not
/// stop cleanly is replaced; anything else at the path (a file, a directory)
/// is never removed. The socket is removed when the guard is dropped.
#[cfg(unix)]
pub fn bind_unix(path: &Path) -> io::Result<(tokio::net::UnixListener, UnixGuard)> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path)?,
        Ok(_) => {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "something that is not a socket is at that path"));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    Ok((listener, UnixGuard(path.to_owned())))
}

/// Removes a Unix socket's file when the server that bound it stops.
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixGuard(PathBuf);

#[cfg(unix)]
impl Drop for UnixGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
