//! Authentication of every API call (decision D7: loopback included).

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use oxrtc_core::auth::{Authorizer, Protocol};
use subtle::ConstantTimeEq;

use crate::ApiState;
use crate::config::{ApiConfig, ConfigError};
use crate::live::Settings;

/// Longest `Authorization` header looked at.
const MAX_AUTHORIZATION_LEN: usize = 1024;

/// Who may call the API.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    /// HTTP Basic, a bearer token, or both (either one is enough).
    Credentials {
        /// User name and password for HTTP Basic.
        basic: Option<(String, String)>,
        /// Token for `Authorization: Bearer`.
        bearer: Option<String>,
    },
    /// Anyone. Only by explicit configuration.
    Unauthenticated,
    /// Several principals, each with what it may do (F20H3): whoever the
    /// [`Authorizer`] names. Never made by [`Auth::from_config`]: the
    /// binary hands it the engine it built from the `auth:` section.
    Users(Users),
}

/// The authorizer behind [`Auth::Users`], compared by identity.
#[derive(Clone)]
pub struct Users(pub std::sync::Arc<dyn Authorizer>);

impl PartialEq for Users {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Users {}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Credentials { basic, bearer } => f
                .debug_struct("Credentials")
                .field("basic", &basic.as_ref().map(|(user, _)| (user.as_str(), "***")))
                .field("bearer", &bearer.as_ref().map(|_| "***"))
                .finish(),
            Self::Unauthenticated => f.write_str("Unauthenticated"),
            Self::Users(_) => f.write_str("Users(..)"),
        }
    }
}

impl Auth {
    /// The API as `users` decide it: logins, sessions and routes are
    /// authorized by the [`Authorizer`], each principal for what it may do.
    pub fn users(authorizer: std::sync::Arc<dyn Authorizer>) -> Self {
        Self::Users(Users(authorizer))
    }

    /// The authorizer of [`Auth::Users`].
    pub(crate) fn authorizer(&self) -> Option<&std::sync::Arc<dyn Authorizer>> {
        match self {
            Self::Users(users) => Some(&users.0),
            _ => None,
        }
    }

    /// Reads `api.username`/`api.password`/`api.token`. Refuses a half
    /// credential (a user name without its password, or the reverse), and an
    /// API with no credential at all unless `api.allow_unauthenticated` is set.
    pub fn from_config(api: &ApiConfig) -> Result<Self, ConfigError> {
        let basic = match (&api.username, &api.password) {
            (Some(user), Some(pass)) => Some((user.clone(), pass.clone())),
            (None, None) => None,
            (Some(_), None) => return Err(ConfigError::Invalid("api.username is set without api.password".into())),
            (None, Some(_)) => return Err(ConfigError::Invalid("api.password is set without api.username".into())),
        };
        let bearer = api.token.clone();
        if basic.is_none() && bearer.is_none() {
            return if api.allow_unauthenticated { Ok(Self::Unauthenticated) } else { Err(ConfigError::NoAuth) };
        }
        Ok(Self::Credentials { basic, bearer })
    }

    /// Whether the request's `Authorization` header is acceptable.
    pub fn allows(&self, headers: &HeaderMap) -> bool {
        let (basic, bearer) = match self {
            Self::Unauthenticated => return true,
            Self::Credentials { basic, bearer } => (basic, bearer),
            // The engine's question is asynchronous: `authz::gate` asks it.
            Self::Users(_) => return false,
        };
        let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else { return false };
        if value.len() > MAX_AUTHORIZATION_LEN {
            return false;
        }
        let Some((scheme, credential)) = value.trim().split_once(' ') else { return false };
        let credential = credential.trim();
        if scheme.eq_ignore_ascii_case("basic") {
            let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(credential) else { return false };
            let Some(colon) = decoded.iter().position(|&b| b == b':') else { return false };
            let (given_user, given_pass) = decoded.split_at(colon);
            basic_matches(basic.as_ref(), given_user, given_pass.get(1..).unwrap_or_default())
        } else if scheme.eq_ignore_ascii_case("bearer") {
            token_matches(bearer.as_deref(), credential.as_bytes())
        } else {
            false
        }
    }

    /// Whether a login's credential (`POST /api/login`, D58) is this API's:
    /// the token, or the user name and password, compared as the
    /// `Authorization` header's are.
    pub(crate) fn accepts_login(&self, login: &Login) -> bool {
        let (basic, bearer) = match self {
            Self::Unauthenticated => return true,
            Self::Credentials { basic, bearer } => (basic, bearer),
            Self::Users(_) => return false,
        };
        match login {
            Login::Token(token) => token_matches(bearer.as_deref(), token.as_bytes()),
            Login::Password { username, password } => {
                basic_matches(basic.as_ref(), username.as_bytes(), password.as_bytes())
            }
        }
    }

    /// Whether HTTP Basic is configured (its challenge is then the one a
    /// `401` gives).
    pub(crate) fn has_basic(&self) -> bool {
        match self {
            Self::Credentials { basic, .. } => basic.is_some(),
            Self::Users(users) => users.0.challenge(Protocol::Http).basic,
            Self::Unauthenticated => false,
        }
    }
}

/// A credential typed on the login page.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Login {
    /// The API's token.
    Token(String),
    /// The API's user name and password.
    Password {
        /// `api.username`.
        username: String,
        /// `api.password`.
        password: String,
    },
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token(_) => f.write_str("Token(***)"),
            Self::Password { username, .. } => write!(f, "Password({username:?}, ***)"),
        }
    }
}

/// The user name and password compared in constant time (both, always).
fn basic_matches(basic: Option<&(String, String)>, user: &[u8], pass: &[u8]) -> bool {
    let Some((expected_user, expected_pass)) = basic else { return false };
    bool::from(user.ct_eq(expected_user.as_bytes()) & pass.ct_eq(expected_pass.as_bytes()))
}

/// The token compared in constant time.
fn token_matches(bearer: Option<&str>, given: &[u8]) -> bool {
    let Some(token) = bearer else { return false };
    bool::from(given.ct_eq(token.as_bytes()))
}

/// The middleware: the request's `Authorization`, else the web
/// interface's session cookie from a page of this server (D58); otherwise a
/// page the browser navigates to is sent to the login page and anything
/// else is `401`.
pub(crate) async fn require(State(state): State<ApiState>, mut request: Request, next: Next) -> Response {
    let settings = state.settings();
    if let Auth::Users(users) = &*settings.auth {
        return crate::authz::gate::require(&state, &settings, &users.0, request, next).await;
    }
    if settings.auth.allows(request.headers()) {
        return next.run(request).await;
    }
    let presented = !crate::session::presented(request.headers()).is_empty();
    if presented && crate::login::session_of(&state, request.headers()) {
        request.extensions_mut().insert(crate::login::BySession);
        return next.run(request).await;
    }
    tracing::debug!(path = crate::resource::loggable(request.uri().path()), "api: unauthorized request");
    if let Some(login) = crate::login::login_page_for(&settings, &request) {
        return login;
    }
    unauthorized(&settings, request.headers())
}

/// Whether the request's credential, or the web session its cookie names,
/// passes (what [`require`] lets through).
pub(crate) fn passes(state: &ApiState, settings: &Settings, headers: &HeaderMap) -> bool {
    settings.auth.allows(headers)
        || (!crate::session::presented(headers).is_empty() && crate::login::session_of(state, headers))
}

/// The `401` of a request that is not let through, challenged as the
/// credential and the request's fetch metadata say.
pub(crate) fn unauthorized(settings: &Settings, headers: &HeaderMap) -> Response {
    let presented = !crate::session::presented(headers).is_empty();
    let mut response = (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    // A page's own request (a script's, an image's: fetch metadata other
    // than a navigation) or one whose session ended is not challenged with
    // Basic: the browser would open its own credential prompt over the page,
    // which sends the operator to the login page instead (D58).
    let mode = headers.get("sec-fetch-mode").map(|v| v.as_bytes());
    let prompts = matches!(mode, None | Some(b"navigate"));
    let challenge = if settings.auth.has_basic() && !presented && prompts { BASIC_CHALLENGE } else { BEARER_CHALLENGE };
    response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(challenge));
    response
}

/// The challenge of a `401` when HTTP Basic is configured.
pub(crate) const BASIC_CHALLENGE: &str = "Basic realm=\"oxrtc\"";
/// The challenge otherwise (a token alone, or a session that ended): no
/// browser prompts for it.
pub(crate) const BEARER_CHALLENGE: &str = "Bearer realm=\"oxrtc\"";

#[cfg(test)]
mod tests {
    use super::*;

    fn api(user: Option<&str>, pass: Option<&str>, token: Option<&str>, open: bool) -> ApiConfig {
        ApiConfig {
            username: user.map(Into::into),
            password: pass.map(Into::into),
            token: token.map(Into::into),
            allow_unauthenticated: open,
            ..ApiConfig::default()
        }
    }

    fn headers(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        h
    }

    fn basic(user: &str, pass: &str) -> String {
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")))
    }

    #[test]
    fn from_config_refuses_nothing_and_half_credentials() {
        assert!(matches!(Auth::from_config(&api(None, None, None, false)), Err(ConfigError::NoAuth)));
        assert_eq!(Auth::from_config(&api(None, None, None, true)).unwrap(), Auth::Unauthenticated);
        assert!(matches!(Auth::from_config(&api(Some("u"), None, None, false)), Err(ConfigError::Invalid(_))));
        assert!(matches!(Auth::from_config(&api(None, Some("p"), None, false)), Err(ConfigError::Invalid(_))));
        // Credentials win over the opt-in.
        let auth = Auth::from_config(&api(Some("u"), Some("p"), None, true)).unwrap();
        assert!(matches!(auth, Auth::Credentials { basic: Some(_), bearer: None }));
    }

    #[test]
    fn checks_basic_and_bearer() {
        let auth = Auth::from_config(&api(Some("admin"), Some("p:ss"), Some("tok"), false)).unwrap();
        assert!(auth.allows(&headers(&basic("admin", "p:ss"))));
        assert!(auth.allows(&headers("Bearer tok")));
        assert!(auth.allows(&headers("bearer  tok ")));
        assert!(!auth.allows(&headers(&basic("admin", "p:s"))));
        assert!(!auth.allows(&headers(&basic("admi", "p:ss"))));
        assert!(!auth.allows(&headers("Bearer to")));
        assert!(!auth.allows(&headers("Basic !!!notbase64")));
        assert!(!auth.allows(&headers("Digest x")));
        assert!(!auth.allows(&HeaderMap::new()));
        assert!(!auth.allows(&headers(&format!("Bearer {}", "t".repeat(2000)))));
        let only_basic = Auth::from_config(&api(Some("a"), Some("s3cret"), None, false)).unwrap();
        assert!(!only_basic.allows(&headers("Bearer ")));
        assert!(!format!("{only_basic:?} {auth:?}").contains("s3cret"));
        assert!(!format!("{auth:?}").contains("tok\""));
    }

    #[test]
    fn a_login_is_the_token_or_the_user_name_and_password() {
        let both = Auth::from_config(&api(Some("admin"), Some("p:ss"), Some("tok"), false)).unwrap();
        let password = |u: &str, p: &str| Login::Password { username: u.into(), password: p.into() };
        assert!(both.accepts_login(&Login::Token("tok".into())));
        assert!(both.accepts_login(&password("admin", "p:ss")));
        for wrong in
            [Login::Token("to".into()), Login::Token(String::new()), password("admin", "p:s"), password("", "")]
        {
            assert!(!both.accepts_login(&wrong), "{wrong:?}");
        }
        let token_only = Auth::from_config(&api(None, None, Some("tok"), false)).unwrap();
        assert!(token_only.accepts_login(&Login::Token("tok".into())));
        assert!(!token_only.accepts_login(&password("", "")), "no user name configured takes none");
        assert!(!token_only.has_basic() && both.has_basic());
        let basic_only = Auth::from_config(&api(Some("a"), Some("b"), None, false)).unwrap();
        assert!(!basic_only.accepts_login(&Login::Token(String::new())), "no token configured takes none");
        assert!(!format!("{:?}", Login::Token("s3cret".into())).contains("s3cret"));
        assert!(!format!("{:?}", password("u", "s3cret")).contains("s3cret"));
    }
}
