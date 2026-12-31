//! Which keys the configuration parser accepts, found by trying every literal
//! of its match arms in every place a key goes (shared by
//! `docs_configuration.rs`, which holds the page to it, and `registry.rs`,
//! which holds the key registry to it).
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use oxrtc_api::config::parse;

/// Every string literal that opens a match arm (`"name" =>`) in the parser:
/// every file of `crates/api/src/config/` and `config.rs`, so that a key read
/// in a file of its own is probed too.
pub fn literals() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let dir: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "crates", "api", "src", "config"].iter().collect();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    files.push(dir.with_extension("rs"));
    for file in files.iter().filter(|f| f.extension().is_some_and(|e| e == "rs")) {
        let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let mut rest = text.as_str();
        while let Some(start) = rest.find('"') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('"') else { break };
            let literal = &after[..end];
            let tail = after[end + 1..].trim_start();
            if tail.starts_with("=>")
                && !literal.is_empty()
                // A word a value is read from (`"false" =>` of a boolean), which YAML reads as
                // something other than text where a key would go: never a key.
                && !["true", "false", "yes", "no", "on", "off", "null"].contains(&literal)
                && literal.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && literal.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                found.insert(literal.to_owned());
            }
            rest = &after[end + 1..];
        }
    }
    assert!(found.len() > 40, "the parser's arms were not found: {found:?}");
    found
}

pub fn warnings(yaml: &str) -> Vec<String> {
    parse(yaml).unwrap_or_else(|e| panic!("{yaml}: {e}")).1
}

/// The keys the parser accepts: each literal tried in each place a key goes.
pub fn accepted() -> (BTreeSet<String>, BTreeSet<String>) {
    let mut keys = BTreeSet::new();
    let mut sections = BTreeSet::new();
    for literal in literals() {
        if warnings(&format!("{literal}:\n")).is_empty() {
            sections.insert(literal.clone());
        }
        for section in [
            "api",
            "rtsp",
            "webrtc",
            "rtmp",
            "hls",
            "record",
            "talk",
            "onvif",
            "always_available",
            "hass",
            "playback",
            "hooks",
            "sources",
            "log",
            "app",
            "profiling",
            "metrics",
        ] {
            // Any module's name is a key of `log:` (`log.<module>`, one row
            // for them all): only the keys that are not a module count.
            // (A key with a number of its own refuses the word, and is not a module.)
            if section == "log"
                && parse(&format!("log:\n  {literal}: info\n")).is_ok_and(|p| p.0.log.modules.contains_key(&literal))
            {
                continue;
            }
            if warnings(&format!("{section}:\n  {literal}:\n")).is_empty() {
                keys.insert(format!("{section}.{literal}"));
            }
        }
        // `talk.tts:` is a map of its own (F12C3).
        if warnings(&format!("talk:\n  tts:\n    {literal}:\n")).is_empty() {
            keys.insert(format!("talk.tts.{literal}"));
        }
        // `rtsp.client:` is a map of its own.
        if warnings(&format!("rtsp:\n  client:\n    {literal}:\n")).is_empty() {
            keys.insert(format!("rtsp.client.{literal}"));
        }
        if warnings(&format!("webrtc:\n  ice_servers:\n    - {literal}:\n")).is_empty() {
            keys.insert(format!("webrtc.ice_servers[].{literal}"));
        }
        if warnings(&format!("webrtc:\n  filters:\n    {literal}:\n")).is_empty() {
            keys.insert(format!("webrtc.filters.{literal}"));
        }
        // Every key of `publish:` is accepted: the ones that do not name a
        // stream are the bounds.
        let (parsed, said) = parse(&format!(
            "publish:
  {literal}: 3
"
        ))
        .unwrap();
        assert!(said.is_empty(), "{literal}: {said:?}");
        if !parsed.publish.pushes.iter().any(|(name, _)| name == &literal) {
            keys.insert(format!("publish.{literal}"));
        }
        // Every key of `ffmpeg:` is accepted: the ones that are not a
        // template are the parser's own.
        let (parsed, said) = parse(&format!("ffmpeg:\n  {literal}:\n")).unwrap();
        assert!(said.is_empty(), "{literal}: {said:?}");
        if !parsed.ffmpeg.templates.contains_key(&literal) {
            keys.insert(format!("ffmpeg.{literal}"));
        }
        // `vendors.<name>:` is a map of its own, keyed by an arbitrary vendor
        // name (never matched against a literal): probed under a fixed name.
        if warnings(&format!("vendors:\n  x:\n    {literal}:\n")).is_empty() {
            keys.insert(format!("vendors.<name>.{literal}"));
        }
    }
    // `hooks.endpoints.<name>` is a map of its own (with `batch` and `tls` inside),
    // `hooks.streams.<name>` another, whose keys are MediaMTX's hook names.
    // A parse that fails is not an accepted key: the endpoint needs its address.
    let clean = |yaml: &str| parse(yaml).is_ok_and(|(_, said)| said.is_empty());
    for literal in literals() {
        let body = if literal == "url" {
            "      url: http://h/x\n".to_owned()
        } else {
            format!("      url: http://h/x\n      {literal}:\n")
        };
        if clean(&format!("hooks:\n  endpoints:\n    x:\n{body}")) {
            keys.insert(format!("hooks.endpoints.<name>.{literal}"));
        }
        for inner in ["batch", "tls"] {
            if clean(&format!(
                "hooks:\n  endpoints:\n    x:\n      url: http://h/x\n      {inner}:\n        {literal}:\n"
            )) {
                keys.insert(format!("hooks.endpoints.<name>.{inner}.{literal}"));
            }
        }
    }
    for hook in oxrtc_hooks::sugar::notification_keys() {
        if clean(&format!("hooks:\n  streams:\n    x:\n      {hook}:\n")) {
            keys.insert(format!("hooks.streams.<name>.{hook}"));
        }
    }
    // `filters` holds keys of its own, each documented: it is no key itself.
    keys.remove("webrtc.filters");
    (keys, sections)
}
