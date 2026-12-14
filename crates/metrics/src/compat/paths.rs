//! The two sections that are not a list of sessions: `paths` (with the
//! readers counted by type) and the forward destinations.

use std::collections::BTreeMap;

use super::{ForwardItem, Input, PathItem};
use crate::builder::Builder;
use crate::query::{Query, TypeFilter};

const PATHS: &str = "Paths";
const PATHS_DEPRECATED: &str = "Paths (deprecated)";
const FORWARD: &str = "Forward destinations";
const FORWARD_NOTE: &str = "The forward_dests protocol label is deprecated and superseded by type.";

fn state(item: &PathItem) -> &'static str {
    if item.ready { "ready" } else { "notReady" }
}

pub(super) fn render_paths(input: &Input, query: &Query, out: &mut Builder) {
    let filter = query.filter(super::Section::Paths);
    if input.paths.is_empty() {
        if filter.is_none() {
            zero_paths(out);
        }
        return;
    }
    let mut items: Vec<&PathItem> = input.paths.iter().filter(|p| filter.is_none_or(|f| f == p.name)).collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    if items.is_empty() {
        return;
    }
    out.section(&[PATHS]);
    for item in &items {
        out.gauge("paths", "Paths: 1 for each path.", &[("name", &item.name), ("state", state(item))], 1);
    }
    for item in &items {
        let mut by_type: BTreeMap<&str, u64> = BTreeMap::new();
        for reader in &item.readers {
            *by_type.entry(reader.as_str()).or_default() += 1;
        }
        let help = "Paths: readers of a path, by type.";
        if by_type.is_empty() {
            let labels = [("name", item.name.as_str()), ("readerType", ""), ("state", state(item))];
            out.gauge("paths_readers", help, &labels, 0);
        }
        for (kind, count) in by_type {
            let labels = [("name", item.name.as_str()), ("readerType", kind), ("state", state(item))];
            out.gauge("paths_readers", help, &labels, count);
        }
    }
    for (name, help, pick) in [
        ("paths_inbound_bytes", "Paths: bytes received from the source.", item_inbound as fn(&PathItem) -> u64),
        ("paths_outbound_bytes", "Paths: bytes sent to the readers.", item_outbound),
        ("paths_inbound_frames_in_error", "Paths: frames from the source that could not be read.", item_errors),
    ] {
        for item in &items {
            out.counter(name, help, &[("name", &item.name), ("state", state(item))], pick(item));
        }
    }
    out.section(&[PATHS_DEPRECATED]);
    for (name, help, pick) in [
        ("paths_bytes_received", "Paths (deprecated): bytes received.", item_inbound as fn(&PathItem) -> u64),
        ("paths_bytes_sent", "Paths (deprecated): bytes sent.", item_outbound),
    ] {
        for item in &items {
            out.counter(name, help, &[("name", &item.name), ("state", state(item))], pick(item));
        }
    }
}

fn item_inbound(p: &PathItem) -> u64 {
    p.inbound_bytes
}
fn item_outbound(p: &PathItem) -> u64 {
    p.outbound_bytes
}
fn item_errors(p: &PathItem) -> u64 {
    p.inbound_frames_in_error
}

/// MediaMTX's page with no path: every family once, with no label.
fn zero_paths(out: &mut Builder) {
    out.section(&[PATHS]);
    out.gauge("paths", "Paths: 1 for each path.", &[], 0);
    out.counter("paths_inbound_bytes", "Paths: bytes received from the source.", &[], 0);
    out.counter("paths_outbound_bytes", "Paths: bytes sent to the readers.", &[], 0);
    out.counter("paths_inbound_frames_in_error", "Paths: frames from the source that could not be read.", &[], 0);
    out.section(&[PATHS_DEPRECATED]);
    out.counter("paths_bytes_received", "Paths (deprecated): bytes received.", &[], 0);
    out.counter("paths_bytes_sent", "Paths (deprecated): bytes sent.", &[], 0);
    out.gauge("paths_readers", "Paths: readers of a path, by type.", &[], 0);
}

pub(super) fn render_forwards(input: &Input, query: &Query, out: &mut Builder) {
    let path = query.filter(super::Section::Paths);
    let dest = query.filter(super::Section::ForwardDests);
    let mut items: Vec<&ForwardItem> =
        input.forwards.iter().filter(|f| path.is_none_or(|p| p == f.path) && dest.is_none_or(|d| d == f.id)).collect();
    items.sort_by(|a, b| (&a.path, a.pos, &a.id).cmp(&(&b.path, b.pos, &b.id)));
    if items.is_empty() {
        // Only an explicit `type=forward_dests` with no filter writes the zeros.
        if query.kind == TypeFilter::Only(super::Section::ForwardDests) && path.is_none() && dest.is_none() {
            out.section(&[FORWARD]);
            out.gauge("forward_dests", "Forward destinations: 1 for each destination.", &[], 0);
            out.counter("forward_dests_outbound_bytes", "Forward destinations: bytes sent.", &[], 0);
        }
        return;
    }
    out.section(&[FORWARD, FORWARD_NOTE]);
    let labelled = |f: &ForwardItem| -> Vec<(String, String)> {
        vec![
            ("id".into(), f.id.clone()),
            ("path".into(), f.path.clone()),
            ("pos".into(), f.pos.to_string()),
            ("protocol".into(), f.protocol.clone()),
            ("state".into(), f.state.clone()),
            ("type".into(), f.kind.clone()),
        ]
    };
    for item in &items {
        let owned = labelled(item);
        let labels: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        out.gauge("forward_dests", "Forward destinations: 1 for each destination.", &labels, 1);
    }
    for item in &items {
        let owned = labelled(item);
        let labels: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        out.counter("forward_dests_outbound_bytes", "Forward destinations: bytes sent.", &labels, item.outbound_bytes);
    }
}
