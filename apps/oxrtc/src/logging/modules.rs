//! The module table: THE one place a lane names its own module (F22LG1,
//! D100). go2rtc has one flood of lines under no module at all; oxrtc splits
//! them so that `log.hls: trace` (go2rtc's own key) means what it says
//! there and nowhere else, and so a protocol lane that starts logging later
//! (RTMP, WHIP, recording, ...) gets a name here instead of merging into an
//! existing module's lines or showing up as its raw Rust crate name.

use oxrtc_rtsp_client::RETINA_LOG_TARGET;

/// Every module name a line's `[module]` may show, and the only names
/// `log.<module>` accepts (an unknown one is a warning that lists this
/// table: [`super::LogHandle::apply`]). Edited here, and only here, when a
/// lane's crate starts emitting lines of its own.
pub const MODULES: &[&str] = &[
    "api", "app", "diag", "ffmpeg", "hass", "hls", "hooks", "http", "metrics", "mjpeg", "mp4", "net", "onvif",
    "rawfmt", "record", "rest", "rtmp", "rtsp", "streams", "tplink", "webrtc",
];

/// The modules whose own lines may start with `"<module>: "` (go2rtc's
/// convention: a line logged under the binary's own target, `"rtsp:
/// listen"`, reads `[rtsp] listen`, not `[app] rtsp: listen`). Limited to
/// what the binary's callers actually write today, so a message that
/// starts with a module's name by coincidence is not mistaken for it.
const SELF_NAMED: &[&str] = &["api", "ffmpeg", "rtsp", "streams", "webrtc"];

/// The `[module]` a tracing target belongs to, in [`MODULES`]'s vocabulary.
/// A target whose crate is not named here falls through to that crate's own
/// identifier: [`tests::every_workspace_crate_that_logs_has_a_module`] fails
/// the moment that identifier is not itself one of [`MODULES`], so a new
/// crate's module is a decision made once, not a mystery read later in a log
/// file.
pub fn module(target: &str) -> &str {
    let krate = target.split("::").next().unwrap_or(target);
    match krate {
        "oxrtc_api" => api_submodule(target),
        "tower_http" | "hyper" | "hyper_util" | "axum" => "api",
        "oxrtc_rtsp_server" | "oxrtc_rtsp_client" | "oxrtc_rtsp_tunnel" => "rtsp",
        k if k == RETINA_LOG_TARGET => "rtsp",
        "oxrtc_webrtc" | "str0m" | "dimpl" => "webrtc",
        "oxrtc_ffmpeg" => "ffmpeg",
        "oxrtc_core" => "streams",
        "oxrtc_diag" => "diag",
        "oxrtc_hass" => "hass",
        "oxrtc_hooks" => "hooks",
        "oxrtc_http_client" => "http",
        "oxrtc_metrics" => "metrics",
        "oxrtc_net" | "oxrtc_rawnet" => "net",
        "oxrtc_rawfmt" => "rawfmt",
        "oxrtc_record" | "oxrtc_recstore" => "record",
        "oxrtc_rest" => "rest",
        "oxrtc_rtmp" => "rtmp",
        "oxrtc_wsd" | "oxrtc_onvif_client" | "oxrtc_onvif_server" => "onvif",
        "oxrtc_tplink" => "tplink",
        "oxrtc" => "app",
        other => other,
    }
}

/// `oxrtc_api`'s own split: HLS, MP4/fMP4 and MJPEG are their own modules
/// (go2rtc's `log.hls`, `log.mp4` and `log.mjpeg` keys read as go2rtc's own
/// do there); the rest of the crate stays `api`.
fn api_submodule(target: &str) -> &str {
    let rest = target.strip_prefix("oxrtc_api").and_then(|r| r.strip_prefix("::")).unwrap_or_default();
    match rest.split("::").next().unwrap_or_default() {
        "hls" => "hls",
        "mp4" | "fmp4" => "mp4",
        "mjpeg" => "mjpeg",
        _ => "api",
    }
}

/// An event's module and message as a line shows them: the binary's own
/// lines name their module ("rtsp: listen" under `[app]` reads `[rtsp]
/// listen`), and a message that starts with its module's own name loses it
/// ("api: stream set" under `[api]` reads `[api] stream set`).
pub fn named<'a>(target: &'a str, message: &'a str) -> (&'a str, &'a str) {
    let mut module = module(target);
    if module == "app"
        && let Some(named) = SELF_NAMED.iter().find(|m| message.strip_prefix(**m).is_some_and(|r| r.starts_with(": ")))
    {
        module = named;
    }
    // The API crate's lines all start with "api: ", whichever of its modules
    // (`hls`, `mp4`, `mjpeg`, `api`) they now belong to.
    let message =
        if target.starts_with("oxrtc_api") { message.strip_prefix("api: ").unwrap_or(message) } else { message };
    let message = message.strip_prefix(module).and_then(|m| m.strip_prefix(": ")).unwrap_or(message);
    (module, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_targets_map_to_the_table() {
        assert_eq!(module("oxrtc_api::routes"), "api");
        assert_eq!(module("oxrtc_api::hls::open"), "hls");
        assert_eq!(module("oxrtc_api::mp4"), "mp4");
        assert_eq!(module("oxrtc_api::fmp4::writer"), "mp4");
        assert_eq!(module("oxrtc_api::mjpeg"), "mjpeg");
        assert_eq!(module("oxrtc_core::slot"), "streams");
        assert_eq!(module("oxrtc_webrtc::server"), "webrtc");
        assert_eq!(module("str0m::rtp"), "webrtc");
        assert_eq!(module("oxrtc_net::listener"), "net");
        assert_eq!(module("oxrtc_rawfmt"), "rawfmt");
        assert_eq!(module("oxrtc_record::writer"), "record");
        assert_eq!(module("oxrtc_http_client"), "http");
        assert_eq!(module("oxrtc_hooks::worker"), "hooks");
        assert_eq!(module("oxrtc_onvif_server::auth"), "onvif");
        assert_eq!(module("oxrtc"), "app");
        assert_eq!(module("oxrtc::app"), "app");
        assert_eq!(module(RETINA_LOG_TARGET), "rtsp");
    }

    #[test]
    fn an_unmapped_crate_shows_its_own_name_rather_than_merging_into_another_module() {
        assert_eq!(module("some_future_crate::x"), "some_future_crate");
    }

    #[test]
    fn naming_matches_the_message_prefix_only_under_app() {
        assert_eq!(named("oxrtc::app", "rtsp: listen"), ("rtsp", "listen"));
        assert_eq!(named("oxrtc_api::routes", "api: stream set"), ("api", "stream set"));
        // The split modules of the API keep its prefix out of their lines too.
        assert_eq!(named("oxrtc_api::hls::open", "api: hls session started"), ("hls", "hls session started"));
        assert_eq!(named("oxrtc_api::mjpeg", "api: mjpeg: no transcode"), ("mjpeg", "no transcode"));
        // A coincidental prefix outside `app` is not stripped: `oxrtc_core`
        // is already `streams`, and nothing here claims "api" as its own.
        assert_eq!(named("oxrtc_core::slot", "api: not a module here"), ("streams", "api: not a module here"));
    }

    /// THE test the plan asks for (F22LG1): every workspace crate that can
    /// emit a tracing line has a module here, so a new lane's crate is named
    /// in this table the moment it starts logging, not found later folded
    /// into another module's lines or showing its bare Rust identifier.
    #[test]
    fn every_workspace_crate_that_logs_has_a_module() {
        let idents = workspace_crate_idents_with_tracing();
        assert!(idents.len() > 5, "the scan found suspiciously few crates: {idents:?}");
        for ident in idents {
            let shown = module(&ident);
            assert!(
                MODULES.contains(&shown),
                "{ident} maps to {shown:?}, which is not in MODULES: give it a module in modules.rs"
            );
        }
    }

    /// The crates under `crates/` and `apps/` that declare a dependency on
    /// the `tracing` crate itself (not merely `tracing-core` or
    /// `tracing-subscriber`, which this very crate depends on through
    /// `oxrtc-logsink` without ever emitting a line): read from each crate's
    /// own `Cargo.toml`, not hand-copied, so a new crate is caught the
    /// moment it adds the dependency, before its first line is written.
    fn workspace_crate_idents_with_tracing() -> Vec<String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."); // apps/oxrtc -> repo root
        let mut idents = Vec::new();
        for group in ["crates", "apps"] {
            let Ok(entries) = std::fs::read_dir(root.join(group)) else { continue };
            for entry in entries.flatten() {
                let manifest = entry.path().join("Cargo.toml");
                let Ok(text) = std::fs::read_to_string(&manifest) else { continue };
                if !depends_on_tracing(&text) {
                    continue;
                }
                if let Some(name) = crate_name(&text) {
                    idents.push(name.replace('-', "_"));
                }
            }
        }
        idents.sort();
        idents.dedup();
        idents
    }

    fn depends_on_tracing(manifest: &str) -> bool {
        manifest.lines().any(|line| {
            let line = line.trim_start();
            line.strip_prefix("tracing").is_some_and(|rest| rest.starts_with([' ', '=', '.']))
        })
    }

    fn crate_name(manifest: &str) -> Option<String> {
        let line = manifest.lines().find(|l| l.starts_with("name ="))?;
        let quoted = line.split('"').nth(1)?;
        Some(quoted.to_owned())
    }
}
