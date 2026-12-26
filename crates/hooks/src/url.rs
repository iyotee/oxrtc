//! A hook's address, which is a secret.
//!
//! Slack, Discord, ntfy and Telegram put a token in the path of the URL a hook
//! calls; Home Assistant's webhook id is one too. So the address is never
//! shown whole: [`HookUrl`]'s `Display` and `Debug` are `scheme://host[:port]/...`
//! and nothing else, and only the transport calls [`HookUrl::expose`]. No log
//! line, error, API answer or panic message of this crate holds a path or a
//! query.

use std::fmt;

use thiserror::Error;

use crate::render::Vars;
use crate::template::{Context, Template, TemplateError};

/// Longest URL, in bytes.
pub const MAX_URL_BYTES: usize = crate::template::MAX_URL_BYTES;

/// Why an address was refused. The text never holds the address.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UrlError {
    /// No text.
    #[error("an address is not empty")]
    Empty,
    /// More than [`MAX_URL_BYTES`].
    #[error("an address of at most {MAX_URL_BYTES} bytes")]
    TooLong,
    /// A space or a control character.
    #[error("an address holds no space or control character")]
    Characters,
    /// Not `http://` or `https://`.
    #[error("the scheme is http:// or https://")]
    Scheme,
    /// `user:password@`.
    #[error("no user name or password in the address (use headers_env for a credential)")]
    Userinfo,
    /// No host, or one the parser refuses.
    #[error("the address has no valid host")]
    Host,
    /// `#...`: it is never sent.
    #[error("no fragment (`#`) in the address")]
    Fragment,
    /// The template of the address.
    #[error(transparent)]
    Template(#[from] TemplateError),
}

/// A validated `http` or `https` address.
#[derive(Clone, PartialEq, Eq)]
pub struct HookUrl {
    url: url::Url,
}

impl HookUrl {
    /// Reads an address.
    ///
    /// # Errors
    /// See [`UrlError`].
    pub fn parse(text: &str) -> Result<Self, UrlError> {
        if text.is_empty() {
            return Err(UrlError::Empty);
        }
        if text.len() > MAX_URL_BYTES {
            return Err(UrlError::TooLong);
        }
        // The `url` crate drops tabs and newlines silently; a hook's address must not hold them.
        // A backslash is a slash to the WHATWG parser for these schemes: refused, so that
        // the host this crate checks is the host a client would call.
        if text.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'\\') {
            return Err(UrlError::Characters);
        }
        // `http:///x` is host `x` to the WHATWG parser, and a mistake to anyone else.
        let after_scheme = text.split_once("://").map_or("", |(_, rest)| rest);
        if after_scheme.starts_with(['/', '?', '#']) {
            return Err(UrlError::Host);
        }
        let url = url::Url::parse(text).map_err(|error| match error {
            url::ParseError::EmptyHost
            | url::ParseError::InvalidIpv4Address
            | url::ParseError::InvalidIpv6Address
            | url::ParseError::InvalidPort
            | url::ParseError::InvalidDomainCharacter
            | url::ParseError::IdnaError => UrlError::Host,
            _ => UrlError::Scheme,
        })?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(UrlError::Scheme);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(UrlError::Userinfo);
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(UrlError::Host);
        }
        if url.fragment().is_some() {
            return Err(UrlError::Fragment);
        }
        Ok(Self { url })
    }

    /// Whether the scheme is `https`.
    #[must_use]
    pub fn is_https(&self) -> bool {
        self.url.scheme() == "https"
    }

    /// The host, an IPv6 address in brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        self.url.host_str().unwrap_or("")
    }

    /// The port: the address's own, else the scheme's.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.url.port_or_known_default().unwrap_or(0)
    }

    /// The whole address, path and query included: for the transport only.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.url.as_str()
    }
}

/// `scheme://host[:port]/...`: nothing after the authority.
impl fmt::Display for HookUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.url.scheme(), self.host())?;
        if let Some(port) = self.url.port() {
            write!(f, ":{port}")?;
        }
        f.write_str("/...")
    }
}

impl fmt::Debug for HookUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HookUrl({self})")
    }
}

/// The address of an endpoint as written in the file: a template whose
/// authority is fixed, so that where a hook goes is known at load.
#[derive(Clone, PartialEq, Eq)]
pub struct UrlTemplate {
    template: Template,
    /// What the address looks like with every value empty: `scheme://host[:port]/...`.
    shown: HookUrl,
}

impl UrlTemplate {
    /// Reads an address template, and proves the address valid by filling it
    /// with empty values.
    ///
    /// # Errors
    /// See [`UrlError`].
    pub fn parse(text: &str) -> Result<Self, UrlError> {
        if text.is_empty() {
            return Err(UrlError::Empty);
        }
        let template = Template::parse(text, Context::Url)?;
        let shown = HookUrl::parse(&template.render(&Vars::new()))?;
        Ok(Self { template, shown })
    }

    /// The address for one delivery.
    ///
    /// # Errors
    /// [`UrlError::TooLong`] when the values make it longer than
    /// [`MAX_URL_BYTES`]; the others cannot happen for a template that was read.
    pub fn render(&self, vars: &Vars) -> Result<HookUrl, UrlError> {
        let url = HookUrl::parse(&self.template.render(vars))?;
        // The authority was fixed at load: a value cannot have changed it.
        if url.host() != self.shown.host() || url.port() != self.shown.port() || url.is_https() != self.shown.is_https()
        {
            return Err(UrlError::Host);
        }
        Ok(url)
    }

    /// The address with its path and query hidden.
    #[must_use]
    pub fn shown(&self) -> &HookUrl {
        &self.shown
    }

    /// The host and port, which are literal.
    #[must_use]
    pub fn authority(&self) -> (&str, u16) {
        (self.shown.host(), self.shown.port())
    }
}

impl fmt::Display for UrlTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.shown.fmt(f)
    }
}

impl fmt::Debug for UrlTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UrlTemplate({self})")
    }
}

#[cfg(test)]
#[path = "url_tests.rs"]
mod tests;
