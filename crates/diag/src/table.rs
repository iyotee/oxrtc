//! A bounded table of span paths and their accumulated busy time.
//!
//! A path is the chain of [`PROF_TARGET`](oxrtc_core::prof::PROF_TARGET) span
//! names from the root to the leaf, as `prof_span!` sites nest; it never
//! allocates a string (each component is the `&'static str` the call site
//! gave).

use std::collections::HashMap;

/// Largest number of distinct span paths one table keeps before folding the
/// rest into the shared [`OVERFLOW_PATH`] entry.
pub const MAX_PATHS: usize = 4096;

/// The path a sample is counted under once [`MAX_PATHS`] is reached: never
/// silently dropped, always counted somewhere.
pub const OVERFLOW_PATH: &str = "<overflow>";

/// One span path's accumulated cost.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Total time this path's spans were entered, in nanoseconds.
    pub busy_nanos: u64,
    /// Number of times this path's span closed.
    pub count: u64,
}

impl Entry {
    fn add(&mut self, other: Entry) {
        self.busy_nanos = self.busy_nanos.saturating_add(other.busy_nanos);
        self.count = self.count.saturating_add(other.count);
    }

    fn add_busy(&mut self, busy_nanos: u64) {
        self.busy_nanos = self.busy_nanos.saturating_add(busy_nanos);
        self.count = self.count.saturating_add(1);
    }
}

/// One path of a [`SpanTable`], as [`SpanTable::rows`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    /// The span names from the root to this span.
    pub path: &'a [&'static str],
    /// Time spent in this path itself, children excluded.
    pub self_nanos: u64,
    /// Time this path's spans were entered, children included.
    pub total_nanos: u64,
    /// Number of spans of this path that closed.
    pub count: u64,
}

/// A bounded table of span paths. Each distinct path gets its own entry
/// until [`MAX_PATHS`] is reached; a path seen for the first time after that
/// is folded into [`Self::overflow`], counted, never lost.
#[derive(Debug, Default, Clone)]
pub struct SpanTable {
    paths: HashMap<Vec<&'static str>, Entry>,
    overflow: Entry,
    /// The most distinct paths this table keeps: [`MAX_PATHS`] unless made
    /// by [`Self::with_limit`].
    limit: Option<usize>,
}

impl SpanTable {
    /// An empty table that keeps at most `limit` distinct paths (a native
    /// sampler's stacks are many more than the span sites of the source).
    pub fn with_limit(limit: usize) -> Self {
        Self { limit: Some(limit), ..Self::default() }
    }

    fn max_paths(&self) -> usize {
        self.limit.unwrap_or(MAX_PATHS)
    }

    /// Adds one closed span of `busy_nanos` under `path` (root first, leaf
    /// last).
    pub fn record(&mut self, path: &[&'static str], busy_nanos: u64) {
        if let Some(entry) = self.paths.get_mut(path) {
            entry.add_busy(busy_nanos);
            return;
        }
        if self.paths.len() < self.max_paths() {
            let mut entry = Entry::default();
            entry.add_busy(busy_nanos);
            self.paths.insert(path.to_vec(), entry);
        } else {
            self.overflow.add_busy(busy_nanos);
        }
    }

    /// Adds `samples` samples of `busy_nanos` in all, taken with `stack`
    /// (root first, leaf last) as the whole stack, to the stack and to every
    /// one of its prefixes: an entry is inclusive of its children (see
    /// [`Self::rows`]), and a sampler only knows the leaf. A stack whose
    /// deeper prefixes no longer fit a full table is cut at the deepest one
    /// that fits (its time shows as that path's own); one that fits not even
    /// its first frame counts under the overflow bucket.
    pub fn record_stack(&mut self, stack: &[&'static str], busy_nanos: u64, samples: u64) {
        let add = Entry { busy_nanos, count: samples };
        let mut kept = false;
        for depth in 1..=stack.len() {
            let Some(prefix) = stack.get(..depth) else { break };
            if let Some(entry) = self.paths.get_mut(prefix) {
                entry.add(add);
            } else if self.paths.len() < self.max_paths() {
                self.paths.insert(prefix.to_vec(), add);
            } else {
                break;
            }
            kept = true;
        }
        if !kept {
            self.overflow.add(add);
        }
    }

    /// Folds `other` into `self`, respecting [`MAX_PATHS`]: a path already
    /// bounded by the cap on one side folds into the overflow of the other
    /// rather than growing past it.
    pub fn merge(&mut self, other: Self) {
        for (path, entry) in other.paths {
            if let Some(existing) = self.paths.get_mut(&path) {
                existing.add(entry);
            } else if self.paths.len() < self.max_paths() {
                self.paths.insert(path, entry);
            } else {
                self.overflow.add(entry);
            }
        }
        self.overflow.add(other.overflow);
    }

    /// Every distinct path with its own time and its total, sorted by path
    /// so every renderer prints the same text for the same data.
    ///
    /// A [`Entry::busy_nanos`] is inclusive: a span stays entered while its
    /// children run. A flame graph and pprof's `flat` column want the
    /// time spent in a path and nowhere deeper, so `self_nanos` is the total
    /// less the totals of the direct child paths (never below zero: a child
    /// that outlives its parent, or one folded into the overflow bucket,
    /// cannot make a path negative).
    pub fn rows(&self) -> Vec<Row<'_>> {
        let mut children: HashMap<&[&'static str], u64> = HashMap::new();
        for (path, entry) in &self.paths {
            if let Some((_, parent)) = path.split_last() {
                let slot = children.entry(parent).or_insert(0);
                *slot = slot.saturating_add(entry.busy_nanos);
            }
        }
        let mut rows: Vec<Row<'_>> = self
            .paths
            .iter()
            .map(|(path, entry)| Row {
                path: path.as_slice(),
                self_nanos: entry.busy_nanos.saturating_sub(children.get(path.as_slice()).copied().unwrap_or(0)),
                total_nanos: entry.busy_nanos,
                count: entry.count,
            })
            .collect();
        rows.sort_by(|a, b| a.path.cmp(b.path));
        rows
    }

    /// Every distinct path and its entry, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&[&'static str], Entry)> + '_ {
        self.paths.iter().map(|(path, entry)| (path.as_slice(), *entry))
    }

    /// The number of distinct paths held (at most [`MAX_PATHS`]).
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    /// Whether the table holds no path and no overflow sample.
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.overflow.count == 0
    }

    /// What folded into [`OVERFLOW_PATH`] because [`MAX_PATHS`] was already
    /// reached.
    pub fn overflow(&self) -> Entry {
        self.overflow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_merges_by_path() {
        let mut table = SpanTable::default();
        table.record(&["a", "b"], 100);
        table.record(&["a", "b"], 50);
        table.record(&["a", "c"], 10);
        assert_eq!(table.len(), 2);
        let entry = table.iter().find(|(p, _)| *p == ["a", "b"]).map(|(_, e)| e).unwrap_or_default();
        assert_eq!(entry, Entry { busy_nanos: 150, count: 2 });
    }

    #[test]
    fn rows_subtract_the_direct_children_and_sort_by_path() {
        let mut table = SpanTable::default();
        table.record(&["a"], 100);
        table.record(&["a", "b"], 60);
        table.record(&["a", "b", "c"], 25);
        table.record(&["a", "d"], 10);
        let rows = table.rows();
        let got: Vec<(String, u64, u64)> =
            rows.iter().map(|r| (r.path.join(";"), r.self_nanos, r.total_nanos)).collect();
        assert_eq!(
            got,
            vec![
                ("a".to_string(), 30, 100),
                ("a;b".to_string(), 35, 60),
                ("a;b;c".to_string(), 25, 25),
                ("a;d".to_string(), 10, 10)
            ]
        );
    }

    #[test]
    fn a_child_longer_than_its_parent_never_makes_a_negative_self_time() {
        let mut table = SpanTable::default();
        table.record(&["p"], 10);
        table.record(&["p", "c"], 50);
        let rows = table.rows();
        assert_eq!(rows.first().map(|r| r.self_nanos), Some(0));
    }

    #[test]
    fn the_4097th_distinct_path_overflows() {
        let mut table = SpanTable::default();
        for i in 0..MAX_PATHS {
            // A distinct path per i: static strings leaked once for the
            // test, which never runs this many times outside it.
            let name: &'static str = Box::leak(i.to_string().into_boxed_str());
            table.record(&[name], 1);
        }
        assert_eq!(table.len(), MAX_PATHS);
        assert_eq!(table.overflow().count, 0);
        table.record(&["one-more-distinct-path"], 7);
        assert_eq!(table.len(), MAX_PATHS, "the cap is never exceeded");
        assert_eq!(table.overflow(), Entry { busy_nanos: 7, count: 1 });
    }

    #[test]
    fn a_stack_is_recorded_on_every_prefix_so_that_rows_give_each_its_own_time() {
        let mut table = SpanTable::with_limit(8);
        table.record_stack(&["t", "a", "b"], 30, 3);
        table.record_stack(&["t", "a"], 10, 1);
        let got: Vec<(String, u64, u64)> =
            table.rows().iter().map(|r| (r.path.join(";"), r.self_nanos, r.total_nanos)).collect();
        assert_eq!(got, vec![("t".to_string(), 0, 40), ("t;a".to_string(), 10, 40), ("t;a;b".to_string(), 30, 30)]);
    }

    #[test]
    fn a_stack_that_no_longer_fits_is_cut_at_its_deepest_prefix_or_overflows() {
        let mut table = SpanTable::with_limit(2);
        table.record_stack(&["t", "a", "b"], 5, 1);
        assert_eq!(table.len(), 2, "the limit holds");
        let rows = table.rows();
        assert_eq!(rows.iter().find(|r| r.path == ["t", "a"]).map(|r| r.self_nanos), Some(5));
        table.record_stack(&["other"], 7, 1);
        assert_eq!(table.overflow(), Entry { busy_nanos: 7, count: 1 });
    }

    #[test]
    fn merge_keeps_every_path_within_the_cap() {
        let mut a = SpanTable::default();
        a.record(&["x"], 1);
        let mut b = SpanTable::default();
        b.record(&["x"], 2);
        b.record(&["y"], 3);
        a.merge(b);
        assert_eq!(a.len(), 2);
        let x = a.iter().find(|(p, _)| *p == ["x"]).map(|(_, e)| e).unwrap_or_default();
        assert_eq!(x, Entry { busy_nanos: 3, count: 2 });
    }
}
