//! What `oxrtc --check <file>` and `POST /api/config?check` ask of a text:
//! that it parses and that it still authenticates the API (D63).

use std::path::Path;

use super::{Config, ConfigError, ExpandContext, layers, parse_file_text};

/// The streams a start would refuse and skip (it logs `streams: refused` and
/// goes on), in words, their sources redacted: a name the hub does not take, no
/// source, a source that is no spec. They are warnings of a load, so that
/// `--validate-conf` says them and `app.strict` turns them into an error: a
/// start that skips a stream the file names is a start the operator did not ask for.
pub(super) fn refused_streams(config: &Config) -> Vec<String> {
    let mut out = Vec::new();
    for (name, sources) in &config.streams {
        let why = if let Err(error) = oxrtc_core::hub::validate_name(name) {
            Some(error.to_string())
        } else if sources.is_empty() {
            Some("no source".to_owned())
        } else {
            sources.iter().enumerate().find_map(|(index, raw)| {
                oxrtc_core::SourceSpec::parse(raw).err().map(|error| format!("source {}: {error}", index + 1))
            })
        };
        if let Some(why) = why {
            let shown: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
            out.push(oxrtc_core::spec::redact(&format!("streams.{shown} {REFUSED}: {why}")));
        }
    }
    out
}

/// What [`refused_streams`] says after the stream's name; `is_strict_warning` knows it.
pub(super) const REFUSED: &str = "is refused at a start and skipped";

/// Parses `text` and checks that the API it configures has a credential (or
/// the explicit opt-in to none). Returns the configuration and one warning per
/// unknown key.
pub fn validate(text: &str) -> Result<(Config, Vec<String>), ConfigError> {
    let (config, warnings) = parse_file_text(text)?;
    crate::Auth::from_config(&config.api)?;
    super::PlaybackSection::check(&config)?;
    config.profiling.auth()?;
    config.metrics.auth()?;
    Ok((config, warnings))
}

/// [`validate`] for the file at `path`: the operator's own file, so the files
/// its `always_available:` names are read as a start reads them (F24P1).
pub fn validate_file(path: &Path) -> Result<(Config, Vec<String>), ConfigError> {
    let mut ctx = ExpandContext::from_process().checking();
    let (text, mut said) = layers::read_expanded(path, &mut ctx)?;
    let (config, warnings) = validate(&text)?;
    config.always_available.load()?;
    said.extend(warnings);
    Ok((config, said))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_with_a_credential_is_valid_and_its_unknown_keys_are_warnings() {
        let (config, warnings) = validate("api: {token: t}\nnonsense: 1\n").unwrap();
        assert_eq!(config.api.token.as_deref(), Some("t"));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn an_api_with_no_credential_is_not_valid() {
        assert!(matches!(validate("log: {level: debug}\n"), Err(ConfigError::NoAuth)));
        assert!(validate("api: {allow_unauthenticated: true}\n").is_ok());
    }

    #[test]
    fn a_bad_value_names_its_key_and_not_its_value() {
        let error =
            validate("api: {token: t, max_streams: hunter2}\n").err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("api.max_streams"), "{error}");
        assert!(!error.contains("hunter2"), "{error}");
    }

    #[test]
    fn a_slate_file_that_is_not_there_stops_the_check_naming_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oxrtc.yaml");
        std::fs::write(&path, "api: {token: t}\nalways_available:\n  streams: g\n  image: nowhere/still.png\n")
            .unwrap();
        let error = validate_file(&path).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("always_available.image: no such file"), "{error}");
        assert!(!error.contains("nowhere"), "{error}");
        // The text alone (the API's own check) reads no file.
        assert!(validate("api: {token: t}\nalways_available:\n  streams: g\n  image: nowhere/still.png\n").is_ok());
    }

    #[test]
    fn a_file_that_is_not_there_is_an_io_error() {
        assert!(matches!(validate_file(Path::new("no/such/file.yaml")), Err(ConfigError::Io { .. })));
    }
}
