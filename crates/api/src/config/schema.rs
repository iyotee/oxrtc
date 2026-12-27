//! The JSON Schema (draft-07) of the configuration file, generated from the
//! key registry (F22KY2, PLAN-F22-CONFIG.md 4.5).
//!
//! Draft-07 is go2rtc's, and the draft every YAML language server reads.
//! One property per registry row (`type`, `default`, `description`, `enum`,
//! `minimum` / `maximum`, `pattern` for an address); the maps - `streams`,
//! `ffmpeg`, `log` modules, `env`, `vendors`, `paths` - as
//! `additionalProperties` with their value's schema; the go2rtc keys oxrtc
//! does not serve present and `deprecated`, with the registry's hint as the
//! description, so that a go2rtc file never lights up red for a key go2rtc
//! itself accepts; `additionalProperties: false` at the top and in each
//! section, as go2rtc's own, so that a typo is a red line.
//!
//! Three ways to read it: `oxrtc --schema`, `GET /schema.json` and
//! `GET /api/schema.json` (behind the API's authentication: it holds no
//! secret, but the API is never open by default), and the committed
//! `docs/oxrtc.schema.json`, which `the_committed_schema_is_current` holds to
//! this generator.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::VENDOR_SECTIONS;
use super::keys::{self, Key, Kind, NOT_READ, NotReadScope};
use super::schema_kind::{of_key, shape};
use super::schema_paths;

/// Where the committed file is published (the `$id`, and what a document's
/// `# yaml-language-server: $schema=` comment names).
pub const SCHEMA_ID: &str = "https://raw.githubusercontent.com/iyotee/oxrtc/main/docs/oxrtc.schema.json";

/// The schema's dialect.
pub const SCHEMA_DRAFT: &str = "http://json-schema.org/draft-07/schema#";

/// The most bytes the served schema may take (a test holds it).
pub const MAX_SCHEMA_BYTES: usize = 256 * 1024;

/// Most sources of a stream and longest source, as the hub holds them.
const MAX_STREAM_SOURCES: u64 = 8;
const MAX_SOURCE_BYTES: u64 = 4096;

/// Where the schema of one path is defined once, for `paths:` and `pathDefaults:`.
const PATH_REF: &str = "#/definitions/path";

/// A path: its keys, or nothing (`all_others:` alone is a path).
fn path_or_empty() -> Value {
    json!({ "anyOf": [{ "$ref": PATH_REF }, { "type": "null" }] })
}

/// The top-level keys of a MediaMTX file that are not a `Key` section.
const PATH_DEFAULTS: &str = "pathDefaults";

/// What a registry row inside a section turns into.
#[derive(Default)]
struct Node {
    /// The row of this path itself, when it has one.
    own: Option<&'static Key>,
    /// Named children, by their segment.
    children: BTreeMap<String, Node>,
    /// The `[]` of a list of maps: the element's keys.
    element: Option<Box<Node>>,
    /// The `<name>` of a map keyed by any name.
    any: Option<Box<Node>>,
}

impl Node {
    fn insert(&mut self, segments: &[&str], key: &'static Key) {
        let Some((head, rest)) = segments.split_first() else {
            self.own = Some(key);
            return;
        };
        if head.starts_with('<') {
            self.any.get_or_insert_with(Default::default).insert(rest, key);
        } else if let Some(name) = head.strip_suffix("[]") {
            let child = self.children.entry(name.to_owned()).or_default();
            child.element.get_or_insert_with(Default::default).insert(rest, key);
        } else {
            self.children.entry((*head).to_owned()).or_default().insert(rest, key);
        }
    }
}

/// A stream's source, or the list of them (`camera1:` alone is a stream that
/// a client publishes into).
fn stream_value() -> Value {
    let source = json!({ "type": "string", "maxLength": MAX_SOURCE_BYTES });
    json!({
        "anyOf": [
            source.clone(),
            { "type": "array", "items": source, "maxItems": MAX_STREAM_SOURCES },
            { "type": "null" }
        ]
    })
}

/// The schema of a node: an object when it has children, the row's own
/// schema otherwise.
fn schema_of(node: &Node, section: &str) -> Value {
    if node.children.is_empty() && node.any.is_none() && node.element.is_none() {
        return node.own.map_or_else(|| json!({}), of_key);
    }
    if let Some(element) = &node.element {
        let mut items = object_of(element, section);
        if let Some(map) = items.as_object_mut() {
            map.insert("required".into(), json!(["urls"]));
        }
        let mut base = Map::from_iter([("type".to_owned(), json!("array")), ("items".to_owned(), items)]);
        if let Some(own) = node.own {
            base.insert("description".into(), Value::String(own.summary.to_owned()));
        }
        return Value::Object(base);
    }
    let mut object = object_of(node, section);
    if let (Some(map), Some(own)) = (object.as_object_mut(), node.own) {
        map.insert("description".into(), Value::String(own.summary.to_owned()));
    }
    object
}

/// An object whose properties are the node's children.
fn object_of(node: &Node, section: &str) -> Value {
    let mut properties = Map::new();
    for (name, child) in &node.children {
        properties.insert(name.clone(), schema_of(child, section));
    }
    let mut object = Map::new();
    object.insert("type".into(), json!("object"));
    object.insert("properties".into(), Value::Object(properties));
    let extra = match &node.any {
        Some(any) => any_of(any, section),
        None => Value::Bool(false),
    };
    object.insert("additionalProperties".into(), extra);
    Value::Object(object)
}

/// The value schema of a map keyed by any name, section by section.
fn any_of(any: &Node, section: &str) -> Value {
    match section {
        "streams" | "publish" => stream_value(),
        "paths" => path_or_empty(),
        _ => schema_of(any, section),
    }
}

/// The go2rtc keys oxrtc does not serve: `deprecated`, with the hint.
fn not_read(section_properties: &mut Map<String, Value>, section: &str) {
    for row in NOT_READ.iter().filter(|row| row.scope == NotReadScope::Key) {
        if let Some((owner, key)) = row.path.split_once('.')
            && owner == section
        {
            section_properties.insert(
                key.to_owned(),
                json!({ "deprecated": true, "description": format!("Not served: {}", row.hint) }),
            );
        }
    }
}

/// The section's schema.
fn section(name: &str, rows: &'static [Key]) -> Value {
    let mut root = Node::default();
    for key in rows {
        let segments: Vec<&str> = key.path.split('.').skip(1).collect();
        root.insert(&segments, key);
    }
    let mut out = object_of(&root, name);
    if let Some(map) = out.as_object_mut() {
        if let Some(Value::Object(properties)) = map.get_mut("properties") {
            not_read(properties, name);
        }
        match name {
            "streams" => {
                map.insert("additionalProperties".into(), stream_value());
            }
            "env" => {
                map.insert("additionalProperties".into(), json!({ "type": ["string", "number", "boolean", "null"] }));
            }
            "paths" => {
                map.insert("additionalProperties".into(), path_or_empty());
            }
            // `driveway:` with nothing after it is the entry go2rtc documents: video and audio.
            "preload" => {
                if let Some(Value::Object(each)) = map.get_mut("additionalProperties") {
                    each.insert("type".into(), json!(["string", "number", "boolean", "null"]));
                }
            }
            _ => {}
        }
        let summary = rows.iter().find(|k| k.path == format!("{name}.<name>") || k.path == format!("{name}.<module>"));
        if let Some(key) = summary {
            map.insert("description".into(), Value::String(key.summary.to_owned()));
        }
    }
    out
}

/// A section go2rtc has and oxrtc does not serve, or a vendor section
/// accepted for go2rtc files.
fn top_level_extras(properties: &mut Map<String, Value>) {
    for row in NOT_READ.iter().filter(|row| row.scope == NotReadScope::Section) {
        properties.insert(
            row.path.to_owned(),
            json!({ "deprecated": true, "description": format!("Not served: {}", row.hint) }),
        );
    }
    for name in VENDOR_SECTIONS {
        properties.insert(
            name.to_owned(),
            json!({
                "type": ["object", "null"],
                "description": format!("go2rtc's `{name}:` section, accepted and not read: a cloud vendor's settings are `vendors.{name}`.")
            }),
        );
    }
    properties.insert(
        PATH_DEFAULTS.to_owned(),
        json!({
            "description": "MediaMTX's `pathDefaults`: the values every path of `paths:` starts from (docs/PATHS.md).",
            "allOf": [{ "$ref": PATH_REF }]
        }),
    );
}

/// The whole schema, as a JSON value.
pub fn schema() -> Value {
    let mut properties = Map::new();
    for rows in keys::SECTIONS {
        let Some(first) = rows.first() else { continue };
        let name = first.section();
        properties.insert(name.to_owned(), section(name, rows));
    }
    top_level_extras(&mut properties);
    json!({
        "$schema": SCHEMA_DRAFT,
        "$id": SCHEMA_ID,
        "title": "oxrtc configuration",
        "description": "The configuration file of oxrtc (oxrtc.yaml, or a go2rtc.yaml): generated from the key registry, docs/CONFIGURATION.md has each key's page.",
        "type": ["object", "null"],
        "additionalProperties": false,
        "properties": properties,
        "definitions": { "path": schema_paths::path() }
    })
}

/// The schema as the committed file and the routes hold it: pretty JSON, keys
/// in sorted order, one trailing newline. The same bytes every time.
pub fn schema_text() -> String {
    let mut text = serde_json::to_string_pretty(&schema()).unwrap_or_default();
    text.push('\n');
    text
}

/// The shape a registry kind has in the schema (for tests and tools).
pub fn kind_shape(kind: &Kind) -> Value {
    shape(kind)
}

#[cfg(test)]
mod tests;
