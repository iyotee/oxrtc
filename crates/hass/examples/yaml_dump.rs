//! `yaml_dump <configuration directory>`: the cameras written in the YAML of a
//! Home Assistant configuration directory, one JSON line each (title, entity
//! id, integration, kind, and the address with its login hidden or the reason
//! it has none), and what was left out on the standard error.
//!
//! The oracle of the HASIMP3 proof (`work/hasshasimp/yaml_diff.py` compares it
//! with what Home Assistant's own loader and `slugify` give for the same
//! directory). The password of an address is never printed.
#![allow(clippy::print_stdout, clippy::print_stderr, clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use oxrtc_hass::files::{DiskSet, Kind, read_yaml, yaml_candidates};
use serde_json::json;

fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: yaml_dump <configuration directory>");
        std::process::exit(2);
    };
    let Some(set) = DiskSet::new(Path::new(&dir)) else {
        eprintln!("no such directory");
        std::process::exit(2);
    };
    let read = match read_yaml(&set) {
        Ok(read) => read,
        Err(error) => {
            eprintln!("refused: {error}");
            std::process::exit(1);
        }
    };
    for note in &read.notes {
        eprintln!("note: {note}");
    }
    for camera in yaml_candidates(&read.cameras, &[]) {
        let (kind, detail) = match &camera.kind {
            Kind::Static { spec, shape } => ("static", format!("{:?} {}", shape, spec.redacted())),
            Kind::NeedsLive(reason) => ("live", reason.clone()),
            Kind::Unsupported(reason) => ("unsupported", reason.clone()),
        };
        let line = json!({
            "title": camera.title,
            "entity_id": camera.entities.first().map(|e| e.entity_id.clone()),
            "domain": camera.domain,
            "kind": kind,
            "detail": detail,
        });
        println!("{line}");
    }
}
