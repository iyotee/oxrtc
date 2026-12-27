//! Writes an [`Input`] into a [`Builder`] the way MediaMTX's `onMetrics`
//! writes its page, one section at a time.

use super::paths;
use super::table::{DEFS, Def, Label, Row};
use super::{Input, Num, Record, Section};
use crate::builder::Builder;
use crate::query::{Query, TypeFilter};

/// Writes the families of `query` for `input` into `out`. The families are
/// MediaMTX's, so they are marked untyped under OpenMetrics.
pub fn render(input: &Input, query: &Query, out: &mut Builder) {
    out.compat(true);
    if shown(Section::Paths, query) {
        paths::render_paths(input, query, out);
    }
    if shown(Section::ForwardDests, query) {
        paths::render_forwards(input, query, out);
    }
    for def in DEFS {
        if input.enabled.contains(&def.section) && shown(def.section, query) {
            render_section(def, input, query, out);
        }
    }
    out.compat(false);
}

/// MediaMTX's rule for a section: the `type` is this one or none, and a
/// filter, when any is set, is this section's own.
pub(super) fn shown(section: Section, query: &Query) -> bool {
    let type_ok = match query.kind {
        TypeFilter::Any => true,
        TypeFilter::Only(only) => only == section,
        TypeFilter::Nothing => false,
    };
    // The forward destinations answer to the path filter as well.
    let filter_ok = !query.any_filter()
        || query.filter(section).is_some()
        || (section == Section::ForwardDests && query.filter(Section::Paths).is_some());
    type_ok && filter_ok
}

fn render_section(def: &Def, input: &Input, query: &Query, out: &mut Builder) {
    let filter = query.filter(def.section);
    let mut all: Vec<&Record> = input.records.iter().filter(|r| r.section == def.section).collect();
    if all.is_empty() {
        if filter.is_none() {
            zero_rows(def, out);
        }
        return;
    }
    all.sort_by(|a, b| (&a.id, &a.path).cmp(&(&b.id, &b.path)));
    // The HLS muxers are asked for by path, every other kind by id.
    let chosen: Vec<&Record> = all
        .into_iter()
        .filter(|r| filter.is_none_or(|f| if def.section == Section::HlsMuxer { f == r.path } else { f == r.id }))
        .collect();
    if chosen.is_empty() {
        return;
    }
    write_rows(def, def.title, def.rows, &chosen, out, true);
    if let Some((title, rows)) = def.deprecated {
        write_rows(def, title, rows, &chosen, out, false);
    }
}

fn write_rows(def: &Def, title: &str, rows: &[Row], records: &[&Record], out: &mut Builder, notes: bool) {
    let mut first = true;
    for row in rows {
        let name = metric_name(def.prefix, row);
        let help = format!("{title}: {}.", row_words(row));
        if first {
            let mut lines = vec![title];
            if notes {
                lines.extend(def.notes.iter().copied());
            }
            out.section(&lines);
            first = false;
        }
        for record in records {
            let labels = labels_of(def.labels, record);
            let refs: Vec<(&str, &str)> = labels.iter().map(|(k, v)| (*k, v.as_str())).collect();
            add(out, &name, &help, row, &refs, value_of(row, record));
        }
    }
}

fn zero_rows(def: &Def, out: &mut Builder) {
    let mut sections: Vec<(&str, bool, &[Row])> = vec![(def.title, true, def.rows)];
    if let Some((title, rows)) = def.deprecated {
        sections.push((title, false, rows));
    }
    for (title, notes, rows) in sections {
        let mut first = true;
        for row in rows {
            if first {
                let mut lines = vec![title];
                if notes {
                    lines.extend(def.notes.iter().copied());
                }
                out.section(&lines);
                first = false;
            }
            let help = format!("{title}: {}.", row_words(row));
            add(out, &metric_name(def.prefix, row), &help, row, &[], Num::Int(0));
        }
    }
}

pub(super) fn add(out: &mut Builder, name: &str, help: &str, row: &Row, labels: &[(&str, &str)], value: Num) {
    match (row.gauge, value) {
        (true, Num::Int(n)) => out.gauge(name, help, labels, n),
        (true, Num::Float(f)) => out.gauge_f(name, help, labels, f),
        (false, Num::Int(n)) => out.counter(name, help, labels, n),
        (false, Num::Float(f)) => out.counter_f(name, help, labels, f),
    }
}

fn metric_name(prefix: &str, row: &Row) -> String {
    if row.suffix.is_empty() { prefix.to_owned() } else { format!("{prefix}_{}", row.suffix) }
}

fn row_words(row: &Row) -> String {
    if row.suffix.is_empty() { "1 for each item".to_owned() } else { row.suffix.replace('_', " ") }
}

fn labels_of(labels: &[Label], record: &Record) -> Vec<(&'static str, String)> {
    labels
        .iter()
        .map(|l| {
            let value = match l {
                Label::Id => &record.id,
                Label::Path | Label::Name => &record.path,
                Label::State => &record.state,
                Label::Remote => &record.remote_addr,
            };
            (l.key(), value.clone())
        })
        .collect()
}

/// The value of `row` for `record`: 1 for the presence row, the looked-up
/// number otherwise (0 when the record has none), as a float for a float row.
fn value_of(row: &Row, record: &Record) -> Num {
    if row.suffix.is_empty() {
        return Num::Int(1);
    }
    let found = record.values.iter().find(|(k, _)| *k == row.source()).map(|(_, v)| *v);
    match (row.float, found) {
        (true, Some(Num::Int(n))) => Num::Float(n as f64),
        (true, Some(f @ Num::Float(_))) => f,
        (true, None) => Num::Float(0.0),
        (false, Some(Num::Int(n))) => Num::Int(n),
        (false, Some(Num::Float(f))) if f.is_finite() && f >= 0.0 => Num::Int(f as u64),
        (false, _) => Num::Int(0),
    }
}
