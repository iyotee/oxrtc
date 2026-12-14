//! One request answered on one connection: TCP (and TLS, always verified,
//! for `https` — a vendor's cloud API is never taken on an unverified
//! certificate, unlike a camera's `#insecure`), HTTP/1.1 over `hyper`, the
//! response collected within the body cap.

use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use oxrtc_net::Tls;
use tokio::task::JoinHandle;
use url::Url;

use crate::error::RestError;

/// Largest response head (status line and headers) accepted.
pub const MAX_HEAD_BYTES: usize = 64 * 1024;

fn unreachable(why: impl std::fmt::Display) -> RestError {
    RestError::Unreachable(why.to_string())
}

/// Where a connection goes: scheme, host and port, the default of the scheme
/// filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Origin {
    pub tls: bool,
    pub host: String,
    pub port: u16,
}

impl Origin {
    pub(crate) fn of(url: &Url) -> Result<Self, RestError> {
        let tls = url.scheme() == "https";
        let host = match url.host() {
            Some(url::Host::Domain(name)) => name.to_owned(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return Err(RestError::Invalid("a URL without a host".into())),
        };
        let port = url.port_or_known_default().unwrap_or(if tls { 443 } else { 80 });
        Ok(Self { tls, host, port })
    }
}

/// The connection-driving task, aborted once dropped: kept alive only for as
/// long as the response's body is still being read from it.
struct ConnTask(JoinHandle<()>);

impl Drop for ConnTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Sends `request` and reads its answer whole, within `body_cap` bytes. A
/// fresh connection every time: a vendor's REST calls are occasional (a
/// login, a device list, a token refresh), not a camera's steady stream
/// `oxrtc-http-client` keeps one connection open for.
pub(crate) async fn once(
    origin: &Origin,
    tls: &Tls,
    connect_timeout: Duration,
    deadline: Duration,
    request: Request<Full<Bytes>>,
    body_cap: usize,
) -> Result<Response<Bytes>, RestError> {
    let tcp = oxrtc_net::connect(&origin.host, origin.port, connect_timeout).await.map_err(unreachable)?;
    let _ = tcp.set_nodelay(true);
    if origin.tls {
        let secured = tls.handshake(&origin.host, true, tcp, connect_timeout).await.map_err(unreachable)?;
        exchange(secured, request, deadline, body_cap).await
    } else {
        exchange(tcp, request, deadline, body_cap).await
    }
}

/// The request, the response head and the whole body, all inside `deadline`:
/// a server that answers its head at once and then drips its body (or never
/// ends it) is a timeout like any other silence, not a request that holds its
/// slot of the client's in-flight limit for ever.
async fn exchange<I>(
    io: I,
    request: Request<Full<Bytes>>,
    deadline: Duration,
    body_cap: usize,
) -> Result<Response<Bytes>, RestError>
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    tokio::time::timeout(deadline, async {
        let (response, _task) = send(io, request).await?;
        let (parts, body) = response.into_parts();
        let collected = Limited::new(body, body_cap)
            .collect()
            .await
            .map_err(|_| RestError::TooLarge { limit: body_cap })?
            .to_bytes();
        Ok(Response::from_parts(parts, collected))
    })
    .await
    .map_err(|_| RestError::Timeout(deadline.as_secs().max(1)))?
}

async fn send<I>(io: I, request: Request<Full<Bytes>>) -> Result<(Response<Incoming>, ConnTask), RestError>
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) =
        http1::Builder::new().max_buf_size(MAX_HEAD_BYTES).handshake(TokioIo::new(io)).await.map_err(unreachable)?;
    let task = ConnTask(tokio::spawn(async move {
        let _ = connection.await;
    }));
    sender.ready().await.map_err(unreachable)?;
    let response = sender.send_request(request).await.map_err(unreachable)?;
    Ok((response, task))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_scheme_host_and_port_with_the_scheme_s_default_filled_in() {
        let origin = |raw: &str| Origin::of(&Url::parse(raw).unwrap()).unwrap();
        assert_eq!(origin("https://api.example/x"), Origin { tls: true, host: "api.example".into(), port: 443 });
        assert_eq!(origin("http://api.example/x"), Origin { tls: false, host: "api.example".into(), port: 80 });
        assert_eq!(origin("https://api.example:8443/x").port, 8443);
    }
}
