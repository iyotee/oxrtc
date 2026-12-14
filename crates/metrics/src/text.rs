//! The two text formats: Prometheus' text exposition 0.0.4 and OpenMetrics
//! 1.0.0.
//!
//! One sample per line, always: a label value's backslash, quote and line
//! feed are escaped, and the builder has already cut it and replaced the
//! other control characters (`name::clean`).

use crate::builder::Page;
use crate::model::{Family, Histogram, Kind, Series, Value};

/// A text format a scrape can be answered in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// `text/plain; version=0.0.4` (what MediaMTX writes, without types).
    Prometheus,
    /// `application/openmetrics-text; version=1.0.0`.
    OpenMetrics,
}

impl Format {
    /// The `Content-Type` of a page in this format.
    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Prometheus => "text/plain; version=0.0.4; charset=utf-8",
            Self::OpenMetrics => "application/openmetrics-text; version=1.0.0; charset=utf-8",
        }
    }
}

/// Writes `page` in `format` and returns it.
#[must_use]
pub fn render(page: &Page, format: Format) -> Vec<u8> {
    let mut out = Vec::with_capacity(estimate(page));
    render_into(page, format, &mut out);
    out
}

/// A first guess at the size of the output, to allocate once.
#[must_use]
pub fn estimate(page: &Page) -> usize {
    page.families
        .iter()
        .map(|f| {
            200 + f
                .series
                .iter()
                .map(|s| 80 + s.labels.iter().map(|(k, v)| k.len() + v.len() + 4).sum::<usize>())
                .sum::<usize>()
        })
        .sum()
}

/// Writes `page` in `format` onto `out`.
pub fn render_into(page: &Page, format: Format, out: &mut Vec<u8>) {
    for (i, family) in page.families.iter().enumerate() {
        write_family(family, format, i == 0, out);
    }
    if format == Format::OpenMetrics {
        out.extend_from_slice(b"# EOF\n");
    }
}

fn write_family(f: &Family, format: Format, first: bool, out: &mut Vec<u8>) {
    let om = format == Format::OpenMetrics;
    if !om && !f.section.is_empty() {
        if !first {
            out.push(b'\n');
        }
        for line in &f.section {
            out.extend_from_slice(b"# ");
            push_help(out, line);
            out.push(b'\n');
        }
    }
    let kind = declared(f, om);
    // OpenMetrics names a counter family without `_total`, its samples with.
    let family_name =
        if om && kind == Kind::Counter { f.name.strip_suffix("_total").unwrap_or(&f.name) } else { &f.name };
    out.extend_from_slice(b"# HELP ");
    out.extend_from_slice(family_name.as_bytes());
    out.push(b' ');
    push_help(out, &f.help);
    out.extend_from_slice(b"\n# TYPE ");
    out.extend_from_slice(family_name.as_bytes());
    out.push(b' ');
    out.extend_from_slice(kind.word().as_bytes());
    out.push(b'\n');
    for s in &f.series {
        write_series(&f.name, family_name, kind, s, om, out);
    }
}

/// The type written: OpenMetrics' rules for what may be a counter.
fn declared(f: &Family, om: bool) -> Kind {
    if !om {
        return f.kind;
    }
    if f.untyped_in_openmetrics || (f.kind == Kind::Counter && !f.name.ends_with("_total")) {
        Kind::Unknown
    } else {
        f.kind
    }
}

fn write_series(name: &str, family_name: &str, kind: Kind, s: &Series, om: bool, out: &mut Vec<u8>) {
    match &s.value {
        Value::Histogram(h) => write_histogram(name, s, h, out),
        value => {
            let sample = if om && kind == Kind::Counter { format!("{family_name}_total") } else { name.to_owned() };
            sample_line(out, &sample, &s.labels, None, value);
            if om
                && kind == Kind::Counter
                && let Some(created) = s.created
            {
                sample_line(out, &format!("{family_name}_created"), &s.labels, None, &Value::Float(created));
            }
        }
    }
}

fn write_histogram(name: &str, s: &Series, h: &Histogram, out: &mut Vec<u8>) {
    let mut running = 0u64;
    let bucket = format!("{name}_bucket");
    for (i, count) in h.counts().iter().enumerate() {
        running = running.saturating_add(*count);
        let le = h.bounds().get(i).map_or_else(|| "+Inf".to_owned(), |b| float(*b));
        sample_line(out, &bucket, &s.labels, Some(("le", &le)), &Value::Int(running));
    }
    sample_line(out, &format!("{name}_sum"), &s.labels, None, &Value::Float(h.sum()));
    sample_line(out, &format!("{name}_count"), &s.labels, None, &Value::Int(h.count()));
}

fn sample_line(out: &mut Vec<u8>, name: &str, labels: &[(String, String)], extra: Option<(&str, &str)>, value: &Value) {
    out.extend_from_slice(name.as_bytes());
    if !labels.is_empty() || extra.is_some() {
        out.push(b'{');
        let mut first = true;
        for (k, v) in labels.iter().map(|(k, v)| (k.as_str(), v.as_str())).chain(extra) {
            if !first {
                out.push(b',');
            }
            first = false;
            out.extend_from_slice(k.as_bytes());
            out.extend_from_slice(b"=\"");
            push_label_value(out, v);
            out.push(b'"');
        }
        out.push(b'}');
    }
    out.push(b' ');
    match value {
        Value::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
        Value::Float(f) => out.extend_from_slice(float(*f).as_bytes()),
        Value::Histogram(_) => out.push(b'0'),
    }
    out.push(b'\n');
}

/// A float as both formats read it: `NaN`, `+Inf`, `-Inf`, else the
/// shortest text that reads back the same, in exponent form for the very
/// large and the very small.
#[must_use]
pub fn float(f: f64) -> String {
    if f.is_nan() {
        "NaN".to_owned()
    } else if f.is_infinite() {
        if f > 0.0 { "+Inf" } else { "-Inf" }.to_owned()
    } else if f != 0.0 && (f.abs() >= 1e15 || f.abs() < 1e-6) {
        format!("{f:e}")
    } else {
        format!("{f}")
    }
}

/// `\\`, `\"` and `\n` escaped.
fn push_label_value(out: &mut Vec<u8>, text: &str) {
    for b in text.bytes() {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\n' => out.extend_from_slice(b"\\n"),
            other => out.push(other),
        }
    }
}

/// `\\` and `\n` escaped (a quote is plain in HELP text).
fn push_help(out: &mut Vec<u8>, text: &str) {
    for b in text.bytes() {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            other => out.push(other),
        }
    }
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
