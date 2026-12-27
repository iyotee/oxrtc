//! The web interface's login sessions (D58): the session table and the
//! limit on failed logins, both bounded.
//!
//! A browser whose operator typed the API's credential on `login.html` once
//! holds a session cookie (`HttpOnly`, `SameSite=Strict`, `Secure` behind a
//! TLS proxy) naming one entry of [`Sessions`]: 256 random bits from the
//! operating system, never logged, compared in constant time against every
//! entry. A session ends when its browser is closed (the cookie has no
//! `Max-Age`), when it has not been used for [`LoginLimits::session_idle`],
//! [`LoginLimits::session_lifetime`] after it was opened, at
//! `POST /api/logout`, or when [`LoginLimits::max_sessions`] newer ones push
//! it out. [`Logins`] refuses an address group that failed
//! [`LoginLimits::max_failures_per_address`] times within a window, and every
//! login once [`LoginLimits::max_failures`] failed in the window, whatever
//! their address.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use axum::http::{HeaderMap, header};
use base64::Engine;
use oxrtc_core::auth::Grant;
use subtle::{ConditionallySelectable, ConstantTimeEq};

/// The cookie's name over plain HTTP.
pub const SESSION_COOKIE: &str = "oxrtc_session";
/// Its name when the browser reached the server over HTTPS (a TLS proxy
/// saying `X-Forwarded-Proto: https`): a `__Host-` cookie is `Secure`,
/// `Path=/` and has no `Domain`, so no other host can set one in its place.
pub const SECURE_SESSION_COOKIE: &str = "__Host-oxrtc_session";

/// Random bytes of a session's id.
const ID_BYTES: usize = 32;
/// Longest `Cookie` header looked at.
const MAX_COOKIE_HEADER: usize = 8 * 1024;
/// Most session cookies of one request looked at.
pub(crate) const MAX_PRESENTED: usize = 4;

/// The bounds of the web interface's logins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginLimits {
    /// Sessions open at once; the least recently used is closed for a new one.
    pub max_sessions: usize,
    /// A session not used for this long is closed.
    pub session_idle: Duration,
    /// A session is closed this long after its login, used or not.
    pub session_lifetime: Duration,
    /// The window failed logins are counted in.
    pub window: Duration,
    /// Failed logins one address group may make in a window before it is
    /// refused `429` until the window ends.
    pub max_failures_per_address: u32,
    /// Failed logins of every address in a window before every login is
    /// refused `429` until the window ends.
    pub max_failures: u32,
}

impl Default for LoginLimits {
    fn default() -> Self {
        Self {
            max_sessions: 64,
            session_idle: Duration::from_secs(8 * 3600),
            session_lifetime: Duration::from_secs(24 * 3600),
            window: Duration::from_secs(60),
            max_failures_per_address: 5,
            max_failures: 30,
        }
    }
}

/// One open session.
struct Session {
    id: [u8; ID_BYTES],
    opened: Instant,
    used: Instant,
    /// What the principal who logged in may do (F20H3). `None`: the API's
    /// own credential, which may do everything a session may.
    grant: Option<Grant>,
}

/// The open sessions, at most [`LoginLimits::max_sessions`].
pub(crate) struct Sessions {
    open: Mutex<Vec<Session>>,
    limits: LoginLimits,
    /// Counts the times every session was ended at once ([`Sessions::clear`]):
    /// a login that began before one and finishes after it is not opened
    /// ([`Sessions::open_in`]).
    epoch: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for Sessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sessions").field("open", &self.lock().len()).finish()
    }
}

/// The id of a cookie's value: exactly [`ID_BYTES`] in unpadded base64url.
fn decode(value: &str) -> Option<[u8; ID_BYTES]> {
    if value.len() != 43 {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(value).ok()?;
    bytes.try_into().ok()
}

impl Sessions {
    pub(crate) fn new(limits: LoginLimits) -> Self {
        Self { open: Mutex::new(Vec::new()), limits, epoch: std::sync::atomic::AtomicU64::new(0) }
    }

    /// Which generation of sessions is open now: read it BEFORE the
    /// credential a login is judged by, give it to [`Sessions::open_in`].
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Session>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sweep(&self, open: &mut Vec<Session>, now: Instant) {
        let LoginLimits { session_idle, session_lifetime, .. } = self.limits;
        let wall = SystemTime::now();
        open.retain(|s| {
            now.saturating_duration_since(s.used) < session_idle
                && now.saturating_duration_since(s.opened) < session_lifetime
                // The session ends with its grant: a token's `exp`, a backend's `expireAt`.
                && s.grant.as_ref().and_then(|g| g.expires_at).is_none_or(|end| end > wall)
        });
    }

    /// Opens a session and gives the cookie's value; `None` when the
    /// operating system gives no randomness.
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn open(&self, now: Instant) -> Option<String> {
        self.open_in(now, None, None)
    }

    /// Opens a session for a principal that logged in with `grant`, for a login judged by the credential of
    /// generation `epoch` ([`Sessions::epoch`]): `None` when every session
    /// was ended since, so that a login the old credential let in while a
    /// reload swapped it does not outlive the swap.
    pub(crate) fn open_in(&self, now: Instant, grant: Option<Grant>, epoch: Option<u64>) -> Option<String> {
        let mut id = [0u8; ID_BYTES];
        getrandom::fill(&mut id).ok()?;
        let mut open = self.lock();
        // Under the lock `clear` takes: the epoch cannot move between the
        // check and the push.
        if epoch.is_some_and(|seen| seen != self.epoch()) {
            return None;
        }
        self.sweep(&mut open, now);
        while open.len() >= self.limits.max_sessions.max(1) {
            let oldest = open.iter().enumerate().min_by_key(|(_, s)| s.used).map(|(i, _)| i)?;
            open.swap_remove(oldest);
            tracing::info!("api: the least recently used web session was closed for a new one");
        }
        open.push(Session { id, opened: now, used: now, grant });
        Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id))
    }

    /// The index of the session `id` names, every entry compared in
    /// constant time.
    fn find(open: &[Session], id: &[u8; ID_BYTES]) -> Option<usize> {
        let mut found = subtle::Choice::from(0);
        let mut index = 0u64;
        for (i, session) in open.iter().enumerate() {
            let same = session.id.ct_eq(id);
            index = u64::conditional_select(&index, &(i as u64), same);
            found |= same;
        }
        bool::from(found).then(|| usize::try_from(index).ok()).flatten()
    }

    /// Whether `value` names an open session, which is then used now.
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn touch(&self, value: &str, now: Instant) -> bool {
        self.lookup(value, now).is_some()
    }

    /// [`Sessions::touch`] giving the grant the session holds: `None` when
    /// `value` names no open session, `Some(None)` for the API's own
    /// credential.
    pub(crate) fn lookup(&self, value: &str, now: Instant) -> Option<Option<Grant>> {
        let id = decode(value)?;
        let mut open = self.lock();
        self.sweep(&mut open, now);
        let session = Self::find(&open, &id).and_then(|i| open.get_mut(i))?;
        session.used = now;
        Some(session.grant.clone())
    }

    /// Closes the session `value` names; whether there was one.
    pub(crate) fn close(&self, value: &str) -> bool {
        let Some(id) = decode(value) else { return false };
        let mut open = self.lock();
        match Self::find(&open, &id) {
            Some(i) if i < open.len() => {
                open.swap_remove(i);
                true
            }
            _ => false,
        }
    }

    /// Closes every session (the credential that granted them changed, F22RL3);
    /// how many there were.
    pub(crate) fn clear(&self) -> usize {
        let mut open = self.lock();
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let count = open.len();
        open.clear();
        count
    }

    /// Sessions open now (expired ones not counted).
    pub(crate) fn len(&self, now: Instant) -> usize {
        let mut open = self.lock();
        self.sweep(&mut open, now);
        open.len()
    }
}

/// The port the request's `Host` names, when it names one (digits only).
fn host_port(headers: &HeaderMap) -> Option<&str> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let after = match host.rfind(']') {
        Some(end) => host.get(end + 1..)?,
        None => host,
    };
    let (_, port) = after.rsplit_once(':')?;
    (!port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())).then_some(port)
}

/// The session cookie's name for a request: [`SESSION_COOKIE`], or
/// [`SECURE_SESSION_COOKIE`] behind a TLS proxy, followed by `_<port>` when
/// its `Host` names a port - a cookie has no port, so two servers of one
/// host name (two ports) keep a session each instead of overwriting one.
pub(crate) fn cookie_name(headers: &HeaderMap, secure: bool) -> String {
    let base = if secure { SECURE_SESSION_COOKIE } else { SESSION_COOKIE };
    match host_port(headers) {
        Some(port) => format!("{base}_{port}"),
        None => base.to_owned(),
    }
}

/// The values of this server's session cookies a request carries (either
/// name, [`cookie_name`]), at most [`MAX_PRESENTED`], from `Cookie`
/// headers no longer than [`MAX_COOKIE_HEADER`].
pub(crate) fn presented(headers: &HeaderMap) -> Vec<&str> {
    let names = [cookie_name(headers, false), cookie_name(headers, true)];
    // Bytes, not text: a cookie of another application of the host that is
    // not ASCII must not hide this one.
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter(|v| v.len() <= MAX_COOKIE_HEADER)
        .flat_map(|v| v.as_bytes().split(|b| *b == b';'))
        .filter_map(|pair| {
            let at = pair.iter().position(|b| *b == b'=')?;
            let (name, value) = pair.split_at(at);
            let name = name.trim_ascii();
            let named = names.iter().any(|n| n.as_bytes() == name);
            let value = value.get(1..)?.trim_ascii();
            let value = value.strip_prefix(b"\"").unwrap_or(value);
            let value = value.strip_suffix(b"\"").unwrap_or(value);
            if named { std::str::from_utf8(value).ok() } else { None }
        })
        .take(MAX_PRESENTED)
        .collect()
}

/// A login let in by [`Logins::begin`], counted as failed until it is
/// known not to be.
#[derive(Debug)]
#[must_use]
pub(crate) struct Attempt {
    group: IpAddr,
    /// The entry of its group it was counted in (`None`: the groups
    /// remembered were full, it was counted in all only).
    entry: Option<u64>,
    window_start: Instant,
}

/// Failed logins in the current window: in all, and per address group.
struct Failures {
    window_start: Option<Instant>,
    count: u32,
    by_address: HashMap<IpAddr, Remembered>,
    /// The number of the next entry of `by_address`.
    next_entry: u64,
}

/// The failures of one address group since `start`.
struct Remembered {
    start: Instant,
    count: u32,
    /// Which entry this is: an attempt counted in an entry that was
    /// forgotten since gives nothing back from the one after it.
    entry: u64,
}

/// The limit on failed logins.
pub(crate) struct Logins {
    failures: Mutex<Failures>,
    limits: LoginLimits,
    /// Refused logins, warned about at most once per interval (a guesser is
    /// one warning a second, not one line per guess).
    pub(crate) refusals: oxrtc_core::Refusals,
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let failures = self.lock();
        f.debug_struct("Logins")
            .field("failures", &failures.count)
            .field("addresses", &failures.by_address.len())
            .finish()
    }
}

/// The group failures of a peer are counted in (an IPv6 /64 as one, as every
/// per-address limit of the server); an unknown peer is one group.
pub(crate) fn address_group(peer: Option<IpAddr>) -> IpAddr {
    peer.map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), oxrtc_core::per_ip::group)
}

impl Logins {
    pub(crate) fn new(limits: LoginLimits) -> Self {
        Self {
            failures: Mutex::new(Failures { window_start: None, count: 0, by_address: HashMap::new(), next_entry: 0 }),
            limits,
            refusals: oxrtc_core::Refusals::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Failures> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The most address groups remembered: no group is added past the
    /// failures of a window, and one remembered from the last window has
    /// ended by the end of this one.
    fn max_addresses(&self) -> usize {
        usize::try_from(self.limits.max_failures).unwrap_or(usize::MAX).saturating_mul(2).max(1)
    }

    fn roll(&self, failures: &mut Failures, now: Instant) {
        let window = self.limits.window;
        if failures.window_start.is_none_or(|start| now.saturating_duration_since(start) >= window) {
            failures.window_start = Some(now);
            failures.count = 0;
        }
        failures.by_address.retain(|_, remembered| now.saturating_duration_since(remembered.start) < window);
    }

    /// Lets a login from `group` be checked now, counted as failed at once
    /// (in all and for its group) until [`Logins::refund`] or
    /// [`Logins::succeeded`] says otherwise; otherwise how long until it
    /// may. Counted before its body is read, so that logins sent at once
    /// are not all let in against the same count.
    pub(crate) fn begin(&self, group: IpAddr, now: Instant) -> Result<Attempt, Duration> {
        let mut failures = self.lock();
        self.roll(&mut failures, now);
        let window = self.limits.window;
        if failures.count >= self.limits.max_failures {
            let start = failures.window_start.unwrap_or(now);
            return Err(window.saturating_sub(now.saturating_duration_since(start)));
        }
        if let Some(remembered) = failures.by_address.get(&group)
            && remembered.count >= self.limits.max_failures_per_address
        {
            return Err(window.saturating_sub(now.saturating_duration_since(remembered.start)));
        }
        failures.count = failures.count.saturating_add(1);
        let full = failures.by_address.len() >= self.max_addresses();
        let next_entry = failures.next_entry;
        let entry = match failures.by_address.get_mut(&group) {
            Some(remembered) => {
                remembered.count = remembered.count.saturating_add(1);
                Some(remembered.entry)
            }
            None if !full => {
                failures.by_address.insert(group, Remembered { start: now, count: 1, entry: next_entry });
                failures.next_entry = next_entry.wrapping_add(1);
                Some(next_entry)
            }
            // Never reached while the window's count bounds the groups; the
            // count in all still holds.
            None => None,
        };
        Ok(Attempt { group, entry, window_start: failures.window_start.unwrap_or(now) })
    }

    /// Gives back what [`Logins::begin`] counted for a login that was no
    /// guess (a body that is not a login).
    pub(crate) fn refund(&self, attempt: Attempt) {
        let mut failures = self.lock();
        Self::give_back(&mut failures, &attempt);
        let remembered = failures.by_address.get_mut(&attempt.group);
        if let Some(remembered) = remembered
            && Some(remembered.entry) == attempt.entry
        {
            remembered.count = remembered.count.saturating_sub(1);
            if remembered.count == 0 {
                failures.by_address.remove(&attempt.group);
            }
        }
    }

    /// The count in all of the window the attempt was counted in.
    fn give_back(failures: &mut Failures, attempt: &Attempt) {
        if failures.window_start == Some(attempt.window_start) {
            failures.count = failures.count.saturating_sub(1);
        }
    }

    /// A login that succeeded: not a failure, and its group's failures are
    /// forgotten.
    pub(crate) fn succeeded(&self, attempt: Attempt) {
        let mut failures = self.lock();
        Self::give_back(&mut failures, &attempt);
        failures.by_address.remove(&attempt.group);
        // The other logins of the group still unanswered were counted in
        // the entry forgotten: they give nothing back from a later one.
    }

    /// Address groups remembered now.
    #[cfg(test)]
    pub(crate) fn addresses(&self) -> usize {
        self.lock().by_address.len()
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
