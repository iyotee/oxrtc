//! What a page is made of: families, series, values and fixed-bucket
//! histograms.

/// The type a family declares (`# TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A value that only grows. OpenMetrics wants the name to end in
    /// `_total`; a counter whose name does not is written as `unknown`
    /// there.
    Counter,
    /// A value that goes both ways.
    Gauge,
    /// Fixed buckets with a sum and a count.
    Histogram,
    /// No type claimed (MediaMTX's names under OpenMetrics).
    Unknown,
}

impl Kind {
    /// The word `# TYPE` carries.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
            Self::Histogram => "histogram",
            Self::Unknown => "unknown",
        }
    }
}

/// One sample's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A whole number, written as it is.
    Int(u64),
    /// A float, written shortest-first; `NaN` and the infinities as the
    /// formats spell them.
    Float(f64),
    /// A histogram's buckets, sum and count.
    Histogram(Histogram),
}

/// One labelled sample (or one histogram) of a family.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// Label name and cleaned value, in the order they are written.
    pub labels: Vec<(String, String)>,
    /// The value.
    pub value: Value,
    /// OpenMetrics' `_created` (Unix seconds) of a counter, when known.
    pub created: Option<f64>,
}

/// All the series of one metric name, written together.
#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    /// The name as `Counter`s spell it, `_total` included.
    pub name: String,
    /// The `# HELP` text, cleaned and cut.
    pub help: String,
    /// The declared type.
    pub kind: Kind,
    /// MediaMTX's names are untyped samples there: under OpenMetrics the
    /// family is written as `unknown` whatever `kind` says.
    pub untyped_in_openmetrics: bool,
    /// Comment lines (without the `# `) written before the family, as
    /// MediaMTX's section titles. Dropped under OpenMetrics, which has no
    /// free comments.
    pub section: Vec<String>,
    /// The samples.
    pub series: Vec<Series>,
}

/// Most bucket bounds of one histogram.
pub const MAX_BUCKETS: usize = 64;

/// Fixed-bucket histogram: the counts per bucket (not cumulative), the sum.
#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    bounds: Vec<f64>,
    counts: Vec<u64>,
    sum: f64,
}

impl Histogram {
    /// A histogram with the bucket upper bounds `bounds` (finite, strictly
    /// increasing, at most [`MAX_BUCKETS`]; the `+Inf` bucket is implicit).
    /// `None` when the bounds are not like that.
    #[must_use]
    pub fn new(bounds: &[f64]) -> Option<Self> {
        let ok = bounds.len() <= MAX_BUCKETS
            && bounds.iter().all(|b| b.is_finite())
            && bounds.windows(2).all(|w| matches!(w, [a, b] if a < b));
        ok.then(|| Self { bounds: bounds.to_vec(), counts: vec![0; bounds.len() + 1], sum: 0.0 })
    }

    /// A histogram read back from counts taken elsewhere (`counts` has one
    /// more entry than `bounds`: the `+Inf` bucket). `None` for bad bounds
    /// or a wrong length.
    #[must_use]
    pub fn from_parts(bounds: &[f64], counts: &[u64], sum: f64) -> Option<Self> {
        let mut h = Self::new(bounds)?;
        (counts.len() == h.counts.len()).then(|| {
            h.counts.copy_from_slice(counts);
            h.sum = sum;
            h
        })
    }

    /// Counts one observation (a `NaN` is ignored).
    pub fn observe(&mut self, value: f64) {
        if value.is_nan() {
            return;
        }
        let at = self.bounds.partition_point(|b| *b < value);
        if let Some(slot) = self.counts.get_mut(at) {
            *slot = slot.saturating_add(1);
        }
        self.sum += value;
    }

    /// The upper bounds.
    #[must_use]
    pub fn bounds(&self) -> &[f64] {
        &self.bounds
    }

    /// The count of each bucket, not cumulative, `+Inf` last.
    #[must_use]
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }

    /// The sum of the observations.
    #[must_use]
    pub const fn sum(&self) -> f64 {
        self.sum
    }

    /// The number of observations.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.counts.iter().fold(0, |a, c| a.saturating_add(*c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observations_land_in_the_bucket_whose_bound_they_do_not_exceed() {
        let mut h = Histogram::new(&[0.1, 1.0]).expect("bounds");
        for v in [0.05, 0.1, 0.5, 1.0, 2.0, f64::NAN] {
            h.observe(v);
        }
        assert_eq!(h.counts(), &[2, 2, 1]);
        assert_eq!(h.count(), 5);
        assert!((h.sum() - 3.65).abs() < 1e-9);
    }

    #[test]
    fn bad_bounds_are_refused() {
        assert!(Histogram::new(&[1.0, 1.0]).is_none());
        assert!(Histogram::new(&[2.0, 1.0]).is_none());
        assert!(Histogram::new(&[f64::NAN]).is_none());
        assert!(Histogram::new(&[f64::INFINITY]).is_none());
        assert!(Histogram::new(&[]).is_some());
        let many: Vec<f64> = (0..=MAX_BUCKETS).map(|i| f64::from(i as u32)).collect();
        assert!(Histogram::new(&many).is_none());
        assert!(Histogram::new(many.get(..MAX_BUCKETS).unwrap_or_default()).is_some());
    }

    #[test]
    fn from_parts_checks_the_length() {
        assert!(Histogram::from_parts(&[1.0], &[1, 2], 3.0).is_some());
        assert!(Histogram::from_parts(&[1.0], &[1], 3.0).is_none());
    }
}
