//! The page being built: families in the order they first appear, a series
//! cap, and the checks that keep what is written valid.
//!
//! Nothing here fails at run time: a collector that names a metric badly,
//! repeats a label set or goes past the cap loses that one series, and the
//! loss is counted (`oxrtc_metrics_series_dropped`, `..._rejected`) so a
//! scrape never breaks because of what one collector did.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::model::{Family, Histogram, Kind, Series, Value};
use crate::name::{MAX_HELP, MAX_LABEL_VALUE, MAX_LABELS, clean, is_label_name, is_metric_name};

/// Series a page holds unless told otherwise.
pub const DEFAULT_MAX_SERIES: usize = 20_000;
/// The largest value `max_series` may take.
pub const HARD_MAX_SERIES: usize = 200_000;

/// What was asked of a page and not done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Losses {
    /// Series refused because the page was full.
    pub dropped: u64,
    /// Series refused for a bad name, a repeated label set or a value that
    /// cannot be written.
    pub rejected: u64,
}

/// A page under construction.
#[derive(Debug)]
pub struct Builder {
    max_series: usize,
    families: Vec<Family>,
    index: HashMap<String, usize>,
    seen: HashSet<u64>,
    series: usize,
    losses: Losses,
    section: Vec<String>,
    compat: bool,
}

impl Builder {
    /// A page of at most `max_series` series (1 to [`HARD_MAX_SERIES`]).
    #[must_use]
    pub fn new(max_series: usize) -> Self {
        Self {
            max_series: max_series.clamp(1, HARD_MAX_SERIES),
            families: Vec::new(),
            index: HashMap::new(),
            seen: HashSet::new(),
            series: 0,
            losses: Losses::default(),
            section: Vec::new(),
            compat: false,
        }
    }

    /// Comment lines written before the next family that is *new*.
    pub fn section(&mut self, lines: &[&str]) {
        self.section = lines.iter().map(|l| (*l).to_owned()).collect();
    }

    /// While `true`, the families added are MediaMTX's (untyped under
    /// OpenMetrics).
    pub const fn compat(&mut self, on: bool) {
        self.compat = on;
    }

    /// A counter holding a whole number.
    pub fn counter(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: u64) {
        self.add(name, help, Kind::Counter, labels, Value::Int(value), None);
    }

    /// A counter that has existed since `created` (Unix seconds).
    pub fn counter_since(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: u64, created: f64) {
        self.add(name, help, Kind::Counter, labels, Value::Int(value), Some(created));
    }

    /// A counter holding a float (seconds spent, say).
    pub fn counter_f(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: f64) {
        self.add(name, help, Kind::Counter, labels, Value::Float(value), None);
    }

    /// A gauge holding a whole number.
    pub fn gauge(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: u64) {
        self.add(name, help, Kind::Gauge, labels, Value::Int(value), None);
    }

    /// A gauge holding a float.
    pub fn gauge_f(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: f64) {
        self.add(name, help, Kind::Gauge, labels, Value::Float(value), None);
    }

    /// A histogram.
    pub fn histogram(&mut self, name: &str, help: &str, labels: &[(&str, &str)], histogram: &Histogram) {
        let value = Value::Histogram(histogram.clone());
        self.add(name, help, Kind::Histogram, labels, value, None);
    }

    /// Any series. The first call that names a family fixes its type and
    /// help; a later call with another type is rejected.
    pub fn add(
        &mut self,
        name: &str,
        help: &str,
        kind: Kind,
        labels: &[(&str, &str)],
        value: Value,
        created: Option<f64>,
    ) {
        if !self.acceptable(name, kind, labels, &value) {
            self.losses.rejected += 1;
            return;
        }
        let key = identity(name, labels);
        if self.seen.contains(&key) {
            self.losses.rejected += 1;
            return;
        }
        if self.series >= self.max_series {
            self.losses.dropped += 1;
            return;
        }
        let at = match self.index.get(name) {
            Some(at) => *at,
            None => self.new_family(name, help, kind),
        };
        let Some(family) = self.families.get_mut(at) else {
            return;
        };
        if family.kind != kind {
            self.losses.rejected += 1;
            return;
        }
        self.seen.insert(key);
        self.series += 1;
        family.series.push(Series {
            labels: labels.iter().map(|(k, v)| ((*k).to_owned(), clean(v, MAX_LABEL_VALUE).into_owned())).collect(),
            value,
            created: created.filter(|c| c.is_finite() && *c >= 0.0),
        });
    }

    fn acceptable(&self, name: &str, kind: Kind, labels: &[(&str, &str)], value: &Value) -> bool {
        let value_ok = match (kind, value) {
            (Kind::Histogram, Value::Histogram(_)) => true,
            (Kind::Histogram, _) | (_, Value::Histogram(_)) => false,
            (Kind::Counter, Value::Float(f)) => f.is_finite() && *f >= 0.0,
            _ => true,
        };
        let labels_ok = labels.len() <= MAX_LABELS
            && labels.iter().all(|(k, _)| is_label_name(k) && !(kind == Kind::Histogram && *k == "le"))
            && labels.iter().enumerate().all(|(i, (k, _))| labels.iter().skip(i + 1).all(|(o, _)| o != k));
        value_ok && labels_ok && is_metric_name(name)
    }

    fn new_family(&mut self, name: &str, help: &str, kind: Kind) -> usize {
        let at = self.families.len();
        self.families.push(Family {
            name: name.to_owned(),
            help: clean(help, MAX_HELP).into_owned(),
            kind,
            untyped_in_openmetrics: self.compat,
            section: std::mem::take(&mut self.section),
            series: Vec::new(),
        });
        self.index.insert(name.to_owned(), at);
        at
    }

    /// Series held so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.series
    }

    /// Whether no series was added.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.series == 0
    }

    /// What has been refused so far.
    #[must_use]
    pub const fn losses(&self) -> Losses {
        self.losses
    }

    /// Adds the two numbers that say what this page lost
    /// (`oxrtc_metrics_series_dropped`, `oxrtc_metrics_series_rejected`),
    /// outside the cap.
    pub fn account_for_losses(&mut self) {
        let losses = self.losses;
        let room = self.max_series;
        self.max_series = usize::MAX;
        self.compat = false;
        self.gauge(
            "oxrtc_metrics_series_dropped",
            "Series left out of this page because it was full (metrics.max_series).",
            &[],
            losses.dropped,
        );
        self.gauge(
            "oxrtc_metrics_series_rejected",
            "Series left out of this page for a bad name, a repeated label set or an unwritable value.",
            &[],
            losses.rejected,
        );
        self.max_series = room;
    }

    /// The finished page.
    #[must_use]
    pub fn finish(self) -> Page {
        Page { families: self.families, losses: self.losses }
    }
}

/// A finished page, ready to be written in either format.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// The families, in the order they appeared.
    pub families: Vec<Family>,
    /// What was refused while it was built.
    pub losses: Losses,
}

fn identity(name: &str, labels: &[(&str, &str)]) -> u64 {
    // A repeated label set is detected by a 64-bit hash: a collision (about
    // 2^-64 per pair) drops one genuine series, counted as rejected.
    let mut sorted: Vec<&(&str, &str)> = labels.iter().collect();
    sorted.sort_unstable();
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    for (k, v) in sorted {
        k.hash(&mut h);
        clean(v, MAX_LABEL_VALUE).hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
#[path = "builder_tests.rs"]
mod tests;
