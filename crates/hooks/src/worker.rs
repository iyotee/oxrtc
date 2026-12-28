//! The task of one endpoint: it takes events out of the queue, sends them
//! through the transport at most `concurrency` at a time, and turns each answer
//! into a retry, a success or a drop. It never touches the media path: the
//! emitters only push into the queue and wake it.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::deliver::{Item, prepare};
use crate::engine::{EndpointRuntime, Shared, unix_ms};
use crate::event::ServerInfo;
use crate::guard::Transition;
use crate::queue::Claim;
use crate::retry::{Failure, Verdict, backoff, classify};
use crate::scrub::scrub_excerpt;
use crate::stats::{AttemptUpdate, DropReason, Outcome};
use crate::transport::{HookReply, TransportError};

/// What a request task hands back.
struct Done {
    tokens: Vec<u64>,
    ids: Vec<String>,
    result: Result<HookReply, TransportError>,
    latency: Duration,
    needles: Vec<String>,
}

pub(crate) fn unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl EndpointRuntime {
    /// The loop of one endpoint; ends when `stop` changes.
    pub(crate) async fn run(self: Arc<Self>, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
        let mut tasks: JoinSet<Done> = JoinSet::new();
        loop {
            let now = Instant::now();
            self.expire(now);
            let batch_wake = self.dispatch(now, &shared, &mut tasks);
            self.publish_depth(tasks.len());
            let wake = [self.next_wake(now), batch_wake].into_iter().flatten().min();
            let sleep = async {
                match wake {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Ok(done) = done {
                        self.finish(done, Instant::now());
                    }
                }
                () = self.wake.notified() => {}
                () = sleep => {}
            }
        }
        tasks.abort_all();
        let (waiting, flying) = self.lock_queue().clear();
        self.stats.dropped(DropReason::Shutdown, u64::try_from(waiting + flying).unwrap_or(u64::MAX));
        self.publish_depth(0);
    }

    fn publish_depth(&self, in_flight: usize) {
        let queued = self.lock_queue().len().saturating_sub(in_flight);
        self.stats.depth(queued, in_flight);
    }

    fn expire(&self, now: Instant) {
        let gone = self.lock_queue().expire(now);
        if gone.is_empty() {
            return;
        }
        for event in &gone {
            self.stats.mark_dropped(&event.id, DropReason::Expired);
        }
        let count = u64::try_from(gone.len()).unwrap_or(u64::MAX);
        self.stats.dropped(DropReason::Expired, count);
        self.warn_dropped(now, "expired", count);
    }

    /// The next instant a retry, an expiry or a probe is due.
    fn next_wake(&self, now: Instant) -> Option<Instant> {
        let queue = self.lock_queue().next_wake(now);
        let probe = self.lock_breaker().next_probe().filter(|at| *at > now);
        [queue, probe].into_iter().flatten().min()
    }

    /// Starts the requests the queue, the concurrency and the breaker allow.
    /// Returns when a partial batch is due.
    fn dispatch(&self, now: Instant, shared: &Arc<Shared>, tasks: &mut JoinSet<Done>) -> Option<Instant> {
        let concurrency = usize::try_from(self.endpoint.concurrency).unwrap_or(1);
        let allowance = self.lock_breaker().allowance(now, concurrency, tasks.len());
        let mut batch_due = None;
        for _ in 0..allowance {
            let claims = match self.endpoint.batch {
                Some(batch) => {
                    let max = usize::try_from(batch.max).unwrap_or(1);
                    let mut queue = self.lock_queue();
                    let claims = queue.claim(now, max, true);
                    let oldest = claims.iter().map(|c| c.queued.enqueued).min();
                    let wait = Duration::from_millis(u64::from(batch.wait_ms));
                    let ready = claims.len() >= max
                        || shared.is_draining()
                        || oldest.is_some_and(|at| now.saturating_duration_since(at) >= wait);
                    if !ready && let Some(at) = oldest {
                        let tokens: Vec<u64> = claims.iter().map(|c| c.token).collect();
                        queue.release(&tokens, now);
                        batch_due = Some(at + wait);
                        break;
                    }
                    claims
                }
                None => self.lock_queue().claim(now, 1, false),
            };
            if claims.is_empty() {
                break;
            }
            self.spawn(claims, shared, tasks, now);
        }
        batch_due
    }

    fn spawn(&self, claims: Vec<Claim>, shared: &Arc<Shared>, tasks: &mut JoinSet<Done>, now: Instant) {
        let items: Vec<Item<'_>> = claims
            .iter()
            .map(|c| Item { event: &c.queued.event, groups: c.queued.groups.as_slice(), failed: c.queued.failed })
            .collect();
        let server = ServerInfo { name: &shared.server_name, version: &shared.version };
        let tokens: Vec<u64> = claims.iter().map(|c| c.token).collect();
        let ids: Vec<String> = claims.iter().map(|c| c.queued.event.id.clone()).collect();
        let prepared = match prepare(&self.endpoint, &self.env, server, shared.factory.boot_id(), &items, unix_secs()) {
            Ok(prepared) => prepared,
            Err(_) => {
                // The address a template made is not one: nothing can be sent.
                let result = Err(TransportError::Invalid("the address".into()));
                self.finish(Done { tokens, ids, result, latency: Duration::ZERO, needles: Vec::new() }, now);
                return;
            }
        };
        self.lock_breaker().started();
        let (transport, name, global) =
            (shared.transport.clone(), self.endpoint.name.clone(), shared.in_flight.clone());
        let mut needles = prepared.needles;
        needles.extend(self.env.values.iter().cloned());
        tasks.spawn(async move {
            let _permit = global.acquire_owned().await.ok();
            let started = Instant::now();
            let result = transport.send(&name, prepared.request).await;
            Done { tokens, ids, result, latency: started.elapsed(), needles }
        });
    }

    /// An answer came back.
    fn finish(&self, done: Done, now: Instant) {
        let verdict = classify(&done.result, unix_secs());
        let needles: Vec<&str> = done.needles.iter().map(String::as_str).collect();
        let (status, excerpt) = match &done.result {
            Ok(reply) => (Some(reply.status), Some(scrub_excerpt(&reply.excerpt, &needles)).filter(|t| !t.is_empty())),
            Err(_) => (None, None),
        };
        let class = match verdict {
            Verdict::Delivered => None,
            Verdict::Retry { why, .. } | Verdict::Final(why) => Some(why.name()),
        };
        let update = AttemptUpdate {
            status,
            error_class: class,
            latency_ms: u64::try_from(done.latency.as_millis()).unwrap_or(u64::MAX),
            excerpt,
        };
        let now_ms = unix_ms();
        let retries = self.endpoint.retries;
        for (token, id) in done.tokens.iter().zip(&done.ids) {
            match verdict {
                Verdict::Delivered => {
                    self.lock_queue().complete(*token);
                    self.stats.attempt(id, Outcome::Delivered, &update, now_ms);
                }
                Verdict::Final(why) => {
                    self.lock_queue().complete(*token);
                    self.stats.attempt(id, Outcome::Failed, &update, now_ms);
                    self.warn_failed(now, why);
                }
                Verdict::Retry { why, hint } => {
                    let given_up = self.lock_queue().retry_or_give_up(*token, retries, |failed| {
                        let mut wait = backoff(failed, self.endpoint.retry_max_ms, fastrand::f64());
                        if let Some(hint) = hint {
                            wait = wait.max(hint.min(Duration::from_millis(u64::from(self.endpoint.retry_max_ms))));
                        }
                        now + wait
                    });
                    let outcome = if given_up { Outcome::Failed } else { Outcome::Retried };
                    self.stats.attempt(id, outcome, &update, now_ms);
                    if given_up {
                        self.warn_failed(now, why);
                    }
                }
            }
        }
        let transition = {
            let mut breaker = self.lock_breaker();
            match verdict {
                Verdict::Delivered | Verdict::Final(_) => breaker.success(),
                Verdict::Retry { .. } => breaker.failure(now),
            }
        };
        match transition {
            Some(Transition::Suspect) => {
                self.stats.suspect(true);
                tracing::warn!(endpoint = %self.endpoint.name, "endpoint failing: one request at a time until one succeeds");
            }
            Some(Transition::Recovered) => {
                self.stats.suspect(false);
                tracing::info!(endpoint = %self.endpoint.name, "endpoint answers again");
            }
            None => {}
        }
        self.wake.notify_one();
    }

    fn warn_failed(&self, now: Instant, why: Failure) {
        if self.warn_due(now) {
            tracing::warn!(endpoint = %self.endpoint.name, class = %why.name(), "an event was given up on");
        }
    }

    fn warn_dropped(&self, now: Instant, reason: &str, count: u64) {
        if self.warn_due(now) {
            tracing::warn!(endpoint = %self.endpoint.name, reason, count, "events were dropped");
        }
    }
}
