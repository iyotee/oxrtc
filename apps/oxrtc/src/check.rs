//! `oxrtc --check <file>` (MediaMTX's `--validate-conf`, D63): whether the
//! file would start the server, without starting it.

use std::path::Path;

use crate::listen;

/// Checks the file as a start would: it parses (a bad key names itself, never
/// its value), the API has a credential or the explicit opt-in to none, and
/// the three listen addresses are addresses. Returns the warnings (unknown
/// keys) or the first error.
pub fn check_file(path: &Path) -> Result<Vec<String>, String> {
    let redacted = |e: &dyn std::fmt::Display| oxrtc_core::spec::redact(&e.to_string());
    let (config, warnings) = oxrtc_api::config::validate_file(path).map_err(|e| redacted(&e))?;
    listen::parse("api.listen", &config.api.listen)?;
    listen::parse("rtsp.listen", &config.rtsp.listen)?;
    listen::parse("webrtc.listen", &config.webrtc.listen)?;
    Ok(warnings)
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
            ("badlisten", "api: {token: t, listen: 'nope'}\n", "api.listen"),
            ("badrtsp", "api: {token: t}\nrtsp: {listen: ''}\n", "rtsp.listen"),
            ("badyaml", "api: [unclosed\n", "YAML"),
            ("badvalue", "api: {token: t, max_streams: hunter2}\n", "api.max_streams"),
        ] {
            let path = temp(name, text);
            let error = check_file(&path).unwrap_err();
            assert!(error.contains(wants), "{name}: {error}");
            assert!(!error.contains("hunter2"), "{name}: {error}");
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(check_file(Path::new("no/such/oxrtc.yaml")).is_err());
    }
}
