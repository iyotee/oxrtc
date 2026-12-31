//! Which engines this machine encodes with, found by trying (FFHW1).
//!
//! Like go2rtc, nothing but a real encode answers: one second of a test
//! picture through the engine's encoder to the null muxer, FFmpeg's exit code
//! the verdict. Unlike go2rtc: at most [`PARALLEL`] probes run at once, each
//! is killed after [`LIMIT`], the first error lines are kept (redacted, cut to
//! [`WHY_BYTES`]: FFmpeg prints the cause first and its consequences after),
//! an encoder that `ffmpeg -encoders` does not list is answered without
//! starting a process, the answer is remembered for [`TTL`] ([`RETRY`] when a
//! probe was killed: a busy machine is not a verdict) and a refresh joins a
//! probe already running. Probes belong to the
//! operator's `ffmpeg.bin`, are started by an authenticated request or by the
//! first source that asks for hardware, and never by a viewer.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;

use super::engine::{Codec, Engine, Platform, Probe};
use super::run::{Ffmpeg, Outcome, Runner};
use crate::FfmpegConfig;
use crate::process::Launch;

pub use super::run::WHY_BYTES;

/// Probes running at once: a GPU encoder's start takes a second or more and
/// the machine is also encoding for viewers.
pub const PARALLEL: usize = 2;

/// How long one probe may run before it is killed: go2rtc waits for ever.
/// An NVENC start took 1.5 s on a quiet PC and 6 to 34 s on this one with ten
/// builds running (2026-12-13), so the limit is for a hung driver, not a slow
/// one.
pub const LIMIT: Duration = Duration::from_secs(20);

/// How long an answer that holds a killed probe is kept.
pub const RETRY: Duration = Duration::from_secs(30);

/// How long an answer is kept before the next call probes again.
pub const TTL: Duration = Duration::from_secs(5 * 60);

/// The answer for one engine and codec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRow {
    /// The engine.
    pub engine: Engine,
    /// The codec.
    pub codec: Codec,
    /// The FFmpeg encoder tried.
    pub encoder: &'static str,
    /// Whether a second of encoding worked.
    pub ok: bool,
    /// Why not: FFmpeg's first error lines, or what stopped the probe.
    pub why: Option<String>,
    /// How long the probe took, whole milliseconds (0 when none ran).
    pub ms: u32,
    /// Killed at [`LIMIT`]: not a verdict, the next call after [`RETRY`]
    /// asks again.
    pub timed_out: bool,
}

impl ProbeRow {
    /// `OK` or `ERROR`: go2rtc's `name` of the row.
    #[must_use]
    pub const fn status(&self) -> &'static str {
        if self.ok { "OK" } else { "ERROR" }
    }

    /// go2rtc's `url` of the row: `ffmpeg:...#video=h264#hardware=cuda`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("ffmpeg:...#video={}#hardware={}", self.codec, self.engine)
    }
}

struct Cached {
    at: Instant,
    rows: Arc<[ProbeRow]>,
}

impl Cached {
    /// Whether the answer may still be given: [`TTL`], or [`RETRY`] when a
    /// probe was killed.
    fn fresh(&self, ttl: Duration) -> bool {
        let life = if self.rows.iter().any(|row| row.timed_out) { ttl.min(RETRY) } else { ttl };
        self.at.elapsed() < life
    }
}

/// The engine `#hardware` picked for one codec, found without the whole table.
struct Pick {
    at: Instant,
    codec: Codec,
    engine: Engine,
    timed_out: bool,
}

impl Pick {
    /// [`TTL`], or [`RETRY`] when a probe was killed on the way.
    fn fresh(&self, ttl: Duration) -> bool {
        self.at.elapsed() < if self.timed_out { ttl.min(RETRY) } else { ttl }
    }
}

struct Inner {
    runner: Box<dyn Runner>,
    platform: Platform,
    permits: Semaphore,
    /// The pick's own place beside [`PARALLEL`]: the semaphore is fair, so a
    /// viewer's probe would otherwise queue behind a whole table's.
    pick_permit: Semaphore,
    limit: Duration,
    ttl: Duration,
    /// Held while a table is being probed.
    probing: Mutex<()>,
    /// The last finished table, read without waiting for the next one.
    table: std::sync::Mutex<Option<Cached>>,
    picks: Mutex<Vec<Pick>>,
}

/// The hardware this machine's FFmpeg encodes with: probed on the first call,
/// remembered for [`TTL`]. Cheap to clone.
#[derive(Clone)]
pub struct HardwareProbe(Arc<Inner>);

impl std::fmt::Debug for HardwareProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HardwareProbe").field("platform", &self.0.platform).finish_non_exhaustive()
    }
}

impl HardwareProbe {
    /// The probe of `config`'s FFmpeg on this machine.
    #[must_use]
    pub fn new(config: &FfmpegConfig) -> Self {
        Self::with_runner(Box::new(Ffmpeg(Launch::new(config))), Platform::current(), TTL, LIMIT)
    }

    pub(crate) fn with_runner(runner: Box<dyn Runner>, platform: Platform, ttl: Duration, limit: Duration) -> Self {
        Self(Arc::new(Inner {
            runner,
            platform,
            permits: Semaphore::new(PARALLEL),
            pick_permit: Semaphore::new(1),
            limit,
            ttl,
            probing: Mutex::new(()),
            table: std::sync::Mutex::new(None),
            picks: Mutex::new(Vec::new()),
        }))
    }

    /// The machine the probes were chosen for.
    #[must_use]
    pub fn platform(&self) -> Platform {
        self.0.platform
    }

    /// Every row of this platform, in go2rtc's order. The answer of the last
    /// five minutes is returned unless `refresh`; callers that arrive while a
    /// probe is running wait for it instead of starting another.
    pub async fn rows(&self, refresh: bool) -> Arc<[ProbeRow]> {
        let asked = Instant::now();
        let _probing = self.0.probing.lock().await;
        // Made while this call waited for the lock: the answer it wanted.
        let kept = self.kept(|cached| (cached.fresh(self.0.ttl) && !refresh) || cached.at >= asked);
        if let Some(rows) = kept {
            return rows;
        }
        let rows = self.run_all().await;
        let cached = Cached { at: Instant::now(), rows: Arc::clone(&rows) };
        *self.0.table.lock().unwrap_or_else(PoisonError::into_inner) = Some(cached);
        rows
    }

    /// The last finished table, when `usable` says so.
    fn kept(&self, usable: impl Fn(&Cached) -> bool) -> Option<Arc<[ProbeRow]>> {
        let table = self.0.table.lock().unwrap_or_else(PoisonError::into_inner);
        table.as_ref().filter(|cached| usable(cached)).map(|cached| Arc::clone(&cached.rows))
    }

    /// The row of an engine and a codec, `None` when the platform has none.
    pub async fn row(&self, engine: Engine, codec: Codec) -> Option<ProbeRow> {
        self.rows(false).await.iter().find(|row| row.engine == engine && row.codec == codec).cloned()
    }

    /// The engine `#hardware` with no value picks for `codec`: the first of
    /// the platform's order whose probe worked, [`Engine::Software`] when
    /// none did. H.265 is included (go2rtc's "temporary disable probe for
    /// H265" is not): it is probed like the others.
    pub async fn auto_engine(&self, codec: Codec) -> Engine {
        if let Some(engine) = self.engine_of_the_table(codec) {
            return engine;
        }
        // On its own task: a run ended while it waits (its start timeout, its
        // last viewer gone) leaves the answer to the next one, instead of a
        // slow machine probing again from the start at every attempt.
        let probe = self.clone();
        tokio::spawn(async move { probe.picked(codec).await }).await.unwrap_or(Engine::Software)
    }

    /// [`auto_engine`](Self::auto_engine) without a whole table to read.
    async fn picked(&self, codec: Codec) -> Engine {
        // No whole-table answer to read: try only what this codec needs, in
        // the platform's order, and stop at the first engine that works. The
        // viewer who triggers this run waits for it, so it must not wait for
        // thirteen probes when the first one answers (a busy PC took 6 to 34 s
        // for one NVENC start: the whole table outlasted the start timeout).
        let mut picks = self.0.picks.lock().await;
        if let Some(pick) = picks.iter().find(|pick| pick.codec == codec && pick.fresh(self.0.ttl)) {
            return pick.engine;
        }
        let (engine, timed_out) = self.pick(codec).await;
        picks.retain(|pick| pick.codec != codec);
        picks.push(Pick { at: Instant::now(), codec, engine, timed_out });
        engine
    }

    /// The pick of a whole-table answer that is still fresh, `None` without one.
    fn engine_of_the_table(&self, codec: Codec) -> Option<Engine> {
        let rows = self.kept(|cached| cached.fresh(self.0.ttl))?;
        let order = self.0.platform.auto_order();
        Some(
            order
                .iter()
                .copied()
                .find(|engine| rows.iter().any(|row| row.engine == *engine && row.codec == codec && row.ok))
                .unwrap_or(Engine::Software),
        )
    }

    async fn pick(&self, codec: Codec) -> (Engine, bool) {
        if self.0.platform.auto_order().is_empty() {
            return (Engine::Software, false);
        }
        let encoders = {
            let _permit = self.0.pick_permit.acquire().await.ok();
            self.0.runner.encoders(self.0.limit).await.map(Arc::new)
        };
        let mut timed_out = false;
        for engine in self.0.platform.auto_order().iter().copied() {
            for probe in self.0.platform.probes().iter().copied().filter(|p| p.engine == engine && p.codec == codec) {
                let row = self.0.one(probe, encoders.as_deref(), &self.0.pick_permit).await;
                timed_out |= row.timed_out;
                if row.ok {
                    return (engine, timed_out);
                }
            }
        }
        (Engine::Software, timed_out)
    }

    async fn run_all(&self) -> Arc<[ProbeRow]> {
        let probes = self.0.platform.probes();
        if probes.is_empty() {
            return Arc::from(Vec::new());
        }
        let encoders = {
            let _permit = self.0.permits.acquire().await.ok();
            self.0.runner.encoders(self.0.limit).await.map(Arc::new)
        };
        let mut set = JoinSet::new();
        for (index, probe) in probes.iter().copied().enumerate() {
            let inner = Arc::clone(&self.0);
            let encoders = encoders.clone();
            set.spawn(async move { (index, inner.one(probe, encoders.as_deref(), &inner.permits).await) });
        }
        let mut rows: Vec<Option<ProbeRow>> = vec![None; probes.len()];
        while let Some(done) = set.join_next().await {
            if let Ok((index, row)) = done
                && let Some(slot) = rows.get_mut(index)
            {
                *slot = Some(row);
            }
        }
        let rows: Vec<ProbeRow> = rows
            .into_iter()
            .zip(probes)
            .map(|(row, probe)| row.unwrap_or_else(|| row_of(*probe, Outcome::failed("the probe task failed"), 0)))
            .collect();
        for row in &rows {
            tracing::debug!(engine = %row.engine, codec = %row.codec, ok = row.ok, ms = row.ms, "hardware probe");
        }
        Arc::from(rows)
    }
}

impl Inner {
    async fn one(&self, probe: Probe, encoders: Option<&BTreeSet<String>>, permits: &Semaphore) -> ProbeRow {
        if encoders.is_some_and(|names| !names.contains(probe.encoder)) {
            let why = format!("encoder {} is not in this FFmpeg", probe.encoder);
            return row_of(probe, Outcome::failed(why), 0);
        }
        let Ok(_permit) = permits.acquire().await else {
            return row_of(probe, Outcome::failed("the probe pool is closed"), 0);
        };
        let started = Instant::now();
        let outcome = self.runner.run(probe.engine, probe.args(), self.limit).await;
        let ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        row_of(probe, outcome, ms)
    }
}

fn row_of(probe: Probe, outcome: Outcome, ms: u32) -> ProbeRow {
    ProbeRow {
        engine: probe.engine,
        codec: probe.codec,
        encoder: probe.encoder,
        ok: outcome.ok,
        why: outcome.why,
        ms,
        timed_out: outcome.timed_out,
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
