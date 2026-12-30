//! From a request to the checks its route needs: the lookup in
//! [`super::table::ROWS`] and the resolution of each check's stream name.
//!
//! Pure: no grant, no decision. The enforcement (F20H1's middleware and the
//! handlers) asks [`resolve`] what must be allowed, then asks the grant.

use super::table::{Action, Check, Name, Need, Protocol, ROWS, Row};
use axum::http::Uri;

use crate::routes::Query;

/// The stream a check applies to, once the request is read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Subject {
    /// The action is not granted per stream.
    None,
    /// This stream; empty when the request names none (the handler then
    /// answers 400, and only a grant with an unrestricted path got that far).
    Named(String),
    /// A listing: the answer shows the names the grant may read.
    Listing,
    /// The stream the resource with this id belongs to, which the handler
    /// finds and then checks.
    ById(String),
}

/// One thing the credential must be allowed to do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Required {
    /// The action.
    pub action: Action,
    /// The protocol the request arrives by.
    pub protocol: Protocol,
    /// The stream.
    pub subject: Subject,
}

/// What a request needs, with its stream names read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Resolved {
    /// See [`Need::Public`].
    Public,
    /// See [`Need::Grant`].
    Grant,
    /// See [`Need::Own`].
    Own,
    /// See [`Need::Capability`].
    Capability,
    /// See [`Need::Socket`].
    Socket,
    /// Every one of these must be allowed.
    Checks(Vec<Required>),
}

/// The row of `method` and `path`: the router's pattern is matched segment
/// by segment, `{x}` standing for one non-empty segment.
pub fn row_of(method: &str, path: &str) -> Option<&'static Row> {
    let direct = ROWS.iter().find(|row| {
        row.methods.contains(&method)
            && matches(row.pattern, path)
            // A row of MediaMTX's layout does not take the first segment of
            // another route (a page of the interface, `/api`, `/stream`...).
            && !(row.pattern.starts_with("/{name}")
                && path.split('/').nth(1).is_some_and(crate::mediamtx_pages::reserved))
    });
    // A name with slashes in MediaMTX's layout: the row of the one-segment
    // route it stands for.
    direct.or_else(|| {
        let pattern = crate::mediamtx_deep::pattern(&crate::mediamtx_deep::deep(path)?);
        ROWS.iter().find(|row| row.pattern == pattern && row.methods.contains(&method))
    })
}

/// What `method path` needs: its row's, or for a file of the web interface
/// (served from a table of its own) nothing beyond a grant, nothing at all
/// for the login page's files.
pub fn classify(method: &str, path: &str) -> Option<Need> {
    if let Some(row) = row_of(method, path) {
        return Some(row.need);
    }
    if method == "GET" || method == "HEAD" {
        return crate::web::ASSETS
            .iter()
            .find(|asset| asset.path == path)
            .map(|asset| if asset.public { Need::Public } else { Need::Grant });
    }
    None
}

/// [`classify`] with the stream names of each check read from the request's
/// query and the `{id}` segments of its path. `None` for a route with no row,
/// and for a query the handlers refuse (too many pairs): both are denied.
pub fn resolve(method: &str, uri: &Uri) -> Option<Resolved> {
    let path = uri.path();
    let query = Query::of(uri).ok()?;
    let method = if method == "HEAD" { "GET" } else { method };
    let row = row_of(method, path);
    let need = match row {
        Some(row) => row.need,
        None => classify(method, path)?,
    };
    Some(match need {
        Need::Public => Resolved::Public,
        Need::Grant => Resolved::Grant,
        Need::Own => Resolved::Own,
        Need::Capability => Resolved::Capability,
        Need::Socket => Resolved::Socket,
        Need::Checks(checks) => {
            let pattern = row.map_or("", |row| row.pattern);
            Resolved::Checks(checks.iter().filter_map(|check| required(check, pattern, path, &query)).collect())
        }
    })
}

/// The check, or `None` when it applies only with a query key the request
/// lacks.
fn required(check: &Check, pattern: &str, path: &str, query: &Query) -> Option<Required> {
    if check.when_query.is_some_and(|key| query.first(key).is_none()) {
        return None;
    }
    let no_source = query.first("src").is_none_or(str::is_empty);
    if no_source && check.unless_alone.is_some_and(|key| query.first(key).is_some()) {
        return None;
    }
    let subject = match check.name {
        Name::None => Subject::None,
        Name::Query(key) => Subject::Named(query.first(key).unwrap_or_default().to_owned()),
        Name::QueryEither(first, second) => {
            Subject::Named(query.first(first).or_else(|| query.first(second)).unwrap_or_default().to_owned())
        }
        Name::QueryOrListing(key) => match query.first(key) {
            Some(name) => Subject::Named(name.to_owned()),
            None => Subject::Listing,
        },
        Name::QueryOrDerived(key) => match (query.first(key), query.first("src")) {
            (Some(name), _) => Subject::Named(name.to_owned()),
            (None, Some(src)) => Subject::Named(crate::streams::named_after(src)),
            (None, None) => Subject::Named(String::new()),
        },
        Name::ById(key) => Subject::ById(query.first(key).unwrap_or_default().to_owned()),
        Name::Param(key) => {
            let deep = crate::mediamtx_deep::deep(path).filter(|_| pattern.starts_with("/{name}"));
            Subject::Named(
                deep.map_or_else(|| param(pattern, path, key).unwrap_or_default(), |tail| tail.name.to_owned()),
            )
        }
        Name::Listing => Subject::Listing,
    };
    Some(Required { action: check.action, protocol: check.protocol, subject })
}

/// What a message of the WebSocket (`/api/ws`) needs, as the route of its
/// type does: `Read` on the stream the socket's `src` names, by the protocol
/// of the message. `None` for a type that opens nothing.
pub fn socket_message(kind: &str, name: &str) -> Option<Required> {
    let protocol = match kind {
        "webrtc" => Protocol::Webrtc,
        "hls" => Protocol::Hls,
        "mse" | "mp4" | "mjpeg" => Protocol::Http,
        _ => return None,
    };
    Some(Required { action: Action::Read, protocol, subject: Subject::Named(name.to_owned()) })
}

/// What an offer on a socket opened with `?dst=` needs (WHIPR2): `Publish`
/// on that stream by WebRTC, as `POST /api/webrtc?dst=` does, where a
/// `?src=` socket's offer needs `Read` ([`socket_message`]).
pub fn socket_publish(name: &str) -> Required {
    Required { action: Action::Publish, protocol: Protocol::Webrtc, subject: Subject::Named(name.to_owned()) }
}

/// Whether `path` is an instance of `pattern`.
pub fn matches(pattern: &str, path: &str) -> bool {
    let mut pattern = pattern.split('/');
    let mut path = path.split('/');
    loop {
        match (pattern.next(), path.next()) {
            (None, None) => return true,
            (Some(want), Some(got)) => {
                // `{*name}` (MediaMTX's `*name`, F21C3) takes the rest of the path, slashes included.
                if want.starts_with("{*") && want.ends_with('}') {
                    return !got.is_empty() || path.next().is_some();
                }
                let any = want.starts_with('{') && want.ends_with('}');
                if any && got.is_empty() || !any && want != got {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The decoded segment of `path` the `{key}` of `pattern` stands for.
fn param(pattern: &str, path: &str, key: &str) -> Option<String> {
    let want = format!("{{{key}}}");
    let (_, got) = pattern.split('/').zip(path.split('/')).find(|(segment, _)| *segment == want)?;
    let protected = got.replace('+', "%2B");
    form_urlencoded::parse(format!("k={protected}").as_bytes()).next().map(|(_, value)| value.into_owned())
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
