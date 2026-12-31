//! A general HTTP client for one source that reads many URLs: the HLS
//! engine's. Playlists, keys, initialisation sections and segments come from
//! the same origin or from others, one request after another or several at
//! once, over pooled keep-alive connections.
//!
//! What [`crate::fetch::Fetcher`] (a webcam: one URL, one request at a time)
//! does not do, and this does: a pool per origin with caps per origin, per
//! source and for the process ([`crate::pool`]); `Range`, `If-None-Match` and
//! `If-Modified-Since` with `206`, `200` (a server that ignores `Range` is
//! sliced), `304` and `416` handled; three timeouts instead of one; a body
//! streamed under a byte cap ([`crate::reply`]); a cookie jar ([`crate::cookies`]).
//!
//! Credentials and the source's `#header=` values go to the origin of the
//! source's own URL and to no other, and a redirect is re-checked by the
//! caller's [`UrlCheck`] (the SSRF rule of HSEN2). Nothing a server sends is
//! put in an error but its status code.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::header::{
    ACCEPT, AUTHORIZATION, COOKIE, HOST, IF_MODIFIED_SINCE, IF_NONE_MATCH, LOCATION, RANGE, SET_COOKIE, USER_AGENT,
};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Response};
use http_auth::{PasswordClient, PasswordParams};
use http_body_util::Empty;
use hyper::body::Incoming;
use oxrtc_core::SourceError;
use oxrtc_core::spec::redact;
use tokio::time::Instant;
use url::{Position, Url};

use crate::Resolver;
use crate::cookies::{Jar, Site, now};
use crate::eof::CloseIsEof;
use crate::fetch::{Conn, Origin, challenge, unreachable};
use crate::policy::{Gate, Policy, Refusal};
use crate::pool::{Budget, Pool};
use crate::ranges::ByteRange;
use crate::reply::{Kind, Lease, Reply, drain};
use crate::target::Credentials;
use oxrtc_net::{Class, Tls, classify};

/// Most redirects followed for one request.
pub const MAX_REDIRECTS: u8 = crate::fetch::MAX_REDIRECTS;

/// Refuses a URL before it is requested: the source's own, then every
/// redirect's target. The SSRF policy of the HLS engine plugs in here.
pub type UrlCheck = Arc<dyn Fn(&Url) -> Result<(), SourceError> + Send + Sync>;

/// How one source's client is set up.
pub(crate) struct ClientConfig {
    /// The source's URL: its origin is the one the credentials and `headers` go to.
    pub home: Url,
    /// `User-Agent`.
    pub user_agent: HeaderValue,
    /// Trust for `https`.
    pub tls: Arc<Tls>,
    /// `#insecure`.
    pub insecure: bool,
    /// `#fingerprint`.
    pub pin: Option<[u8; 32]>,
    /// `#header=` values, sent to the home origin only.
    pub headers: Vec<(HeaderName, HeaderValue)>,
    /// The connection budget shared by every source.
    pub budget: Budget,
    /// Time to connect and to receive a response head.
    pub header_timeout: Duration,
    /// Longest silence between two chunks of a body.
    pub stall_timeout: Duration,
    /// Looks at every URL before it is requested.
    pub check: Option<UrlCheck>,
    /// Which addresses a connection may go to (D238).
    pub policy: Policy,
    /// How a name is looked up; `None` for the system's resolver.
    pub resolver: Option<Resolver>,
}

/// One request.
#[derive(Debug, Clone)]
pub struct Request {
    /// What is fetched: sets the byte cap and the default deadline.
    pub kind: Kind,
    /// A part of the resource.
    pub range: Option<ByteRange>,
    /// `If-None-Match`: the `ETag` of the copy held.
    pub if_none_match: Option<String>,
    /// `If-Modified-Since`: the `Last-Modified` of the copy held.
    pub if_modified_since: Option<String>,
    /// Sent to whatever origin the request goes to.
    pub headers: Vec<(HeaderName, HeaderValue)>,
    /// The whole request, head and body, must be over within this long.
    pub deadline: Option<Duration>,
    /// The class of the playlist that named this URL
    /// ([`Reply::peer_class`](crate::Reply::peer_class) of its reply): the URL
    /// may not be in a more private class (D238). `None` for the source's own
    /// URL, which is never refused, and for any other URL the class of the
    /// source's own origin.
    pub reference: Option<Class>,
}

impl Request {
    /// A plain `GET` of a resource of this kind.
    #[must_use]
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            range: None,
            if_none_match: None,
            if_modified_since: None,
            headers: Vec::new(),
            deadline: None,
            reference: None,
        }
    }
}

/// What the client has done, for the tests and the logs.
#[derive(Debug, Default)]
pub struct Stats {
    /// Connections opened.
    pub connects: AtomicU64,
    /// Requests sent on a connection that was already open.
    pub reuses: AtomicU64,
    /// Requests made (a redirect counts again).
    pub requests: AtomicU64,
    /// Connections refused by the address policy (D238).
    pub refused: AtomicU64,
}

struct Inner {
    cfg: ClientConfig,
    home: Origin,
    creds: Option<Credentials>,
    auth: Mutex<Option<PasswordClient>>,
    jar: Mutex<Jar>,
    pool: Arc<Pool>,
    stats: Stats,
    /// The class of the address the source's own origin answered from
    /// ([`UNKNOWN`] before the first answer).
    home_class: AtomicU8,
}

const UNKNOWN: u8 = u8::MAX;

fn class_code(class: Class) -> u8 {
    class as u8
}

fn class_of_code(code: u8) -> Option<Class> {
    [Class::Public, Class::Private, Class::LinkLocal, Class::Loopback].into_iter().find(|c| class_code(*c) == code)
}

/// One source's HTTP client. Cheap to clone: the clones share the pool, the
/// jar and the credentials.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("home", &self.inner.home).finish_non_exhaustive()
    }
}

impl Client {
    pub(crate) fn new(cfg: ClientConfig, creds: Option<Credentials>) -> Result<Self, SourceError> {
        let home = Origin::of(&cfg.home)?;
        let pool = Arc::new(Pool::new(cfg.budget.clone()));
        let inner = Inner {
            cfg,
            home,
            creds,
            auth: Mutex::new(None),
            jar: Mutex::new(Jar::default()),
            pool,
            stats: Stats::default(),
            home_class: AtomicU8::new(UNKNOWN),
        };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// What the client has done so far.
    #[must_use]
    pub fn stats(&self) -> &Stats {
        &self.inner.stats
    }

    /// The status text that goes with a failure, for the errors the driver
    /// maps: 401/407 are a refused credential, 404/410 a stream that is not
    /// there, 403/429/5xx a server that rations or fails, any other 4xx a
    /// refusal.
    fn status_error(status: u16) -> SourceError {
        let text = format!("HTTP status {status}");
        match status {
            401 | 407 => SourceError::Auth,
            404 | 410 => SourceError::Declined(text),
            403 | 429 | 500..=599 => SourceError::Busy(text),
            416 => SourceError::Declined("the range asked for is not in the resource (416)".into()),
            400..=499 => SourceError::Declined(text),
            _ => SourceError::Protocol(text),
        }
    }

    /// `GET`s `url`: its head, and the body for the caller to read.
    ///
    /// # Errors
    ///
    /// `Auth` for a refused credential, `Declined` for a 404, 410 or other
    /// 4xx, `Busy` for a 403, 429 or 5xx, `Unreachable` for a connection that
    /// fails or a timeout, `Protocol` for an answer that is not HTTP or a body
    /// over its cap.
    pub async fn get(&self, url: &Url, request: &Request) -> Result<Reply, SourceError> {
        let deadline = Instant::now() + request.deadline.unwrap_or_else(|| request.kind.default_deadline());
        match tokio::time::timeout_at(deadline, self.get_hops(url.clone(), request, deadline)).await {
            Ok(result) => result,
            Err(_) => Err(unreachable("the request took longer than its deadline")),
        }
    }

    async fn get_hops(&self, mut url: Url, request: &Request, deadline: Instant) -> Result<Reply, SourceError> {
        let (mut redirects, mut challenged) = (0u8, false);
        let mut gate: Option<Gate> = None;
        loop {
            if !matches!(url.scheme(), "http" | "https") {
                return Err(SourceError::Unsupported("a URL that is not HTTP".into()));
            }
            if let Some(check) = &self.inner.cfg.check {
                check(&url)?;
            }
            let origin = Origin::of(&url)?;
            // The first hop of the source's own URL is the operator's choice;
            // a redirect never reaches further in than the request that began it.
            let current = match gate {
                None => self.gate_of(request, &origin),
                Some(first) if first.exempt && redirects > 0 => {
                    let home = class_of_code(self.inner.home_class.load(Ordering::Relaxed));
                    self.inner.cfg.policy.gate(home.unwrap_or(Class::Public), false)
                }
                Some(first) => first,
            };
            gate = Some(current);
            let gate = current;
            let permits = self.inner.pool.acquire(&origin).await.map_err(unreachable)?;
            let (response, mut conn) = self.exchange(&url, &origin, request, &gate).await?;
            if origin == self.inner.home
                && let Some(class) = conn.as_ref().and_then(|c| c.peer).map(|p| classify(p.ip()))
            {
                self.inner.home_class.store(class_code(class), Ordering::Relaxed);
            }
            let status = response.status().as_u16();
            self.keep_cookies(&url, &origin, response.headers());
            let lease = |conn: Option<Conn>| Lease { conn, pool: self.inner.pool.clone(), _permits: permits };
            if matches!(status, 401 | 407) {
                let home = origin == self.inner.home;
                if home && !challenged && self.inner.creds.is_some() && self.take_challenge(&response).is_ok() {
                    challenged = true;
                    drain(response.into_body(), lease(conn.take())).await;
                    continue;
                }
                return Err(SourceError::Auth);
            }
            if (300..400).contains(&status) && status != 304 {
                let Some(next) =
                    response.headers().get(LOCATION).and_then(|v| v.to_str().ok()).and_then(|l| url.join(l).ok())
                else {
                    return Err(SourceError::Protocol("a redirect without a usable Location".into()));
                };
                redirects += 1;
                if redirects > MAX_REDIRECTS {
                    return Err(SourceError::Protocol(format!("more than {MAX_REDIRECTS} redirects")));
                }
                drain(response.into_body(), lease(conn.take())).await;
                url = next;
                // Credentials never ride in a redirect's URL.
                let _ = (url.set_username(""), url.set_password(None));
                continue;
            }
            if !matches!(status, 200 | 206 | 304) {
                drain(response.into_body(), lease(conn.take())).await;
                return Err(Self::status_error(status));
            }
            let reply = Reply::from_response(
                response,
                lease(conn.take()),
                (request.range, request.kind),
                (self.inner.cfg.stall_timeout, deadline),
            );
            return reply.map(|reply| reply.at(url));
        }
    }

    /// What a request that begins at `origin` may reach.
    fn gate_of(&self, request: &Request, origin: &Origin) -> Gate {
        let policy = &self.inner.cfg.policy;
        let home = *origin == self.inner.home;
        let known = class_of_code(self.inner.home_class.load(Ordering::Relaxed));
        match request.reference {
            Some(reference) => policy.gate(reference, false),
            // The source's own URL; before it has answered nothing is known.
            None if home => policy.gate(known.unwrap_or(Class::Loopback), true),
            None => policy.gate(known.unwrap_or(Class::Public), false),
        }
    }

    fn refuse(&self, why: Refusal) -> SourceError {
        self.inner.stats.refused.fetch_add(1, Ordering::Relaxed);
        why.error()
    }

    fn take_challenge(&self, response: &Response<Incoming>) -> Result<(), SourceError> {
        let client = challenge(response)?;
        *self.inner.auth.lock().map_err(|_| SourceError::Protocol("auth state".into()))? = Some(client);
        Ok(())
    }

    fn keep_cookies(&self, url: &Url, origin: &Origin, headers: &HeaderMap) {
        let Ok(mut jar) = self.inner.jar.lock() else { return };
        let site = Site { host: &origin.host, port: origin.port, tls: origin.tls, path: url.path() };
        for value in headers.get_all(SET_COOKIE) {
            if let Ok(value) = value.to_str() {
                jar.store(&site, value, now());
            }
        }
    }

    /// Sends the request on a connection (an idle one, else a new one) and
    /// returns the head. A kept-alive connection the server closed meanwhile
    /// is replaced once.
    async fn exchange(
        &self,
        url: &Url,
        origin: &Origin,
        request: &Request,
        gate: &Gate,
    ) -> Result<(Response<Incoming>, Option<Conn>), SourceError> {
        let timeout = self.inner.cfg.header_timeout;
        let mut stale_retried = false;
        loop {
            let (mut conn, reused) = match self.inner.pool.take(origin) {
                Some(conn) => (conn, true),
                None => (self.connect(origin, gate).await?, false),
            };
            // A connection kept for another playlist may be to an address
            // this one may not reach.
            if let Some(peer) = conn.peer
                && let Err(why) = self.inner.cfg.policy.permit(gate, peer)
            {
                self.inner.pool.put(conn);
                return Err(self.refuse(why));
            }
            let built = self.build(url, origin, request)?;
            self.inner.stats.requests.fetch_add(1, Ordering::Relaxed);
            let sent = tokio::time::timeout(timeout, async {
                conn.sender.ready().await?;
                conn.sender.send_request(built).await
            })
            .await
            .map_err(|_| unreachable(format!("no answer within {}s", timeout.as_secs().max(1))))?;
            match sent {
                Ok(response) => {
                    if reused {
                        self.inner.stats.reuses.fetch_add(1, Ordering::Relaxed);
                    }
                    return Ok((response, Some(conn)));
                }
                Err(_) if reused && !stale_retried => stale_retried = true,
                Err(error) => return Err(unreachable(error)),
            }
        }
    }

    /// Resolves the origin once, looks at every address it gave (D238) and
    /// connects to those the request may reach: the connection is to an
    /// address that was inspected, never to the name again.
    async fn connect(&self, origin: &Origin, gate: &Gate) -> Result<Conn, SourceError> {
        let cfg = &self.inner.cfg;
        // `localhost` and every name under it are this machine whatever the
        // resolver says, and some resolvers say nothing.
        if let Some(class) = oxrtc_net::classify_name(&origin.host)
            && !gate.exempt
            && class > gate.ceiling
        {
            return Err(self.refuse(Refusal::Class(class)));
        }
        let found = match &cfg.resolver {
            Some(resolver) => resolver(&origin.host, origin.port),
            None => oxrtc_net::resolve(&origin.host, origin.port, cfg.header_timeout).await.map_err(unreachable)?,
        };
        let addrs = cfg.policy.admit(gate, found).map_err(|why| self.refuse(why))?;
        let tcp = oxrtc_net::connect_addrs(&addrs, cfg.header_timeout).await.map_err(unreachable)?;
        let _ = tcp.set_nodelay(true);
        let peer = tcp.peer_addr().ok().or_else(|| addrs.first().copied());
        self.inner.stats.connects.fetch_add(1, Ordering::Relaxed);
        if !origin.tls {
            let mut conn = crate::fetch::Fetcher::handshake(origin.clone(), tcp).await?;
            conn.peer = peer;
            return Ok(conn);
        }
        let secured = match cfg.pin {
            Some(pin) => cfg.tls.handshake_pinned(&origin.host, pin, tcp, cfg.header_timeout).await,
            None => cfg.tls.handshake(&origin.host, !cfg.insecure, tcp, cfg.header_timeout).await,
        }
        .map_err(unreachable)?;
        let mut conn = crate::fetch::Fetcher::handshake(origin.clone(), CloseIsEof(secured)).await?;
        conn.peer = peer;
        Ok(conn)
    }

    fn build(&self, url: &Url, origin: &Origin, request: &Request) -> Result<http::Request<Empty<Bytes>>, SourceError> {
        let cfg = &self.inner.cfg;
        let path = url[Position::BeforePath..Position::AfterQuery].to_owned();
        let mut host = url.host_str().unwrap_or_default().to_owned();
        if let Some(port) = url.port() {
            host.push_str(&format!(":{port}"));
        }
        let home = *origin == self.inner.home;
        let mut built = http::Request::builder()
            .method(Method::GET)
            .uri(&path)
            .header(HOST, host)
            .header(USER_AGENT, cfg.user_agent.clone())
            .header(ACCEPT, "*/*");
        let map =
            built.headers_mut().ok_or_else(|| SourceError::Protocol("a request this client cannot make".into()))?;
        let set = |map: &mut HeaderMap, name: &HeaderName, value: &HeaderValue| {
            if name == USER_AGENT || name == ACCEPT {
                map.insert(name.clone(), value.clone());
            } else {
                map.append(name.clone(), value.clone());
            }
        };
        if home {
            for (name, value) in &cfg.headers {
                set(map, name, value);
            }
        }
        for (name, value) in &request.headers {
            set(map, name, value);
        }
        if let Some(range) = request.range {
            let value = HeaderValue::from_str(&range.header()).map_err(|_| SourceError::Protocol("range".into()))?;
            map.insert(RANGE, value);
        }
        for (name, value) in [(IF_NONE_MATCH, &request.if_none_match), (IF_MODIFIED_SINCE, &request.if_modified_since)]
        {
            if let Some(Ok(value)) = value.as_deref().map(HeaderValue::from_str) {
                map.insert(name, value);
            }
        }
        let own = |name: &HeaderName| map.contains_key(name);
        let (own_cookie, own_auth) = (own(&COOKIE), own(&AUTHORIZATION));
        if !own_cookie {
            let site = Site { host: &origin.host, port: origin.port, tls: origin.tls, path: url.path() };
            let cookie = self.inner.jar.lock().ok().and_then(|jar| jar.header(&site, now()));
            if let Some(Ok(mut value)) = cookie.as_deref().map(HeaderValue::from_str) {
                value.set_sensitive(true);
                map.insert(COOKIE, value);
            }
        }
        if home
            && !own_auth
            && let Some(creds) = &self.inner.creds
        {
            let mut guard = self.inner.auth.lock().map_err(|_| SourceError::Protocol("auth state".into()))?;
            if let Some(client) = guard.as_mut() {
                let params = PasswordParams {
                    username: &creds.username,
                    password: &creds.password,
                    uri: &path,
                    method: "GET",
                    body: Some(&[]),
                };
                let answer = client.respond(&params).map_err(|e| SourceError::Protocol(redact(&e)))?;
                let mut value =
                    HeaderValue::from_str(&answer).map_err(|_| SourceError::Protocol("authorization".into()))?;
                value.set_sensitive(true);
                map.insert(AUTHORIZATION, value);
            }
        }
        built.body(Empty::new()).map_err(|_| SourceError::Protocol("a request this client cannot make".into()))
    }
}
