//! `docs/CONFIGURATION.md` held to the parser both ways (M5 F9): every key
//! the parser accepts - probed key by key, each literal of its match arms in
//! each section - is documented, every documented key is accepted, each
//! default the page gives is the crates' own, the built-in templates are the
//! FFmpeg crate's, and every example of the page parses without a warning.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use oxrtc_api::config::{self, ApiConfig, Permissions, RtspSection, WebRtcSection, parse};

const MIB: usize = 1024 * 1024;

fn workspace_file(parts: &[&str]) -> String {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", ".."].iter().chain(parts).collect();
    // A Windows checkout has CRLF line ends (`core.autocrlf`): the page is read as the repository stores it.
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

fn page() -> String {
    workspace_file(&["docs", "CONFIGURATION.md"])
}

/// The cells of a table row, split at every `|` that is not escaped.
fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut escaped = false;
    for c in line.trim().trim_start_matches('|').chars() {
        match c {
            '|' if !escaped => out.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(c),
        }
        escaped = c == '\\';
    }
    if !cell.trim().is_empty() {
        out.push(cell.trim().to_owned());
    }
    out
}

/// The first `code` of a cell.
fn code(cell: &str) -> Option<String> {
    let (_, rest) = cell.split_once('`')?;
    rest.split_once('`').map(|(inside, _)| inside.to_owned())
}

/// The rows of every table whose header is `| Key | Type | Default | ...`:
/// the key and its cells.
fn documented(page: &str) -> BTreeMap<String, Vec<String>> {
    let mut rows = BTreeMap::new();
    let mut in_keys = false;
    for line in page.lines() {
        if !line.starts_with('|') {
            in_keys = false;
            continue;
        }
        let row = cells(line);
        if row.first().map(String::as_str) == Some("Key") {
            assert_eq!(row.get(..3), Some(&["Key".to_owned(), "Type".to_owned(), "Default".to_owned()][..]), "{line}");
            in_keys = true;
            continue;
        }
        if !in_keys || row.first().is_some_and(|c| c.starts_with("---")) {
            continue;
        }
        assert_eq!(row.len(), 5, "a key's row has five cells: {line}");
        let key = code(&row[0]).unwrap_or_else(|| panic!("no key in {line}"));
        assert!(rows.insert(key.clone(), row).is_none(), "{key} documented twice");
    }
    rows
}

/// Every string literal that opens a match arm (`"name" =>`) in the parser:
/// every file of `crates/api/src/config/` and `config.rs`, so that a key read
/// in a file of its own is probed too.
fn literals() -> BTreeSet<String> {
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

fn warnings(yaml: &str) -> Vec<String> {
    parse(yaml).unwrap_or_else(|e| panic!("{yaml}: {e}")).1
}

/// The keys the parser accepts: each literal tried in each place a key goes.
fn accepted() -> (BTreeSet<String>, BTreeSet<String>) {
    let mut keys = BTreeSet::new();
    let mut sections = BTreeSet::new();
    for literal in literals() {
        if warnings(&format!("{literal}:\n")).is_empty() {
            sections.insert(literal.clone());
        }
        for section in ["api", "rtsp", "webrtc", "hls", "talk", "hass", "sources", "log", "app"] {
            // Any module's name is a key of `log:` (`log.<module>`, one row
            // for them all): only the keys that are not a module count.
            if section == "log"
                && parse(&format!("log:\n  {literal}: info\n")).unwrap().0.log.modules.contains_key(&literal)
            {
                continue;
            }
            if warnings(&format!("{section}:\n  {literal}:\n")).is_empty() {
                keys.insert(format!("{section}.{literal}"));
            }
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
    // `filters` holds keys of its own, each documented: it is no key itself.
    keys.remove("webrtc.filters");
    (keys, sections)
}

/// The rows that stand for any name: a stream, a preload, a template, a module, a variable, a path.
const ANY_NAME: [&str; 7] = [
    "streams.<name>",
    "preload.<name>",
    "publish.<name>",
    "ffmpeg.<name>",
    "log.<module>",
    "env.<NAME>",
    "paths.<name>",
];

#[test]
fn every_key_the_parser_accepts_is_documented_and_no_other() {
    let page = page();
    let documented = documented(&page);
    let (accepted, sections) = accepted();
    let named: BTreeSet<String> = documented.keys().filter(|k| !ANY_NAME.contains(&k.as_str())).cloned().collect();
    let undocumented: Vec<&String> = accepted.difference(&named).collect();
    let gone: Vec<&String> = named.difference(&accepted).collect();
    assert!(undocumented.is_empty(), "accepted by the parser, missing from docs/CONFIGURATION.md: {undocumented:?}");
    assert!(gone.is_empty(), "documented in docs/CONFIGURATION.md, not accepted by the parser: {gone:?}");
    for section in &sections {
        assert!(
            documented.keys().any(|k| k.starts_with(&format!("{section}."))),
            "the section {section}: has no documented key"
        );
        assert!(page.contains(&format!("## `{section}:`")), "the section {section}: has no heading");
    }
    for any in ANY_NAME {
        assert!(documented.contains_key(any), "{any} is not documented");
    }
    assert_eq!(sections.len(), 16, "{sections:?}");
}

#[test]
fn a_stream_and_a_template_take_any_name() {
    let (parsed, said) = parse("streams:\n  any_name: rtsp://cam/x\nffmpeg:\n  my_template: \"-c:v copy\"\n").unwrap();
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(parsed.streams, vec![("any_name".to_owned(), vec!["rtsp://cam/x".to_owned()])]);
    assert_eq!(parsed.ffmpeg.templates.get("my_template").map(String::as_str), Some("-c:v copy"));
}

fn millis(d: std::time::Duration) -> String {
    d.as_millis().to_string()
}

/// What the page must say each default is, read from the crates.
fn defaults() -> BTreeMap<&'static str, Option<String>> {
    let limits = oxrtc_core::Limits::default();
    let hls = oxrtc_api::HlsLimits::default();
    let ffmpeg = oxrtc_ffmpeg::FfmpegConfig::default();
    let api = ApiConfig::default();
    let rtsp = RtspSection::default();
    let rtsp_server = oxrtc_rtsp_server::RtspServerConfig::default();
    let webrtc = WebRtcSection::default();
    let talk = oxrtc_core::talk::TalkLimits::default();
    let hass = oxrtc_hass::settings::Settings::default();
    let allow = Permissions::default();
    let address_space = oxrtc_ffmpeg::FFMPEG_LIMITS.address_space.unwrap() as usize;
    let s = |v: &dyn ToString| Some(v.to_string());
    BTreeMap::from([
        ("api.listen", s(&config::DEFAULT_API_LISTEN)),
        ("api.username", None),
        ("api.password", None),
        ("api.token", None),
        ("api.origin", None),
        ("api.frame_ancestors", None),
        ("api.allow_unauthenticated", s(&api.allow_unauthenticated)),
        ("api.local_auth", s(&true)),
        ("api.max_connections", s(&oxrtc_api::MAX_CONNECTIONS)),
        ("api.max_connections_per_ip", s(&oxrtc_api::MAX_CONNECTIONS_PER_IP)),
        ("api.max_streams", s(&limits.max_streams)),
        ("api.max_consumers_per_stream", s(&limits.max_consumers_per_stream)),
        ("api.max_frame_mib", s(&(limits.max_frame_bytes / MIB))),
        ("api.gop_cache_mib", s(&(limits.gop_cache_bytes / MIB))),
        ("api.output_memory", s(&format!("{}%", oxrtc_core::memory::DEFAULT_FRACTION * 100.0))),
        ("api.idle_grace_ms", Some(millis(limits.idle_grace))),
        ("api.transcode_idle_grace_ms", Some(millis(limits.transcode_idle_grace))),
        ("api.allow_stream_changes", s(&allow.stream_changes)),
        ("api.allow_config_read", s(&allow.config_read)),
        ("api.allow_config_write", s(&allow.config_write)),
        ("api.allow_restart", s(&allow.restart)),
        ("api.allow_exit", s(&allow.exit)),
        ("api.allow_reload", s(&allow.reload)),
        ("api.allow_hooks_test", s(&allow.hooks_test)),
        ("api.reported_version", s(&"go2rtc")),
        ("api.web_ui", s(&api.web_ui)),
        ("api.rtsp_to_web", s(&api.rtsp_to_web.enabled)),
        ("api.rtsp_to_web_max", s(&api.rtsp_to_web.max_streams)),
        ("api.rtsp_to_web_idle_s", s(&api.rtsp_to_web.idle.as_secs())),
        ("publish.max_per_stream", s(&limits.push.max_per_stream)),
        ("publish.max_total", s(&limits.push.max_total)),
        ("rtsp.listen", s(&config::DEFAULT_RTSP_LISTEN)),
        ("rtsp.username", None),
        ("rtsp.password", None),
        ("rtsp.local_auth", s(&rtsp.local_auth)),
        ("rtsp.max_connections", s(&oxrtc_rtsp_server::DEFAULT_MAX_CONNECTIONS)),
        ("rtsp.max_connections_per_ip", s(&oxrtc_rtsp_server::DEFAULT_MAX_CONNECTIONS_PER_IP)),
        ("rtsp.transports", s(&rtsp.transports)),
        ("rtsp.client.transport", s(&rtsp.client.transport)),
        ("rtsp.client.udp_ports", Some(format!("[{}, {}]", rtsp.client.udp_ports.0, rtsp.client.udp_ports.1))),
        ("rtsp.client.udp_read_buffer_kib", s(&rtsp.client.udp_read_buffer_kib)),
        ("rtsp.client.udp_reorder_ms", s(&rtsp.client.udp_reorder_ms)),
        ("rtsp.client.bind", None),
        ("rtsp.queue_max_mib", s(&(limits.recorder_queue.max_bytes / MIB))),
        ("rtsp.queue_max_seconds", s(&limits.recorder_queue.max_age.as_secs())),
        ("webrtc.listen", s(&config::DEFAULT_WEBRTC_LISTEN)),
        ("webrtc.candidates", None),
        ("webrtc.ice_servers", None),
        ("webrtc.ice_servers[].username", None),
        ("webrtc.ice_servers[].credential", None),
        ("webrtc.filters.candidates", None),
        ("webrtc.filters.loopback", None),
        ("webrtc.filters.networks", None),
        ("webrtc.filters.interfaces", None),
        ("webrtc.filters.ips", None),
        ("webrtc.filters.udp_ports", None),
        ("webrtc.max_sessions", s(&oxrtc_webrtc::DEFAULT_MAX_SESSIONS)),
        ("webrtc.max_sessions_per_ip", s(&oxrtc_webrtc::DEFAULT_MAX_SESSIONS_PER_IP)),
        ("webrtc.max_pull_sessions", s(&oxrtc_core::DEFAULT_MAX_PULL_SESSIONS)),
        ("webrtc.pull_stun_timeout_ms", Some(millis(oxrtc_core::PeerTimeouts::default().stun_gather))),
        ("webrtc.pull_handshake_timeout_ms", Some(millis(oxrtc_core::PeerTimeouts::default().handshake))),
        ("webrtc.pull_tracks_timeout_ms", Some(millis(oxrtc_core::PeerTimeouts::default().tracks_gather))),
        ("webrtc.queue_max_mib", s(&(limits.live_queue.max_bytes / MIB))),
        ("webrtc.queue_max_seconds", s(&limits.live_queue.max_age.as_secs())),
        ("webrtc.lip_sync", s(&webrtc.lip_sync)),
        ("webrtc.max_sound_late_ms", Some(millis(oxrtc_webrtc::DEFAULT_SOUND_LATE_MAX))),
        ("webrtc.sound_lag_ms", Some(millis(oxrtc_webrtc::DEFAULT_SOUND_LAG))),
        ("webrtc.stall_hold_ms", Some(millis(oxrtc_webrtc::MAX_STALL_HOLD))),
        ("webrtc.allow_microphone", s(&webrtc.allow_microphone)),
        ("ffmpeg.bin", s(&ffmpeg.bin.display())),
        ("ffmpeg.max_processes", s(&ffmpeg.max_processes)),
        ("ffmpeg.max_memory_mib", s(&(address_space / MIB))),
        ("ffmpeg.native_audio", s(&ffmpeg.native_audio)),
        ("ffmpeg.h265_to_h264", s(&oxrtc_ffmpeg::DEFAULT_H265_TO_H264)),
        ("hls.max_sessions", s(&hls.max_sessions)),
        ("hls.max_sessions_per_ip", s(&hls.max_sessions_per_ip)),
        ("hls.max_waiting", s(&hls.max_waiting)),
        ("hls.max_waiting_per_ip", s(&hls.max_waiting_per_ip)),
        ("hls.max_wait_seconds", s(&hls.max_wait.as_secs())),
        ("api.head_timeout_seconds", s(&oxrtc_api::HEAD_TIMEOUT.as_secs())),
        ("api.idle_timeout_seconds", s(&oxrtc_api::IDLE_TIMEOUT.as_secs())),
        ("api.request_timeout_seconds", s(&oxrtc_api::QUICK_TIMEOUT.as_secs())),
        ("api.slow_request_timeout_seconds", s(&oxrtc_api::SLOW_TIMEOUT.as_secs())),
        ("rtsp.pkt_size", s(&rtsp_server.max_payload)),
        ("rtsp.request_timeout_seconds", s(&rtsp_server.request_timeout.as_secs())),
        ("rtsp.session_timeout_seconds", s(&rtsp_server.session_timeout.as_secs())),
        ("rtsp.setup_play_timeout_seconds", s(&rtsp_server.setup_play_timeout.as_secs())),
        ("hls.idle_seconds", s(&hls.idle.as_secs())),
        ("hls.segment_ms", s(&hls.segment.as_millis())),
        ("hls.part_ms", s(&hls.part.as_millis())),
        ("hls.segment_count", s(&hls.segments)),
        ("hass.verify", s(&hass.verify)),
        ("hass.mode", Some("auto".to_owned())),
        ("hass.refresh_s", s(&oxrtc_hass::settings::DEFAULT_REFRESH.as_secs())),
        ("hass.max_connections", s(&hass.max_connections)),
        ("hass.max_sessions", s(&hass.max_sessions)),
        ("hass.connect_timeout_ms", s(&hass.connect_timeout.as_millis())),
        ("hass.command_timeout_ms", s(&hass.command_timeout.as_millis())),
        ("hass.max_message_mib", s(&(hass.max_message >> 20))),
        ("hass.supervisor", s(&hass.supervisor)),
        ("talk.max_lines", s(&talk.max_total)),
        ("talk.queue_kib", s(&(talk.queue.max_bytes / 1024))),
        ("talk.queue_ms", s(&talk.queue.max_age.as_millis())),
        ("talk.max_live_seconds", s(&talk.max_duration_live.as_secs())),
        ("talk.max_play_seconds", s(&talk.max_duration_play.as_secs())),
        ("talk.idle_seconds", s(&talk.idle_timeout.as_secs())),
        ("talk.open_timeout_seconds", s(&talk.open_timeout.as_secs())),
        ("talk.probe_cache_seconds", s(&talk.probe_cache.as_secs())),
        ("talk.negative_cache_seconds", s(&talk.negative_cache.as_secs())),
        ("talk.takeover", s(&talk.takeover.as_str())),
        ("sources.udp_read_buffer_kib", s(&oxrtc_net::DEFAULT_UDP_READ_BUFFER_KIB)),
        ("sources.max_listeners", s(&oxrtc_net::DEFAULT_MAX_LISTENERS)),
        ("log.level", s(&config::DEFAULT_LOG_LEVEL)),
        ("app.reload_min_interval_ms", s(&config::DEFAULT_RELOAD_MIN_INTERVAL_MS)),
    ])
}

#[test]
fn every_default_is_the_crates_own() {
    let documented = documented(&page());
    for (key, expected) in defaults() {
        let row = documented.get(key).unwrap_or_else(|| panic!("{key} is not documented"));
        assert_eq!(code(&row[2]), expected, "the default of {key} (`{}`)", row[2]);
    }
}

#[test]
fn the_built_in_templates_are_the_ffmpeg_crates() {
    let page = page();
    let start = page.find("| Template | Arguments |").expect("the templates' table");
    let listed: Vec<(String, String)> = page[start..]
        .lines()
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .map(|line| {
            let row = cells(line);
            (code(&row[0]).unwrap(), code(&row[1]).unwrap())
        })
        .collect();
    let builtin: Vec<(String, String)> =
        oxrtc_ffmpeg::builtin_templates().map(|(name, text)| (name.to_owned(), text.to_owned())).collect();
    assert_eq!(listed, builtin);
}

#[test]
fn every_example_parses_without_a_warning() {
    let page = page();
    let mut examples = 0;
    let mut rest = page.as_str();
    while let Some(start) = rest.find("```yaml\n") {
        let body = &rest[start + 8..];
        let end = body.find("```").expect("a closed example");
        let (_, said) = parse(&body[..end]).unwrap_or_else(|e| panic!("{}: {e}", &body[..end]));
        assert!(said.is_empty(), "{said:?} in {}", &body[..end]);
        examples += 1;
        rest = &body[end + 3..];
    }
    assert!(examples >= 8, "an example per section: {examples}");
}

#[test]
fn the_other_pages_examples_parse_without_a_warning() {
    for page in [&["README.md"][..], &["docs", "SECURITY.md"], &["docs", "OUTPUTS.md"], &["docs", "BROWSERS.md"]] {
        let text = workspace_file(page);
        let mut rest = text.as_str();
        while let Some(start) = rest.find("```yaml\n") {
            let body = &rest[start + 8..];
            let end = body.find("```").expect("a closed example");
            let (_, said) = parse(&body[..end]).unwrap_or_else(|e| panic!("{page:?}: {e}: {}", &body[..end]));
            assert!(said.is_empty(), "{page:?}: {said:?} in {}", &body[..end]);
            rest = &body[end + 3..];
        }
    }
}
