//! What keeps the responder from being an amplifier. A `Probe` is about 400
//! bytes and an answer with several addresses is more, to a source address
//! an attacker chose: so an answer is paid for, per source and overall, and
//! a repeated `MessageID` (a prober repeats its `Probe`, and every joined
//! interface may deliver the same datagram) is answered once.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// The bounds. The defaults are the ones `docs/DECISIONS.md` records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Answers one source address may draw in any second.
    pub per_source_per_second: usize,
    /// Answers one source address may draw in any minute.
    pub per_source_per_minute: usize,
    /// Answers sent to anyone in any second.
    pub global_per_second: usize,
    /// The largest answer, in bytes.
    pub max_answer: usize,
    /// Source addresses remembered at once.
    pub max_sources: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_source_per_second: 2,
            per_source_per_minute: 10,
            global_per_second: 50,
            max_answer: 4096,
            max_sources: 4096,
        }
    }
}

/// What the limiter decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Answer.
    Allow,
    /// This source asked too often.
    Source,
    /// The responder as a whole answered too much (or too many sources are
    /// being remembered to take another).
    Global,
}

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);

/// A sliding-window counter per source and one for everyone.
#[derive(Debug)]
pub struct RateLimiter {
    limits: Limits,
    sources: HashMap<IpAddr, VecDeque<Instant>>,
    global: VecDeque<Instant>,
}

fn recent(window: &mut VecDeque<Instant>, now: Instant, age: Duration) {
    while window.front().is_some_and(|t| now.saturating_duration_since(*t) >= age) {
        window.pop_front();
    }
}

impl RateLimiter {
    /// A limiter with `limits`.
    pub fn new(limits: Limits) -> Self {
        Self { limits, sources: HashMap::new(), global: VecDeque::new() }
    }

    /// The limits in force.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Asks to answer `source` at `now`; an `Allow` counts against both
    /// windows, a refusal against neither (a flood cannot keep itself
    /// refused by being refused).
    pub fn admit(&mut self, source: IpAddr, now: Instant) -> Verdict {
        recent(&mut self.global, now, SECOND);
        if self.global.len() >= self.limits.global_per_second {
            return Verdict::Global;
        }
        if !self.sources.contains_key(&source) && self.sources.len() >= self.limits.max_sources {
            self.sources.retain(|_, w| w.back().is_some_and(|t| now.saturating_duration_since(*t) < MINUTE));
            if self.sources.len() >= self.limits.max_sources {
                return Verdict::Global;
            }
        }
        let window = self.sources.entry(source).or_default();
        recent(window, now, MINUTE);
        let last_second = window.iter().filter(|t| now.saturating_duration_since(**t) < SECOND).count();
        if last_second >= self.limits.per_source_per_second || window.len() >= self.limits.per_source_per_minute {
            return Verdict::Source;
        }
        window.push_back(now);
        self.global.push_back(now);
        Verdict::Allow
    }

    /// Sources currently remembered.
    pub fn tracked(&self) -> usize {
        self.sources.len()
    }
}

/// How many `(source, MessageID)` pairs are remembered, and for how long.
const REMEMBERED: usize = 256;
const REMEMBER_FOR: Duration = Duration::from_secs(10);

/// The recent `MessageID`s, so that a `Probe` repeated or delivered by two
/// interfaces is answered once.
#[derive(Debug, Default)]
pub struct Recent {
    seen: VecDeque<(IpAddr, String, Instant)>,
}

impl Recent {
    /// Records `(source, message_id)` and says whether it was already there.
    pub fn repeated(&mut self, source: IpAddr, message_id: &str, now: Instant) -> bool {
        while self.seen.front().is_some_and(|(_, _, t)| now.saturating_duration_since(*t) >= REMEMBER_FOR) {
            self.seen.pop_front();
        }
        if self.seen.iter().any(|(s, id, _)| *s == source && id == message_id) {
            return true;
        }
        if self.seen.len() >= REMEMBERED {
            self.seen.pop_front();
        }
        self.seen.push_back((source, message_id.to_owned(), now));
        false
    }
}

#[cfg(test)]
#[path = "limiter_tests.rs"]
mod tests;
