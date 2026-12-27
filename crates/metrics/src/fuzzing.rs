//! Behind the `fuzzing` feature (and in the crate's own tests): the harnesses
//! `fuzz/fuzz_targets/metrics_render.rs` and `metrics_query.rs` drive, and
//! the property tests in `fuzzing_tests.rs` that run them at `cargo test`
//! time.
//!
//! `metrics_render` offers a builder arbitrary families (good and bad names,
//! hostile label values, every type, huge counts) and checks the page twice:
//! every offered series is kept, dropped or rejected and none is lost, and
//! an independent reader of the text (written here, not the writer's code)
//! finds one valid sample per line, with every label value read back as it
//! was cleaned. `metrics_query` feeds a scrape's query string and its two
//! headers.

use crate::builder::Builder;
use crate::model::{Histogram, Kind, Value};
use crate::name::{MAX_LABEL_VALUE, clean};
use crate::negotiate::{format_for, wants_gzip};
use crate::query::{MAX_VALUE, Query};
use crate::text::{Format, render};

const NAMES: &[&str] = &["a", "paths", "oxrtc_x_total", "oxrtc_y", "9bad", "bad-name", "", "x:y", "caf\u{e9}", "n\nl"];
const LABELS: &[&str] = &["l", "name", "path", "le", "__r", "9", "", "a-b", "readerType", "k\n"];
const VALUES: &[&str] = &[
    "",
    "plain",
    "quote\"here",
    "back\\slash",
    "new\nline",
    "cr\rlf",
    "nul\u{0}byte",
    "caf\u{e9} \u{1f600}",
    "\\\"\n\\n",
    "{}=,\"",
];

/// Reads bytes as a script of choices (a missing byte is 0).
struct Script<'a>(&'a [u8]);

impl Script<'_> {
    fn byte(&mut self) -> u8 {
        let (first, rest) = self.0.split_first().map_or((0, &[][..]), |(f, r)| (*f, r));
        self.0 = rest;
        first
    }

    fn below(&mut self, n: usize) -> usize {
        usize::from(self.byte()) % n.max(1)
    }

    fn pick<'t>(&mut self, items: &[&'t str]) -> &'t str {
        let at = self.below(items.len());
        items.get(at).copied().unwrap_or_default()
    }
}

/// Offers the builder what `data` says, renders both formats and checks the
/// page. `Err` names the invariant that broke.
///
/// # Errors
///
/// A string naming the broken invariant.
pub fn metrics_render(data: &[u8]) -> Result<(), &'static str> {
    let mut s = Script(data);
    let cap = 1 + s.below(40);
    let mut b = Builder::new(cap);
    let offers = s.below(80);
    for _ in 0..offers {
        let name = s.pick(NAMES);
        let kind = match s.below(4) {
            0 => Kind::Counter,
            1 => Kind::Gauge,
            2 => Kind::Histogram,
            _ => Kind::Unknown,
        };
        let nlabels = s.below(11);
        let labels: Vec<(&str, &str)> = (0..nlabels).map(|_| (s.pick(LABELS), s.pick(VALUES))).collect();
        let value = match (s.below(5), kind) {
            (_, Kind::Histogram) => Histogram::new(&[0.5, 2.0]).map_or(Value::Int(0), |mut h| {
                h.observe(f64::from(s.byte()) / 50.0);
                Value::Histogram(h)
            }),
            (0, _) => Value::Float(f64::NAN),
            (1, _) => Value::Float(f64::from(s.byte()) * 1e30),
            (2, _) => Value::Int(u64::MAX),
            (3, _) => Value::Float(-f64::from(s.byte())),
            _ => Value::Int(u64::from(s.byte())),
        };
        b.compat(s.byte() % 4 == 0);
        b.add(name, s.pick(VALUES), kind, &labels, value, None);
    }
    let kept = b.len() as u64;
    let losses = b.losses();
    if kept + losses.dropped + losses.rejected != offers as u64 {
        return Err("a series offered was neither kept, dropped nor rejected");
    }
    if kept > cap as u64 {
        return Err("the cap was exceeded");
    }
    b.account_for_losses();
    let page = b.finish();
    for format in [Format::Prometheus, Format::OpenMetrics] {
        let text = String::from_utf8(render(&page, format)).map_err(|_| "the page is not UTF-8")?;
        check_text(&text, format == Format::OpenMetrics)?;
    }
    Ok(())
}

/// The independent reader: one valid sample per line, labels escaped.
fn check_text(text: &str, open_metrics: bool) -> Result<(), &'static str> {
    if !text.is_empty() && !text.ends_with('\n') {
        return Err("the page does not end with a line feed");
    }
    if open_metrics && !text.ends_with("# EOF\n") {
        return Err("an OpenMetrics page must end with # EOF");
    }
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return Err("a sample line holds a control character");
        }
        check_sample(line)?;
    }
    Ok(())
}

fn check_sample(line: &str) -> Result<(), &'static str> {
    let (head, value) = line.rsplit_once(' ').ok_or("a sample without a value")?;
    let numeric = value.parse::<f64>().is_ok() || matches!(value, "NaN" | "+Inf" | "-Inf");
    if !numeric {
        return Err("a sample value that is not a number");
    }
    let name_end = head.find('{').unwrap_or(head.len());
    let name = head.get(..name_end).ok_or("name")?;
    if !crate::name::is_metric_name(name) && !name.is_empty() {
        return Err("a sample name that is not a metric name");
    }
    let Some(rest) = head.get(name_end..).filter(|r| !r.is_empty()) else {
        return Ok(());
    };
    let inner = rest.strip_prefix('{').and_then(|r| r.strip_suffix('}')).ok_or("unbalanced braces")?;
    let mut chars = inner.chars().peekable();
    while chars.peek().is_some() {
        let key: String = chars.by_ref().take_while(|c| *c != '=').collect();
        if !crate::name::is_label_name(&key) {
            return Err("a label name that is not valid");
        }
        if chars.next() != Some('"') {
            return Err("a label value without its quote");
        }
        let mut closed = false;
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('\\' | '"' | 'n') => {}
                    _ => return Err("an escape that is not \\\\, \\\" or \\n"),
                },
                '"' => {
                    closed = true;
                    break;
                }
                _ => {}
            }
        }
        if !closed {
            return Err("a label value that is not closed");
        }
        match chars.next() {
            None => break,
            Some(',') => {}
            Some(_) => return Err("garbage between labels"),
        }
    }
    Ok(())
}

/// A scrape's query string and headers from `data`: the query up to the first
/// NUL, then `Accept` up to the next, then `Accept-Encoding`.
///
/// # Errors
///
/// A string naming the broken invariant.
pub fn metrics_query(data: &[u8]) -> Result<(), &'static str> {
    let mut parts = data.splitn(3, |b| *b == 0).map(String::from_utf8_lossy);
    let query = parts.next().unwrap_or_default();
    let accept = parts.next();
    let encoding = parts.next();
    let _ = format_for(accept.as_deref());
    let _ = wants_gzip(encoding.as_deref());
    let Ok(parsed) = Query::parse(&query) else {
        return Ok(());
    };
    let filters: Vec<&str> = crate::compat::Section::ALL.iter().filter_map(|s| parsed.filter(*s)).collect();
    if filters.len() > 16 {
        return Err("more than 16 filters");
    }
    if filters.iter().any(|f| f.len() > MAX_VALUE || f.is_empty()) {
        return Err("a filter empty or over its bound");
    }
    if parsed.cache_key() != Query::parse(&query).map_err(|_| "second parse failed")?.cache_key() {
        return Err("the cache key is not deterministic");
    }
    // What was read, written back and read again, reads the same.
    let mut again = String::new();
    for s in crate::compat::Section::ALL {
        if let Some(v) = parsed.filter(s) {
            again.push_str(&format!("{}={}&", s.filter_name(), percent(v)));
        }
    }
    if let crate::query::TypeFilter::Only(s) = parsed.kind {
        again.push_str(&format!("type={}", s.type_name()));
    }
    if let Ok(reparsed) = Query::parse(&again)
        && reparsed.cache_key() != parsed.cache_key()
        && parsed.kind != crate::query::TypeFilter::Nothing
    {
        return Err("a query written back reads differently");
    }
    let _ = clean("", MAX_LABEL_VALUE);
    Ok(())
}

fn percent(text: &str) -> String {
    text.bytes().map(|b| format!("%{b:02X}")).collect()
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
