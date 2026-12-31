//! `oxrtc --validate-conf [SOURCE...]` (MediaMTX's flag, also `--check`, D63,
//! F22LD3): whether the configuration would start the server, without starting
//! it, read through the pipeline a start uses (sources, `${NAME}`, merge,
//! parser) and then through what a start checks before it binds.

use std::path::Path;

use oxrtc_api::config::Layer;

use crate::listen;

/// What each source is called in the report: a file's path, `inline`, the key
/// of a `key=value` (its value may be a password and is never shown).
pub fn describe(layers: &[Layer]) -> Vec<String> {
    layers
        .iter()
        .map(|layer| match layer {
            Layer::Set { .. } => format!("{} (key=value)", layer.describe()),
            _ => layer.describe(),
        })
        .collect()
}

/// Checks the sources as a start would: they load and merge (a bad key names
/// itself, never its value), the API has a credential or the explicit opt-in
/// to none, the listen addresses are addresses, the certificates and slate
/// files read. Returns the warnings or the first error. A stream that the
/// start would refuse (and skip, saying so) is a warning of the load, and an
/// error under `app.strict`.
pub fn check_layers(layers: &[Layer]) -> Result<Vec<String>, String> {
    let redacted = |e: &dyn std::fmt::Display| oxrtc_core::spec::redact(&e.to_string());
    let loaded = oxrtc_api::config::load_layers_tree(layers).map_err(|e| redacted(&e))?;
    let config = &loaded.config;
    oxrtc_api::Auth::from_config(&config.api).map_err(|e| redacted(&e))?;
    config.profiling.auth().map_err(|e| redacted(&e))?;
    config.always_available.load().map_err(|e| redacted(&e))?;
    check_config(config)?;
    Ok(loaded.warnings)
}

/// [`check_layers`] of one file.
pub fn check_file(path: &Path) -> Result<Vec<String>, String> {
    check_layers(&[Layer::File(path.to_owned())])
}

/// What a start checks of a configuration before it binds anything, beyond
/// what the parser and [`oxrtc_api::Auth::from_config`] refuse: the listen
/// addresses are addresses and the certificates read. `--check` and a reload
/// (`F22RL1`: a candidate that a start would refuse changes nothing) run the
/// same function.
pub fn check_config(config: &oxrtc_api::config::Config) -> Result<(), String> {
    // `streams:` and `paths:` meet: a name given sources twice, a source
    // template that cannot build, a group a pattern lacks (N-PATHS-REGEX PF2).
    crate::paths::plan(config)?;
    crate::app::client_transport(config)?;
    // The speech engine's URL, method and headers (F12C3).
    crate::speech::check(&config.talk.tts)?;
    // An empty `api.listen` is no plain port when HTTPS or a Unix socket serves the API (D62).
    let served_otherwise = config.api.tls.listen.is_some() || config.api.unix_listen.is_some();
    if !(config.api.listen.trim().is_empty() && served_otherwise) {
        listen::parse("api.listen", &config.api.listen)?;
    }
    listen::parse("rtsp.listen", &config.rtsp.listen)?;
    if !config.rtmp.listen.is_empty() {
        listen::parse("rtmp.listen", &config.rtmp.listen)?;
    }
    listen::parse("webrtc.listen", &config.webrtc.listen)?;
    // The profiler's own credential and, when it has a listener of its own, its address (D152).
    config.profiling.auth().map_err(|e| e.to_string())?;
    if config.profiling.enabled && !config.profiling.listen.is_empty() {
        listen::parse("profiling.listen", &config.profiling.listen)?;
    }
    // The metrics page's own credential and, when it has a listener of its own, its address (D166).
    config.metrics.auth().map_err(|e| e.to_string())?;
    if config.metrics.enabled && !config.metrics.listen.is_empty() {
        listen::parse("metrics.listen", &config.metrics.listen)?;
    }
    // The certificates are read as a start reads them: a bad one names its key.
    if config.api.tls.server("api", oxrtc_api::ALPN).map_err(|e| e.to_string())?.is_some() {
        listen::parse("api.tls_listen", config.api.tls.listen.as_deref().unwrap_or_default())?;
    }
    if config.rtsp.tls.server("rtsp", &[]).map_err(|e| e.to_string())?.is_some() {
        listen::parse("rtsp.tls_listen", config.rtsp.tls.listen.as_deref().unwrap_or_default())?;
    }
    crate::recordings::addresses(config)?;
    // A start refuses a log file it cannot open (F22LG3, D149).
    for destination in crate::logging::sinks::destinations(&config.log).0 {
        if let crate::logging::sinks::Destination::File { path, .. } = destination {
            oxrtc_logsink::file::probe(&path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, text: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("oxrtc-check-{}-{name}.yaml", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_good_file_is_valid_and_unknown_keys_are_warnings() {
        let path = temp("good", "api: {token: t}\nstreams: {a: [\"rtsp://x/y\"]}\nnonsense: 1\n");
        let warnings = check_file(&path).unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_errors_of_a_start_are_the_errors_of_a_check() {
        for (name, text, wants) in [
            ("noauth", "log: {level: info}\n", "needs api.username"),
            ("openplayback", "api: {allow_unauthenticated: true}\nplayback: {listen: ':0'}\n", "playback.listen needs"),
            ("badplayback", "api: {token: t}\nplayback: {listen: 'nope'}\n", "playback.listen"),
            ("badlisten", "api: {token: t, listen: 'nope'}\n", "api.listen"),
            ("badrtsp", "api: {token: t}\nrtsp: {listen: ''}\n", "rtsp.listen"),
            ("badyaml", "api: [unclosed\n", "YAML"),
            ("badvalue", "api: {token: t, max_streams: hunter2}\n", "api.max_streams"),
            ("nocert", "api: {token: t, tls_listen: '127.0.0.1:0'}\n", "api.tls_cert"),
            (
                "badcert",
                "api: {token: t, tls_listen: '127.0.0.1:0', tls_cert: hunter2, tls_key: hunter2}\n",
                "api.tls_cert",
            ),
            (
                "badrtspkey",
                "api: {token: t}\nrtsp: {tls_listen: ':0', tls_cert: hunter2, tls_key: hunter2}\n",
                "rtsp.tls_cert",
            ),
        ] {
            let path = temp(name, text);
            let error = check_file(&path).unwrap_err();
            assert!(error.contains(wants), "{name}: {error}");
            assert!(!error.contains("hunter2"), "{name}: {error}");
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn https_alone_needs_no_plain_listen_address() {
        let path = temp("httpsalone", "api: {token: t, listen: '', unix_listen: /tmp/oxrtc.sock}\n");
        assert!(check_file(&path).is_ok());
        std::fs::remove_file(path).unwrap();
        let path = temp("nothing", "api: {token: t, listen: ''}\n");
        assert!(check_file(&path).unwrap_err().contains("api.listen"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_log_file_a_start_would_refuse_is_an_error_of_the_check() {
        let directory = std::env::temp_dir().display().to_string().replace('\\', "/");
        let path = temp("logdir", &format!("api: {{token: t}}\nlog: {{output: 'file:{directory}'}}\n"));
        let error = check_file(&path).unwrap_err();
        assert!(error.contains("cannot open the log file"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(check_file(Path::new("no/such/oxrtc.yaml")).is_err());
    }
}
