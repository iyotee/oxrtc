//! Preloads: streams held open with no viewer, so the next one starts at once.
//!
//! A preload is a [`Subscription`] tagged `preload`, drained by a background
//! task that discards its frames. Each stream has at most one hold; a second
//! `PUT` replaces it once the new one holds, and only then is the old one
//! released, so the camera is never left unheld between the two (go2rtc
//! removes the old hold first). A new request that fails leaves the old hold
//! in place. Of two requests still starting, the newer wins. There is no
//! lock held across streams: the registry's mutex is only taken for map
//! updates, never across an `.await`, so one camera's slow start never
//! delays another's preload.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use oxrtc_core::{
    CancellationToken, ConsumerTag, Event, Hub, MediaKind, Stream, SubEnd, SubscribeError, Subscription, TrackInfo,
    Want,
};
use serde::Serialize;
use thiserror::Error;

use crate::info::preload_medias;

/// How long a `PUT /api/preload` waits for the stream's tracks.
pub const PRELOAD_WAIT: Duration = Duration::from_secs(30);

/// Why a preload could not be held.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum PreloadError {
    #[error("too many preloads")]
    TooMany,
    #[error("preload replaced or released before it started")]
    Cancelled,
    #[error("{0}")]
    Subscribe(#[from] SubscribeError),
    #[error("no track within {0:?}")]
    TimedOut(Duration),
    #[error("stream closed")]
    Closed,
    #[error("no source delivered a wanted track")]
    NoTracks,
    #[error("the stream has no {0} track matching the request")]
    Missing(&'static str),
    #[error("streams: no stream of that name yet")]
    NoStream,
}

/// How long after a failed ask of a configured preload the next one comes.
const RETRY_FIRST: Duration = Duration::from_secs(2);
/// The longest wait between two asks.
const RETRY_LAST: Duration = Duration::from_secs(60);
/// Configured preloads started at once (each waits up to the tracks' bound).
const CONCURRENT_STARTS: usize = 8;

/// One preload request: the one that holds, or the one starting.
struct Preload {
    generation: u64,
    query: String,
    medias: Vec<String>,
    cancel: CancellationToken,
    stream: Weak<Stream>,
}

impl Preload {
    fn of(&self, stream: &Arc<Stream>) -> bool {
        self.stream.upgrade().is_some_and(|s| Arc::ptr_eq(&s, stream))
    }
}

/// A stream's preloads: its hold, and the request that will replace it.
#[derive(Default)]
struct Entry {
    held: Option<Preload>,
    starting: Option<Preload>,
}

impl Entry {
    fn is_empty(&self) -> bool {
        self.held.is_none() && self.starting.is_none()
    }

    fn cancel(&self) {
        for preload in [&self.held, &self.starting].into_iter().flatten() {
            preload.cancel.cancel();
        }
    }
}

/// One line of `GET /api/preload`.
#[derive(Debug, Serialize)]
pub(crate) struct PreloadInfo {
    query: String,
    medias: Vec<String>,
    held: bool,
}

/// The preloads without the API's state ([`crate::ApiState::preload_holds`]):
/// what a `paths:` entry with `sourceOnDemand: no` is held and let go with.
#[derive(Clone)]
pub struct PreloadHolds {
    preloads: Arc<Preloads>,
    hub: Arc<Hub>,
    wait: Duration,
}

impl std::fmt::Debug for PreloadHolds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PreloadHolds")
    }
}

impl PreloadHolds {
    pub(crate) fn new(preloads: Arc<Preloads>, hub: Arc<Hub>, wait: Duration) -> Self {
        Self { preloads, hub, wait }
    }

    /// Reads the stream `name` from now on, until [`Self::release`] or `stop`.
    pub fn hold(&self, name: &str, stop: &CancellationToken) {
        self.preloads.keep(&self.hub, vec![(name.to_owned(), String::new())], self.wait, stop);
    }

    /// Lets the stream `name` go, when it is held.
    pub fn release(&self, name: &str) -> bool {
        self.preloads.release(name)
    }
}

/// The preloads of one server, by stream name.
pub(crate) struct Preloads {
    entries: Mutex<HashMap<String, Entry>>,
    next: AtomicU64,
    max: usize,
    /// The configured preloads still being asked for (`preload:`, retried
    /// while the camera does not answer), by stream name.
    configured: Mutex<HashMap<String, (CancellationToken, String)>>,
}

impl Drop for Preloads {
    /// The registry goes with the last router holding it: its preloads end
    /// too, instead of holding cameras open with nothing left to release them.
    fn drop(&mut self) {
        let entries = self.entries.get_mut().unwrap_or_else(PoisonError::into_inner);
        for (_, entry) in entries.drain() {
            entry.cancel();
        }
    }
}

/// Removes a starting preload when its request goes away before it holds
/// (failure, client gone, request timeout); the hold it was to replace stays.
struct Pending {
    preloads: Arc<Preloads>,
    name: String,
    generation: u64,
    armed: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.armed {
            self.preloads.forget(&self.name, self.generation);
        }
    }
}

impl Preloads {
    /// A registry of at most `max` preloaded streams.
    pub(crate) fn new(max: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            max,
            configured: Mutex::new(HashMap::new()),
        }
    }

    fn configured(&self) -> MutexGuard<'_, HashMap<String, (CancellationToken, String)>> {
        self.configured.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that `name` is being asked for by the configuration, under
    /// `cancel`; whatever asked for it before is stopped.
    fn expect(&self, name: &str, query: &str, cancel: &CancellationToken) {
        if let Some((older, _)) = self.configured().insert(name.to_owned(), (cancel.clone(), query.to_owned())) {
            older.cancel();
        }
    }

    /// Stops the configuration's retries of `name`.
    fn stop_asking(&self, name: &str) {
        if let Some((asked, _)) = self.configured().remove(name) {
            asked.cancel();
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets preload `generation` of `name`, held or starting.
    fn forget(&self, name: &str, generation: u64) {
        let mut entries = self.lock();
        let Some(entry) = entries.get_mut(name) else { return };
        for slot in [&mut entry.held, &mut entry.starting] {
            if slot.as_ref().is_some_and(|p| p.generation == generation) {
                *slot = None;
            }
        }
        if entry.is_empty() {
            entries.remove(name);
        }
    }

    /// The bound given to [`Self::new`] (F21C1's `/api/v1/limits`).
    pub(crate) fn max(&self) -> usize {
        self.max
    }

    /// Number of preloaded streams, starting or held.
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    /// Starts holding `stream` with `want` and waits (at most `wait`) until
    /// every media `query` names has a track (any track, when it names none).
    /// Then it replaces the stream's earlier hold, which is released only
    /// now. Returns the medias it holds.
    pub(crate) async fn start(
        self: &Arc<Self>,
        stream: Arc<Stream>,
        want: Want,
        query: String,
        wait: Duration,
    ) -> Result<Vec<String>, PreloadError> {
        // A request supersedes the configuration's own retries of the stream.
        self.stop_asking(stream.name());
        self.hold(stream, want, query, wait).await
    }

    /// Holds the preloads `preload:` names, each in a task of its own: a
    /// stream that is not there yet or whose camera does not answer is asked
    /// again, from `RETRY_FIRST` doubling to `RETRY_LAST`, until it holds, the
    /// request is replaced or released, or `stop` ends. go2rtc asks once, a
    /// second after its start, and logs the failure.
    pub(crate) fn keep(
        self: &Arc<Self>,
        hub: &Arc<Hub>,
        items: Vec<(String, String)>,
        wait: Duration,
        stop: &CancellationToken,
    ) {
        let gate = Arc::new(tokio::sync::Semaphore::new(CONCURRENT_STARTS));
        for (name, query) in items {
            let ask = stop.child_token();
            self.expect(&name, &query, &ask);
            tokio::spawn(self.clone().keep_one(hub.clone(), name, query, wait, ask, gate.clone()));
        }
    }

    async fn keep_one(
        self: Arc<Self>,
        hub: Arc<Hub>,
        name: String,
        query: String,
        wait: Duration,
        ask: CancellationToken,
        gate: Arc<tokio::sync::Semaphore>,
    ) {
        let want = match Want::from_query(&query) {
            Ok(want) => want,
            Err(error) => {
                tracing::warn!(stream = %name, "preload: not held: {error}");
                return;
            }
        };
        let mut delay = RETRY_FIRST;
        let mut told = false;
        loop {
            let attempt = async {
                let _turn = gate.acquire().await.ok();
                match hub.get(&name) {
                    Some(stream) => self.hold(stream, want.clone(), query.clone(), wait).await,
                    None => Err(PreloadError::NoStream),
                }
            };
            let outcome = tokio::select! {
                biased;
                () = ask.cancelled() => return,
                outcome = attempt => outcome,
            };
            match outcome {
                Ok(medias) => {
                    tracing::info!(stream = %name, medias = ?medias, "preload: held");
                    return;
                }
                // Replaced or released by a request: its answer is theirs.
                Err(PreloadError::Cancelled) => return,
                Err(PreloadError::TooMany) => {
                    tracing::warn!(stream = %name, "preload: not held: too many preloads");
                    return;
                }
                Err(error) => {
                    // Said once at the warning level: the retries are the log's debug.
                    if told {
                        tracing::debug!(stream = %name, "preload: not held yet: {error}");
                    } else {
                        tracing::warn!(stream = %name, "preload: not held yet, asked again every {RETRY_LAST:?} at most: {error}");
                        told = true;
                    }
                }
            }
            tokio::select! {
                () = ask.cancelled() => return,
                () = tokio::time::sleep(delay) => {}
            }
            delay = (delay * 2).min(RETRY_LAST);
        }
    }

    /// [`Self::start`] for a request that supersedes nothing.
    async fn hold(
        self: &Arc<Self>,
        stream: Arc<Stream>,
        want: Want,
        query: String,
        wait: Duration,
    ) -> Result<Vec<String>, PreloadError> {
        let name = stream.name().to_owned();
        // A query naming no media wants whatever the stream has.
        let strict = !query.is_empty();
        let generation = self.next.fetch_add(1, Ordering::Relaxed);
        let cancel = CancellationToken::new();
        {
            let mut entries = self.lock();
            if !entries.contains_key(&name) && entries.len() >= self.max {
                return Err(PreloadError::TooMany);
            }
            let starting = Preload {
                generation,
                query,
                medias: preload_medias(&want, None),
                cancel: cancel.clone(),
                stream: Arc::downgrade(&stream),
            };
            // Of two requests starting, the newer wins; the hold stays.
            if let Some(older) = entries.entry(name.clone()).or_default().starting.replace(starting) {
                older.cancel.cancel();
            }
        }
        let mut pending = Pending { preloads: self.clone(), name: name.clone(), generation, armed: true };
        let attempt = tokio::time::timeout(wait, first_tracks(&stream, &want));
        let (subscription, tracks) = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(PreloadError::Cancelled),
            outcome = attempt => outcome.map_err(|_| PreloadError::TimedOut(wait))??,
        };
        for kind in MediaKind::ALL {
            let wish = want.get(kind);
            if strict && wish.is_wanted() && !tracks.iter().any(|t| t.kind == kind && wish.accepts(t.codec)) {
                return Err(PreloadError::Missing(kind.as_str()));
            }
        }
        let medias = preload_medias(&want, Some(&tracks));
        let replaced = {
            let mut entries = self.lock();
            let Some(entry) = entries.get_mut(&name) else { return Err(PreloadError::Cancelled) };
            let Some(mut held) = entry.starting.take_if(|p| p.generation == generation) else {
                return Err(PreloadError::Cancelled);
            };
            held.medias = medias.clone();
            entry.held.replace(held)
        };
        pending.armed = false;
        tokio::spawn(drain(Arc::downgrade(self), name, generation, subscription, cancel));
        // The new hold's subscription holds the stream already: no gap.
        if let Some(old) = replaced {
            old.cancel.cancel();
        }
        Ok(medias)
    }

    /// Releases a stream's preload, and the one starting, and stops the
    /// configuration's retries of it. Whether there was one.
    pub(crate) fn release(&self, name: &str) -> bool {
        self.stop_asking(name);
        let removed = self.lock().remove(name);
        removed.map(|e| e.cancel()).is_some()
    }

    /// What the preload of `stream` lists as its medias, if it has one: its
    /// hold's, else those of the request starting.
    pub(crate) fn medias_of(&self, stream: &Arc<Stream>) -> Option<Vec<String>> {
        let entries = self.lock();
        let entry = entries.get(stream.name())?;
        [&entry.held, &entry.starting].into_iter().flatten().find(|p| p.of(stream)).map(|p| p.medias.clone())
    }

    /// Every preloaded stream, by name: its hold, else the request starting.
    pub(crate) fn list(&self) -> BTreeMap<String, PreloadInfo> {
        let line = |p: &Preload, held| PreloadInfo { query: p.query.clone(), medias: p.medias.clone(), held };
        self.lock()
            .iter()
            .filter_map(|(name, e)| {
                let info = match (&e.held, &e.starting) {
                    (Some(held), _) => line(held, true),
                    (None, Some(starting)) => line(starting, false),
                    (None, None) => return None,
                };
                Some((name.clone(), info))
            })
            .collect()
    }

    /// The query `name` is preloaded with: its hold's, else the request
    /// starting, else the configured one still being asked for (F21G3).
    pub(crate) fn query_of(&self, name: &str) -> Option<String> {
        if let Some(entry) = self.lock().get(name)
            && let Some(p) = entry.held.as_ref().or(entry.starting.as_ref())
        {
            return Some(p.query.clone());
        }
        self.configured().get(name).map(|(_, query)| query.clone())
    }

    /// Releases every preload.
    pub(crate) fn clear(&self) {
        for (_, (ask, _)) in self.configured().drain() {
            ask.cancel();
        }
        for (_, entry) in self.lock().drain() {
            entry.cancel();
        }
    }
}

async fn first_tracks(stream: &Arc<Stream>, want: &Want) -> Result<(Subscription, Arc<[TrackInfo]>), PreloadError> {
    let mut subscription = stream.subscribe(want, ConsumerTag::new("preload")).await?;
    loop {
        match subscription.recv().await {
            Ok(Event::Tracks(tracks)) => return Ok((subscription, tracks)),
            Ok(_) => continue,
            Err(SubEnd::Closed) => return Err(PreloadError::Closed),
            Err(SubEnd::NoTracks) => return Err(PreloadError::NoTracks),
        }
    }
}

/// Reads and discards a held preload's events until it is released, the
/// stream closes, or the registry itself is dropped (it holds only a weak
/// reference, so that dropping the router releases every preload).
async fn drain(
    preloads: Weak<Preloads>,
    name: String,
    generation: u64,
    mut subscription: Subscription,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            event = subscription.recv() => if event.is_err() { break },
        }
    }
    drop(subscription);
    if let Some(preloads) = preloads.upgrade() {
        preloads.forget(&name, generation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxrtc_core::{
        BoxFuture, Drivers, FactoryCtx, Hub, Limits, ProducerSink, SourceDriver, SourceError, SourceFactory,
        SourceSpec, SpecError,
    };

    /// `hang:` sources connect forever: a preload of one stays pending. (A
    /// `stream:` of a missing stream would not: this server's own refusal is
    /// final at once.)
    struct Hang;

    impl SourceFactory for Hang {
        fn schemes(&self) -> &[&'static str] {
            &["hang"]
        }
        fn build(&self, _spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
            Ok(Arc::new(Hang))
        }
    }

    impl SourceDriver for Hang {
        fn run(
            self: Arc<Self>,
            _sink: ProducerSink,
            _cancel: CancellationToken,
        ) -> BoxFuture<'static, Result<(), SourceError>> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn the_registry_is_bounded() {
        let limits = Limits { probe_timeout: Duration::from_secs(5), ..Limits::default() };
        let mut drivers = Drivers::new();
        drivers.register(Arc::new(Hang));
        let hub = Hub::new(drivers, limits);
        let a = hub.upsert("a", &["hang:camera"]).unwrap();
        let b = hub.upsert("b", &["hang:camera"]).unwrap();

        let none = Arc::new(Preloads::new(0));
        let refused = none.start(a.clone(), Want::all(), String::new(), PRELOAD_WAIT).await;
        assert_eq!(refused.err(), Some(PreloadError::TooMany));

        let one = Arc::new(Preloads::new(1));
        let pending = tokio::spawn({
            let one = one.clone();
            let a = a.clone();
            async move { one.start(a, Want::all(), String::new(), Duration::from_secs(3)).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(one.len(), 1, "a starting preload counts");
        let refused = one.start(b, Want::all(), String::new(), PRELOAD_WAIT).await;
        assert_eq!(refused.err(), Some(PreloadError::TooMany));
        // Replacing the same stream is not a new entry.
        let replacing = tokio::spawn({
            let one = one.clone();
            async move { one.start(a, Want::all(), String::new(), Duration::from_millis(100)).await }
        });
        assert_eq!(pending.await.unwrap().err(), Some(PreloadError::Cancelled));
        assert!(matches!(replacing.await.unwrap(), Err(PreloadError::TimedOut(_))));
        assert_eq!(one.len(), 0, "failed preloads leave no entry");
    }
}
