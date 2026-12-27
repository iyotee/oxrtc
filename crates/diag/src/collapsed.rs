//! Collapsed-stack text: `a;b;c N` per line, the input `flamegraph.pl` and
//! speedscope's "collapsed stacks" importer both read. `N` is the path's
//! busy nanoseconds; a reader after relative width, not absolute time, can
//! treat it as the weight it already expects.

use crate::table::{OVERFLOW_PATH, SpanTable};

/// Renders every path of `table` as one `a;b;c N` line, sorted by path so
/// the output is stable across runs with the same data; `N` is the time
/// spent in that path itself (a flame graph stacks the children on top, so
/// a parent's width already is the sum). The overflow bucket, when it holds
/// anything, is the last line.
pub fn render(table: &SpanTable) -> String {
    let mut out = String::new();
    for row in table.rows() {
        out.push_str(&row.path.join(";"));
        out.push(' ');
        out.push_str(&row.self_nanos.to_string());
        out.push('\n');
    }
    let overflow = table.overflow();
    if overflow.count > 0 {
        out.push_str(OVERFLOW_PATH);
        out.push(' ');
        out.push_str(&overflow.busy_nanos.to_string());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parent_line_carries_only_its_own_time() {
        let mut table = SpanTable::default();
        table.record(&["p"], 100);
        table.record(&["p", "c"], 40);
        assert_eq!(render(&table), "p 60\np;c 40\n");
    }

    #[test]
    fn one_line_per_path_sorted_by_path() {
        let mut table = SpanTable::default();
        table.record(&["b"], 2);
        table.record(&["a"], 1);
        let text = render(&table);
        assert_eq!(text, "a 1\nb 2\n");
    }

    #[test]
    fn a_semicolon_joined_path_keeps_its_components() {
        let mut table = SpanTable::default();
        table.record(&["hub_publish", "hub_fan_out"], 5);
        let text = render(&table);
        assert_eq!(text, "hub_publish;hub_fan_out 5\n");
    }

    #[test]
    fn overflow_is_the_last_line_when_present() {
        let mut table = SpanTable::default();
        for i in 0..crate::table::MAX_PATHS {
            let name: &'static str = Box::leak(format!("gen-{i}").into_boxed_str());
            table.record(&[name], 1);
        }
        // The table is now exactly at its cap: this one more path overflows.
        table.record(&["over"], 9);
        let text = render(&table);
        assert!(text.ends_with(&format!("{OVERFLOW_PATH} 9\n")));
    }
}
