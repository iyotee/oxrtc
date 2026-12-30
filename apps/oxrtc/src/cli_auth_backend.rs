//! `oxrtc auth check` with `auth.method: http` (F20X4): the question is posted
//! to the backend exactly as a listener would post it, so an operator sees what
//! the backend answers, and what it is sent, before a client does.

use std::sync::Arc;
use std::time::SystemTime;

use oxrtc_auth::config::{AuthSection, Method};
use oxrtc_auth::http_backend::HttpBackend;
use oxrtc_auth::http_config::HttpBackendConfig;
use oxrtc_core::auth::{AuthRequest, Authorizer};

use crate::auth_transport::CallerTransport;
use crate::cli_auth::AuthError;

/// The verdict of the backend when the file's method is `http`; `None` when the
/// file does not name it (the users of the file then decide).
pub fn check(section: &AuthSection, request: &AuthRequest<'_>) -> Result<Option<(bool, String)>, AuthError> {
    if !section.methods.contains(&Method::Http) {
        return Ok(None);
    }
    if section.methods != [Method::Http] {
        return Err(AuthError::Check(
            "auth.method: a chain that holds http cannot be checked yet: name http alone".into(),
        ));
    }
    let config = HttpBackendConfig::from_section(section).map_err(|error| AuthError::Check(error.to_string()))?;
    let mut warnings = config.warnings().join("\n");
    if !warnings.is_empty() {
        warnings.push('\n');
    }
    let backend = HttpBackend::new(config, Arc::new(CallerTransport::new()));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let answer = runtime.block_on(backend.authorize(request));
    Ok(Some(match answer {
        Ok(grant) => {
            let ends = grant.expires_at.and_then(until).map(|at| format!(" until {at}")).unwrap_or_default();
            (true, format!("{warnings}allow: the backend let user {} through{ends}", grant.user))
        }
        Err(denied) => (false, format!("{warnings}deny: {denied}")),
    }))
}

fn until(at: SystemTime) -> Option<jiff::Timestamp> {
    jiff::Timestamp::try_from(at).ok()
}
