//! `docs/CONFIGURATION.md` held to the parser both ways (M5 F9): every key
//! the parser accepts - probed key by key, each literal of its match arms in
//! each section - is documented, every documented key is accepted, each
//! default the page gives is the crates' own, the built-in templates are the
//! FFmpeg crate's, and every example of the page parses without a warning.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

mod probe;

use oxrtc_api::config::{self, ApiConfig, Permissions, PlaybackSection, RtspSection, WebRtcSection, parse};
use probe::accepted;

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

/// The rows that stand for any name: a stream, a preload, a template, a module, a variable, a path.
const ANY_NAME: [&str; 10] = [
    "streams.<name>",
    "preload.<name>",
    "publish.<name>",
    "ffmpeg.<name>",
    "log.<module>",
    "env.<NAME>",
    "paths.<name>",
    "hooks.endpoints.<name>.headers.<header>",
    "hooks.endpoints.<name>.headers_env.<header>",
    "talk.tts.headers.<name>",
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
    assert_eq!(sections.len(), 24, "{sections:?}");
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
    let record = oxrtc_record::RecordSection::default();
    let ffmpeg = oxrtc_ffmpeg::FfmpegConfig::default();
    let api = ApiConfig::default();
    let rtsp = RtspSection::default();
    let rtsp_server = oxrtc_rtsp_server::RtspServerConfig::default();
    let webrtc = WebRtcSection::default();
    let talk = oxrtc_core::talk::TalkLimits::default();
    let sound = oxrtc_talk::Settings::default();
    let onvif = oxrtc_api::config::OnvifSection::default();
    let playback_limits = PlaybackSection::default().limits();
    let hass = oxrtc_hass::settings::Settings::default();
    let allow = Permissions::default();
    let gap = oxrtc_core::GapConfig::default();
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
        ("api.y4m_max_pixels", s(&oxrtc_core::raw_video::DEFAULT_MAX_PIXELS)),
        ("api.y4m_max_fps", s(&oxrtc_core::raw_video::DEFAULT_FPS)),
        ("api.max_streams", s(&limits.max_streams)),
        ("api.max_dynamic_streams", s(&api.streams.dynamic_streams())),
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
        ("api.allow_path_changes", s(&allow.path_changes)),
        ("api.allow_talk", s(&allow.talk)),
        ("api.allow_ingest", s(&allow.ingest)),
        ("api.ingest_max_mbit", s(&oxrtc_api::config::DEFAULT_MAX_MBIT)),
        ("api.max_ingests", s(&oxrtc_api::config::DEFAULT_MAX_INGESTS)),
        ("api.max_ingests_per_ip", s(&oxrtc_api::config::DEFAULT_MAX_PER_IP)),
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
        ("rtsp.allow_talk", s(&rtsp.allow_talk)),
        ("rtsp.max_connections", s(&oxrtc_rtsp_server::DEFAULT_MAX_CONNECTIONS)),
        ("rtsp.max_connections_per_ip", s(&oxrtc_rtsp_server::DEFAULT_MAX_CONNECTIONS_PER_IP)),
        ("rtsp.transports", s(&rtsp.transports)),
        ("rtsp.client.transport", s(&rtsp.client.transport)),
        ("rtsp.client.udp_ports", Some(format!("[{}, {}]", rtsp.client.udp_ports.0, rtsp.client.udp_ports.1))),
        ("rtsp.client.udp_read_buffer_kib", s(&rtsp.client.udp_read_buffer_kib)),
        ("rtsp.client.udp_reorder_ms", s(&rtsp.client.udp_reorder_ms)),
        ("rtsp.client.udp_silence_ms", s(&rtsp.client.udp_silence_ms)),
        ("rtsp.client.udp_grace_ms", s(&rtsp.client.udp_grace_ms)),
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
        ("webrtc.max_publishers", s(&oxrtc_webrtc::DEFAULT_MAX_PUBLISHERS)),
        ("webrtc.max_publishers_per_ip", s(&oxrtc_webrtc::DEFAULT_MAX_PUBLISHERS_PER_IP)),
        ("webrtc.publish_max_mbps", s(&oxrtc_webrtc::DEFAULT_PUBLISH_MAX_MBPS)),
        ("webrtc.track_gather_timeout_ms", Some(millis(oxrtc_webrtc::PublishConfig::default().track_gather_timeout))),
        ("webrtc.handshake_timeout_ms", Some(millis(oxrtc_webrtc::PublishConfig::default().handshake_timeout))),
        ("webrtc.max_pull_sessions", s(&oxrtc_core::DEFAULT_MAX_PULL_SESSIONS)),
        ("webrtc.pull_stun_timeout_ms", Some(millis(oxrtc_core::PeerTimeouts::default().stun_gather))),
        ("webrtc.pull_handshake_timeout_ms", Some(millis(oxrtc_core::PeerTimeouts::default().handshake))),
        ("webrtc.pull_tcp_after_ms", Some(millis(oxrtc_core::PeerTimeouts::default().tcp_after))),
        ("webrtc.pull_tracks_timeout_ms", Some(millis(oxrtc_core::PeerTimeouts::default().tracks_gather))),
        ("webrtc.pull_interfaces", None),
        ("webrtc.pull_ips", None),
        ("webrtc.pull_networks", None),
        ("webrtc.pull_loopback", None),
        ("webrtc.pull_udp_ports", None),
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
        ("ffmpeg.h265_to_h264", s(&oxrtc_ffmpeg::DEFAULT_VIDEO_FALLBACK)),
        ("ffmpeg.video_fallback", s(&oxrtc_ffmpeg::DEFAULT_VIDEO_FALLBACK)),
        ("ffmpeg.allow_files", None),
        ("ffmpeg.allow_devices", Some("false".to_owned())),
        ("ffmpeg.allow_screen", Some("false".to_owned())),
        ("ffmpeg.allow_listen", Some("false".to_owned())),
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
        ("record.enabled", s(&oxrtc_record::RecordSection::default().enabled)),
        ("record.streams", None),
        ("record.path", s(&oxrtc_record::DEFAULT_PATH)),
        ("record.format", s(&oxrtc_record::Format::default().as_str())),
        ("record.part_ms", s(&oxrtc_record::DEFAULT_PART.as_millis())),
        ("record.max_part_mib", s(&oxrtc_record::MAX_PART_MIB)),
        ("record.segment_seconds", s(&oxrtc_record::DEFAULT_SEGMENT.as_secs())),
        ("record.delete_after_seconds", s(&record.settings.delete_after.as_secs())),
        ("record.max_stream_mib", s(&(record.settings.max_stream_bytes / MIB as u64))),
        ("record.max_total_mib", s(&(record.max_total_bytes / MIB as u64))),
        ("record.min_free_mib", s(&oxrtc_record::DEFAULT_MIN_FREE_MIB)),
        ("record.max_streams", s(&oxrtc_record::DEFAULT_MAX_STREAMS)),
        ("record.fsync", s(&record.settings.fsync.as_str())),
        ("record.want", None),
        ("hass.verify", s(&hass.verify)),
        ("hass.mode", Some("auto".to_owned())),
        ("hass.refresh_s", s(&oxrtc_hass::settings::DEFAULT_REFRESH.as_secs())),
        ("hass.auth_attempts", s(&hass.auth_attempts)),
        ("hass.max_connections", s(&hass.max_connections)),
        ("hass.max_sessions", s(&hass.max_sessions)),
        ("hass.connect_timeout_ms", s(&hass.connect_timeout.as_millis())),
        ("hass.command_timeout_ms", s(&hass.command_timeout.as_millis())),
        ("hass.max_message_mib", s(&(hass.max_message >> 20))),
        ("hass.supervisor", s(&hass.supervisor_first)),
        ("hass.supervisor_url", Some(oxrtc_hass::settings::DEFAULT_SUPERVISOR_URL.to_owned())),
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
        ("talk.media_dirs", None),
        ("talk.allow_urls", s(&true)),
        ("talk.allow_private_urls", s(&true)),
        ("talk.go2rtc_input_policy", s(&false)),
        ("talk.enabled", s(&true)),
        ("talk.max_lead_ms", s(&sound.max_lead.as_millis())),
        ("talk.volume_percent", s(&((sound.volume * 100.0).round() as u32))),
        ("talk.max_per_ip", s(&oxrtc_api::config::DEFAULT_TALK_PER_IP)),
        ("onvif.enabled", s(&true)),
        ("onvif.listen", None),
        ("onvif.username", None),
        ("onvif.password", None),
        ("onvif.allow_password_text", s(&onvif.allow_password_text)),
        ("onvif.manufacturer", s(&oxrtc_onvif_server::Identity::default().manufacturer)),
        ("onvif.model", s(&oxrtc_onvif_server::Identity::default().model)),
        ("onvif.serial", None),
        ("onvif.name", s(&oxrtc_onvif_server::Identity::default().name)),
        ("onvif.location", None),
        ("onvif.host", None),
        ("onvif.scopes", None),
        ("always_available.streams", None),
        ("always_available.max_active", s(&gap.max_active)),
        ("always_available.after_ms", Some(millis(gap.after))),
        ("always_available.connect_ms", Some(millis(gap.connect))),
        ("always_available.quiet_ms", None),
        ("always_available.min_ms", Some(millis(gap.min_slate))),
        ("always_available.hold", s(&gap.hold)),
        ("always_available.recorded", s(&gap.recorded)),
        ("always_available.tracks", None),
        ("always_available.codec", s(&"same")),
        ("always_available.width", s(&gap.width)),
        ("always_available.height", s(&gap.height)),
        ("always_available.fps", None),
        ("always_available.text", None),
        ("always_available.clock", s(&gap.clock)),
        (
            "always_available.background",
            s(&format!("#{:02x}{:02x}{:02x}", gap.background[0], gap.background[1], gap.background[2])),
        ),
        (
            "always_available.foreground",
            s(&format!("#{:02x}{:02x}{:02x}", gap.foreground[0], gap.foreground[1], gap.foreground[2])),
        ),
        ("always_available.file", None),
        ("always_available.image", None),
        ("sources.udp_read_buffer_kib", s(&oxrtc_net::DEFAULT_UDP_READ_BUFFER_KIB)),
        ("sources.max_listeners", s(&oxrtc_net::DEFAULT_MAX_LISTENERS)),
        ("sources.hls_allow_private_targets", s(&false)),
        ("playback.listen", None),
        ("playback.tls_listen", None),
        ("playback.tls_cert", None),
        ("playback.tls_key", None),
        ("playback.origin", None),
        ("playback.trusted_proxies", None),
        ("playback.max_responses", s(&playback_limits.max_responses)),
        ("playback.max_responses_per_ip", s(&playback_limits.max_responses_per_ip)),
        ("playback.max_entries", s(&playback_limits.max_entries)),
        ("playback.max_duration_seconds", s(&playback_limits.max_duration.as_secs())),
        ("hooks.server_name", s(&oxrtc_hooks::section::DEFAULT_SERVER_NAME)),
        ("hooks.keepalive_seconds", s(&oxrtc_hooks::config::limits::KEEPALIVE_SECONDS.0)),
        ("hooks.unwatched_seconds", s(&oxrtc_hooks::config::limits::UNWATCHED_SECONDS.0)),
        ("hooks.source_failed_after", s(&oxrtc_hooks::config::limits::SOURCE_FAILED_AFTER.0)),
        ("hooks.shutdown_flush_ms", s(&oxrtc_hooks::config::limits::SHUTDOWN_FLUSH_MS.0)),
        ("hooks.max_in_flight", s(&oxrtc_hooks::config::limits::MAX_IN_FLIGHT.0)),
        ("hooks.allow_self", s(&false)),
        ("hooks.endpoints.<name>.timeout_ms", s(&oxrtc_hooks::config::limits::TIMEOUT_MS.0)),
        ("hooks.endpoints.<name>.connect_timeout_ms", s(&oxrtc_hooks::config::limits::CONNECT_TIMEOUT_MS.0)),
        ("hooks.endpoints.<name>.retries", s(&oxrtc_hooks::config::limits::RETRIES.0)),
        ("hooks.endpoints.<name>.retry_max_ms", s(&oxrtc_hooks::config::limits::RETRY_MAX_MS.0)),
        ("hooks.endpoints.<name>.retry_window_seconds", s(&oxrtc_hooks::config::limits::RETRY_WINDOW_SECONDS.0)),
        ("hooks.endpoints.<name>.concurrency", s(&oxrtc_hooks::config::limits::CONCURRENCY.0)),
        ("hooks.endpoints.<name>.queue", s(&oxrtc_hooks::config::limits::QUEUE.0)),
        ("hooks.endpoints.<name>.rate_per_second", s(&oxrtc_hooks::config::limits::RATE_PER_SECOND.0)),
        ("hooks.endpoints.<name>.batch.max", s(&oxrtc_hooks::config::limits::BATCH_MAX.0)),
        ("hooks.endpoints.<name>.batch.wait_ms", s(&oxrtc_hooks::config::limits::BATCH_WAIT_MS.0)),
        ("log.level", s(&config::DEFAULT_LOG_LEVEL)),
        ("app.reload_min_interval_ms", s(&config::DEFAULT_RELOAD_MIN_INTERVAL_MS)),
        ("app.watch", s(&config::DEFAULT_WATCH)),
        ("app.watch_poll_ms", s(&config::DEFAULT_WATCH_POLL_MS)),
        ("app.watch_settle_ms", s(&config::DEFAULT_WATCH_SETTLE_MS)),
        ("app.strict", s(&false)),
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

/// The page and the registry (`oxrtc_api::config::keys`) say the same about
/// every key: the same rows, the same default, the numbers of the range and
/// the summary (the first sentence of the last cell).
#[test]
fn the_page_and_the_registry_agree_on_every_row() {
    use oxrtc_api::config::keys::{self, Kind};
    let documented = documented(&page());
    let rows: BTreeSet<&str> = keys::all().map(|k| k.path).collect();
    let page_rows: BTreeSet<&str> = documented.keys().map(String::as_str).collect();
    assert_eq!(page_rows, rows, "the page's rows against the registry's");
    for key in keys::all() {
        let row = &documented[key.path];
        // The page's default is a code span, or a word for none; a few rows
        // say a computed default in words.
        let on_page = match (code(&row[2]).as_deref(), row[2].as_str()) {
            (Some("absent"), _) => None,
            (_, "empty") => key.default.filter(|d| d.is_empty()).map(str::to_owned),
            (other, _) => other.map(str::to_owned),
        };
        if key.default.is_some() || on_page.is_some() {
            assert_eq!(key.default.map(str::to_owned), on_page, "the default of {} (page: `{}`)", key.path, row[2]);
        }
        if let Kind::Int { min, max, .. } = key.kind {
            assert!(row[3].contains(&min.to_string()), "{}: the page's range `{}` lacks {min}", key.path, row[3]);
            if let Some(max) = max {
                assert!(row[3].contains(&max.to_string()), "{}: the page's range `{}` lacks {max}", key.path, row[3]);
            }
        }
        assert!(
            row[4].replace("**", "").replace("\\|", "|").contains(key.summary),
            "{}: the summary is not the page's first sentence: {}",
            key.path,
            key.summary
        );
    }
}
