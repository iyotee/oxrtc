//! A stream made from the path table when a client asks for a name that has
//! none (N-PATHS-REGEX PC3): the table's entry for the name gives the source
//! templates, the captures fill them, and the hub builds the stream exactly
//! as [`Hub::upsert`] does. Such a stream is *dynamic*: it is counted apart
//! (`api.max_dynamic_streams`, the entry's `maxDynamic`), its creation is
//! rate-limited per client address, and it is removed once nothing uses it
//! ([`super::gc`]). Callers authenticate the client **before** they call
//! [`Hub::resolve`]: a stream is never made for a caller the server refuses.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};
use std::time::Duration;

use tokio::time::Instant;

use crate::error::HubError;
use crate::hub::Hub;
use crate::rate::PerAddressRate;
use crate::stream::Stream;

use super::{PathConf, PathContext, PathTable, Secret, SourceKind, Template};

/// Streams one client address may have made, a second.
pub(crate) const CREATIONS_PER_SECOND: u32 = 20;
/// And at once, after a quiet time.
pub(crate) const CREATION_BURST: u32 = 40;
/// Client addresses the creation rate remembers.
const RATE_ADDRESSES: usize = 4096;
/// The shortest time a dynamic stream is kept once nothing uses it, whatever
/// its entry's `sourceOnDemandCloseAfter`: a client that asks, then plays,
/// finds the stream it asked about.
pub(crate) const MIN_IDLE: Duration = Duration::from_secs(5);

/// What a client asks of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// It reads: a stream is made when the table's entry has sources.
    Read,
    /// It publishes.
    Publish,
    /// It only asks whether the stream is there: nothing is made.
    Probe,
}

/// Who asks for a name, and how.
#[derive(Debug, Clone, Copy)]
pub struct Resolve<'a> {
    /// What it asks.
    pub action: Action,
    /// Its address, for the creation rate (`None`: a caller in this process).
    pub peer: Option<IpAddr>,
    /// The query it sent: `$MTX_QUERY` of a stream made for it.
    pub query: &'a str,
}

/// Why a name gives no stream. No variant holds a source in its text.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ResolveError {
    /// No stream and no entry of the table for this name.
    #[error("the path is not configured")]
    NotConfigured,
    /// The entry sends the client elsewhere (`source: redirect`).
    #[error("the path is redirected")]
    Redirect(Secret),
    /// The entry waits for a publisher and none is there.
    #[error("nobody publishes to this path")]
    AwaitsPublisher,
    /// A publisher of a path whose entry has a source of its own.
    #[error("the path's source is not 'publisher'")]
    NotPublisher,
    /// `api.max_dynamic_streams` or the entry's `maxDynamic` is reached.
    #[error("too many streams made from paths")]
    TooManyDynamic,
    /// This address asked for new streams faster than the rate allows.
    #[error("too many new paths from this address")]
    RateLimited,
    /// The entry's source cannot be built for this name.
    #[error("no source can be built for this name: {0}")]
    Source(String),
    /// The hub refused the stream.
    #[error(transparent)]
    Hub(#[from] HubError),
}

/// Which limit is full ([`Hub::dynamic_full`]), with its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicLimit {
    /// `api.max_dynamic_streams`: every dynamic stream of the server.
    Server(usize),
    /// The entry's own `maxDynamic`.
    Entry(u32),
}

/// Where a stream of the hub comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Written by the configuration file or the API.
    Written,
    /// Made from an entry of the path table because a client asked.
    Dynamic {
        /// The entry's key, as the file writes it.
        conf_name: String,
        /// What the key's groups captured, `$G1` first.
        captures: Vec<String>,
    },
}

/// A dynamic stream.
pub(crate) struct Dynamic {
    pub(crate) stream: Weak<Stream>,
    pub(crate) conf_name: String,
    /// The settings it was made with.
    pub(crate) conf: Arc<PathConf>,
    captures: Vec<String>,
    /// How long it stays once nothing uses it.
    pub(crate) grace: Duration,
    /// Since when nothing uses it, as far as the sweeper or a caller saw.
    pub(crate) idle_since: Option<Instant>,
}

/// The dynamic streams by name, and the rate they are made at.
pub(crate) struct Made {
    pub(crate) streams: HashMap<String, Dynamic>,
    rate: PerAddressRate,
}

/// What the hub keeps for the path table.
///
/// Lock order: `made` before the hub's registry of streams, never the other
/// way round.
pub(crate) struct PathState {
    table: RwLock<Option<Arc<PathTable>>>,
    made: Mutex<Made>,
    pub(crate) sweeping: AtomicBool,
}

impl Default for PathState {
    fn default() -> Self {
        let rate = PerAddressRate::new(CREATIONS_PER_SECOND, CREATION_BURST, RATE_ADDRESSES);
        Self {
            table: RwLock::new(None),
            made: Mutex::new(Made { streams: HashMap::new(), rate }),
            sweeping: AtomicBool::new(false),
        }
    }
}

impl PathState {
    pub(crate) fn made(&self) -> MutexGuard<'_, Made> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn table(&self) -> Option<Arc<PathTable>> {
        self.table.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The stream under `name` is no longer the table's (written by the
    /// operator, or removed).
    pub(crate) fn forget(&self, name: &str) {
        self.made().streams.remove(name);
    }

    pub(crate) fn clear(&self) {
        self.made().streams.clear();
    }
}

/// The sources an entry gives `name`, its templates filled with `captures`
/// and `query`. A source whose machine the client chooses (a placeholder in
/// its authority, `allowCaptureInHost`) must name one of the entry's
/// `captureHosts`; loopback, link-local and unspecified addresses never pass.
/// Empty for a publisher or a redirect entry. What [`Hub::resolve`] builds,
/// and what a dry run shows.
pub fn expand_sources(
    conf: &PathConf,
    name: &str,
    captures: &[String],
    query: &str,
) -> Result<Vec<String>, ResolveError> {
    let SourceKind::Sources(templates) = &conf.source else { return Ok(Vec::new()) };
    let context = PathContext::new(name, captures.to_vec(), query);
    templates.iter().map(|template| expand_one(conf, template, &context)).collect()
}

fn expand_one(conf: &PathConf, template: &Template, context: &PathContext) -> Result<String, ResolveError> {
    let source = template.expand(context).map_err(|error| ResolveError::Source(error.to_string()))?;
    if template.placeholder_in_authority() && !conf.capture_hosts.allows(host_of(&source)) {
        return Err(ResolveError::Source("the machine it names is not one of captureHosts".to_owned()));
    }
    Ok(source)
}

/// The host of a source URL (brackets kept, no user and no port).
fn host_of(source: &str) -> &str {
    let rest = source.split_once("://").map_or(source, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    match host.find(']') {
        Some(end) if host.starts_with('[') => host.get(..=end).unwrap_or(host),
        _ => host.split(':').next().unwrap_or_default(),
    }
}

impl Hub {
    /// Puts `table` in force for [`Self::resolve`]. A dynamic stream whose
    /// entry is gone, or whose entry now has other sources, is closed; every
    /// other stream is left as it is.
    pub fn set_paths(&self, table: Arc<PathTable>) {
        let mut made = self.paths.made();
        *self.paths.table.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&table));
        let gone: Vec<String> = made
            .streams
            .iter()
            .filter(|(name, dynamic)| {
                !table.find(name).is_ok_and(|found| {
                    found.entry().text() == dynamic.conf_name && found.conf().source == dynamic.conf.source
                })
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in gone {
            if let Some(stream) = made.streams.remove(&name).and_then(|dynamic| dynamic.stream.upgrade()) {
                self.close_made(&name, &stream);
            }
        }
        drop(made);
        self.start_path_sweeper();
    }

    /// The path table in force, if one was set.
    pub fn paths(&self) -> Option<Arc<PathTable>> {
        self.paths.table()
    }

    /// The stream a client's request for `name` reads, made from the path
    /// table when there is none yet. [`Self::get`] stays exact and never
    /// makes one. **The caller has already authenticated the client.**
    ///
    /// A new stream is made for [`Action::Read`] only, from the entry the
    /// table finds for the name (its exact entry, else a pattern, else
    /// `all_others`) when that entry has sources.
    pub fn resolve(&self, name: &str, request: &Resolve<'_>) -> Result<Arc<Stream>, ResolveError> {
        // Held over the look-up and the making: the sweeper cannot remove a
        // stream between the two, and two callers cannot both make one.
        let mut made = self.paths.made();
        let now = Instant::now();
        if let Some(stream) = self.get(name) {
            if let Some(dynamic) = made.streams.get_mut(name) {
                dynamic.idle_since = Some(now);
            }
            return Ok(stream);
        }
        if request.action == Action::Probe {
            return Err(ResolveError::NotConfigured);
        }
        let table = self.paths.table().ok_or(ResolveError::NotConfigured)?;
        let found = table.find(name).map_err(|_| ResolveError::NotConfigured)?;
        let conf = found.conf();
        match &conf.source {
            SourceKind::Publisher => return Err(ResolveError::AwaitsPublisher),
            SourceKind::Redirect(target) => return Err(ResolveError::Redirect(target.clone())),
            SourceKind::Sources(_) => {}
        }
        if request.action == Action::Publish {
            return Err(ResolveError::NotPublisher);
        }
        if !made.rate.take(request.peer, now) {
            return Err(ResolveError::RateLimited);
        }
        let conf_name = found.entry().text();
        if self.full(&made, conf_name, conf).is_some() {
            return Err(ResolveError::TooManyDynamic);
        }
        let sources = expand_sources(conf, name, found.captures(), request.query)?;
        let stream = self.put(name, &sources, true)?;
        let dynamic = Dynamic {
            stream: Arc::downgrade(&stream),
            conf_name: conf_name.to_owned(),
            conf: Arc::clone(conf),
            captures: found.captures().to_vec(),
            grace: conf.close_after.max(MIN_IDLE),
            idle_since: Some(now),
        };
        made.streams.insert(name.to_owned(), dynamic);
        drop(made);
        tracing::debug!(stream = name, path = conf_name, "stream made from its path");
        self.start_path_sweeper();
        Ok(stream)
    }

    /// The limit that stops one more dynamic stream of the entry `conf_name`,
    /// if one does: what [`Self::resolve`] would answer with
    /// [`ResolveError::TooManyDynamic`], asked without making anything.
    pub fn dynamic_full(&self, conf_name: &str, conf: &PathConf) -> Option<DynamicLimit> {
        self.full(&self.paths.made(), conf_name, conf)
    }

    /// [`Self::dynamic_full`] under the lock the caller already holds.
    fn full(&self, made: &Made, conf_name: &str, conf: &PathConf) -> Option<DynamicLimit> {
        let most = self.limits().max_dynamic_streams;
        if made.streams.len() >= most {
            return Some(DynamicLimit::Server(most));
        }
        let of_entry = conf.dynamic_limit()?;
        let held = made.streams.values().filter(|dynamic| dynamic.conf_name == conf_name).count();
        (held >= of_entry as usize).then_some(DynamicLimit::Entry(of_entry))
    }

    /// Where the stream under `name` comes from, `None` when there is none.
    pub fn origin(&self, name: &str) -> Option<Origin> {
        let made = self.paths.made();
        self.get(name)?;
        Some(made.streams.get(name).map_or(Origin::Written, |dynamic| Origin::Dynamic {
            conf_name: dynamic.conf_name.clone(),
            captures: dynamic.captures.clone(),
        }))
    }

    /// How many streams are dynamic now.
    pub fn dynamic_len(&self) -> usize {
        self.paths.made().streams.len()
    }
}
