//! A plain top table: one line a person reads with no other tool, sorted
//! by busy time, heaviest first (`GET /api/v1/profile?format=top`,
//! F21D2).

use crate::table::{OVERFLOW_PATH, SpanTable};

/// Renders `table` as a table of its paths, heaviest own time first
/// (`self_ns`), with the time children included (`total_ns`) and the number
/// of spans (`count`) beside it; the overflow bucket sorts in like any other
/// row (its two times are the same: it has no parent to subtract).
pub fn render(table: &SpanTable) -> String {
    let mut rows: Vec<(String, u64, u64, u64)> =
        table.rows().iter().map(|row| (row.path.join(";"), row.self_nanos, row.total_nanos, row.count)).collect();
    let overflow = table.overflow();
    if overflow.count > 0 {
        rows.push((OVERFLOW_PATH.to_string(), overflow.busy_nanos, overflow.busy_nanos, overflow.count));
    }
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut out = String::from(HEADER);
    for (path, self_nanos, total_nanos, count) in rows {
        out.push_str(&format!("{self_nanos:>12}  {total_nanos:>12}  {count:>8}  {path}\n"));
    }
    out
}

const HEADER: &str = "     self_ns      total_ns     count  path\n";

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    #[test]
    fn heaviest_path_comes_first() {
        let mut table = SpanTable::default();
        table.record(&["light"], 1);
        table.record(&["heavy"], 1000);
        let text = render(&table);
        let heavy_line = text.lines().position(|line| line.ends_with("heavy")).expect("heavy is a line");
        let light_line = text.lines().position(|line| line.ends_with("light")).expect("light is a line");
        assert!(heavy_line < light_line);
    }

    #[test]
    fn an_empty_table_is_just_the_header() {
        let text = render(&SpanTable::default());
        assert_eq!(text, HEADER);
    }
}
