//! What an XProtect session does after the answer is given (F29 WH3): it is
//! ended at the gateway, its token is renewed before it ends (a session dies
//! with its token), and ICE candidates are exchanged through the gateway
//! beside the SDPs (go2rtc exchanges none: the complete SDPs carry them).

use std::collections::HashSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use oxrtc_core::{CancellationToken, LocalCandidate, LocalCandidates, MAX_CANDIDATES_PER_SESSION, PeerError};
use tokio::time::{Instant, sleep_until, timeout};
use tracing::debug;

use super::dialect::{CLOSE_BOUND, DialectSession};
use super::milestone_api::{Api, Verb};
use super::milestone_wire::{CANDIDATES_PATH, candidate_post, parse_candidates, token_patch};
use super::whep_wire::refusal;

/// How often the gateway is asked for the server's candidates.
pub const POLL_EVERY: Duration = Duration::from_millis(250);
/// Failures in a row after which candidates are no longer exchanged.
pub const MAX_ERRORS: u32 = 3;
/// How long after a failed renewal the next try is made.
pub const RENEW_RETRY: Duration = Duration::from_secs(30);

/// A session opened at the gateway.
pub struct Remote {
    pub api: Arc<Api>,
    pub id: String,
}

impl Remote {
    fn path(&self) -> String {
        Api::session_path(&self.id)
    }

    /// Ends the session at the gateway. XProtect's documentation names no
    /// `DELETE`, so `404`, `405` and `501` mean it has none, and nothing else
    /// is an error for a caller that has nothing left to do about it.
    pub async fn delete(&self) {
        match self.api.call(Verb::Delete, &self.path(), None, "the end of the session").await {
            Ok(response) if matches!(response.status, 200 | 202 | 204 | 404 | 405 | 501) => {}
            Ok(response) => debug!(status = response.status, "the gateway did not take the DELETE of the session"),
            Err(error) => debug!(%error, "the DELETE of the session failed"),
        }
    }

    /// Ends it within [`CLOSE_BOUND`].
    pub async fn delete_bounded(&self) {
        let _ = timeout(CLOSE_BOUND, self.delete()).await;
    }
}

/// Ends the session of an exchange that is dropped or fails before it was
/// handed over.
pub struct Unfinished(pub Option<Arc<Remote>>);

impl Unfinished {
    pub fn finish(&mut self) -> Option<Arc<Remote>> {
        self.0.take()
    }

    pub async fn delete_now(&mut self) {
        if let Some(remote) = self.0.take() {
            remote.delete_bounded().await;
        }
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(remote) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move { remote.delete_bounded().await });
        }
    }
}

/// Replaces the token before it ends and gives the session the new one. A
/// renewal the gateway or the network did not take (no answer, `429`, `5xx`)
/// is tried again after [`Api::retry_after`]; one the gateway refuses waits
/// for the next renewal, so that a gateway with no such `PATCH` is not logged
/// into over and over.
pub async fn keep_token(remote: Arc<Remote>, stop: CancellationToken) {
    let mut retry = None;
    loop {
        let due = retry.take().or_else(|| remote.api.renew_at()).unwrap_or_else(|| Instant::now() + RENEW_RETRY);
        tokio::select! {
            () = stop.cancelled() => return,
            () = sleep_until(due) => {}
        }
        let renewed = async {
            let token = remote.api.renew().await?;
            let response = remote
                .api
                .call(Verb::Patch, &remote.path(), Some(&token_patch(&token)), "the renewal of the token")
                .await?;
            if response.status / 100 == 2 { Ok(()) } else { Err(refusal(response.status, "the renewal of the token")) }
        };
        if let Err(error) = renewed.await {
            debug!(%error, "the token of the session could not be renewed");
            if matches!(error, PeerError::Unreachable(_) | PeerError::Busy(_)) {
                retry = Some(Instant::now() + remote.api.retry_after());
            }
        }
    }
}

/// Exchanges candidates with the gateway for `window` after the answer, or
/// until the session is gone, the gateway has no such endpoint, or three
/// calls in a row fail.
pub async fn exchange_candidates(
    remote: Arc<Remote>,
    session: Weak<dyn DialectSession>,
    mut local: LocalCandidates,
    answer: String,
    mid: String,
    window: Duration,
    stop: CancellationToken,
) {
    let path = format!("{CANDIDATES_PATH}/{}", remote.id);
    let (mut seen, mut sent): (HashSet<String>, usize) = (HashSet::new(), 0);
    let (mut errors, mut polling, mut posting) = (0u32, true, true);
    let end = Instant::now() + window;
    let mut tick = tokio::time::interval(POLL_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while (polling || posting) && errors < MAX_ERRORS {
        tokio::select! {
            biased;
            () = stop.cancelled() => return,
            () = sleep_until(end) => return,
            next = local.recv(), if posting => match next {
                None => posting = false,
                Some(LocalCandidate::End) => {}
                Some(LocalCandidate::Line(line)) if answer.contains(&line) || sent >= MAX_CANDIDATES_PER_SESSION => {}
                Some(LocalCandidate::Line(line)) => {
                    sent += 1;
                    match remote.api.call(Verb::Post, &path, Some(&candidate_post(&line, &mid)), "a local candidate").await {
                        Ok(r) if r.status / 100 == 2 => errors = 0,
                        Ok(r) if matches!(r.status, 405 | 501) => posting = false,
                        _ => errors += 1,
                    }
                }
            },
            _ = tick.tick(), if polling => {
                match remote.api.call(Verb::Get, &path, None, "the server's candidates").await {
                    Ok(r) if r.status / 100 == 2 => {
                        errors = 0;
                        for line in parse_candidates(&r.body) {
                            if seen.len() >= MAX_CANDIDATES_PER_SESSION || !seen.insert(line.clone()) {
                                continue;
                            }
                            let Some(session) = session.upgrade() else { return };
                            if let Err(error) = session.peer().remote_candidate(&line) {
                                debug!(%error, "a candidate of the gateway was not taken");
                            }
                        }
                    }
                    Ok(r) if matches!(r.status, 405 | 501) => polling = false,
                    _ => errors += 1,
                }
            }
        }
    }
}
