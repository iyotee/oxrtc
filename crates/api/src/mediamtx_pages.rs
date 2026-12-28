//! The pages of MediaMTX's URL layout (F11 WHIPR3): `/<name>/` the player,
//! `/<name>/publish` the browser as a camera, `/<name>` a redirect to the
//! first.
//!
//! The pages are this server's own (`stream.html`, `publish.html`), served
//! under a second address. A relative address in a page that was written for
//! the root (`ui/style.css`, `api/streams`) would resolve under `/<name>/`,
//! so the copy served here names the root as its base (`<base href="../">`,
//! a relative one: it follows a reverse proxy's prefix as every address of
//! the interface does) and carries the stream's name as a default query
//! (`<meta name="oxrtc-query">`, read by `common.js`). The policy of these two
//! answers allows that one `<base>` and nothing else; the pages' scripts and
//! styles stay this server's own.

use std::collections::HashSet;
use std::sync::OnceLock;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::ApiState;
use crate::routes::text;

/// Longest stream name a page of this layout takes, in bytes.
pub(crate) const MAX_NAME: usize = 128;

/// Which page of the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// `/<name>/`: the player (`stream.html` with `src=<name>`).
    Player,
    /// `/<name>/publish`: the browser as a camera (`publish.html` with `dst=<name>`).
    Publisher,
}

impl Page {
    fn file(self) -> &'static str {
        match self {
            Self::Player => "/stream.html",
            Self::Publisher => "/publish.html",
        }
    }

    /// The query key the page reads its stream from.
    fn key(self) -> &'static str {
        match self {
            Self::Player => "src",
            Self::Publisher => "dst",
        }
    }

    /// The page's address relative to the root, name included.
    fn address(self, name: &str) -> String {
        match self {
            Self::Player => format!("{name}/"),
            Self::Publisher => format!("{name}/publish"),
        }
    }
}

/// The first segments the routes of this server and its interface use: a
/// stream with one of these names is reachable through `/api/webrtc` only, as
/// it cannot be told from the route.
fn reserved_segments() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        let mut set: HashSet<&'static str> = ["favicon.ico", "robots.txt", "metrics", "debug", "v3", "onvif"].into();
        for row in crate::authz::table::ROWS {
            if let Some(first) = row.pattern.split('/').nth(1).filter(|s| !s.is_empty() && !s.starts_with('{')) {
                set.insert(first);
            }
        }
        for asset in crate::web::ASSETS {
            if let Some(first) = asset.path.split('/').nth(1).filter(|s| !s.is_empty()) {
                set.insert(first);
            }
        }
        set
    })
}

/// Whether `name` may be a stream's name in this layout: the grammar of a
/// name (letters, digits, `-`, `_`, `.`, at most [`MAX_NAME`] bytes, one
/// segment) and none of the first segments of the other routes.
pub(crate) fn usable(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !reserved_segments().contains(name)
}

/// Whether `segment` is the first segment of a route that is not this
/// layout's: a row of the table that starts with `{name}` does not apply to it.
pub(crate) fn reserved(segment: &str) -> bool {
    reserved_segments().contains(segment)
}

/// The name and page of `path`, when it is a page of this layout
/// (`/<name>/` or `/<name>/publish`).
pub(crate) fn page_of(path: &str) -> Option<(&str, Page)> {
    let rest = path.strip_prefix('/')?;
    let (name, tail) = rest.split_once('/')?;
    let page = match tail {
        "" => Page::Player,
        "publish" => Page::Publisher,
        _ => return None,
    };
    usable(name).then_some((name, page))
}

/// The copy of `html` that works under `/<name>/`: the root as its base, the
/// stream as the query's default, the skip link kept on the page.
pub(crate) fn rebase(html: &str, name: &str, page: Page) -> String {
    let head = html.find("<head>").map_or(0, |at| at + "<head>".len());
    let (before, after) = html.split_at(head);
    let query = format!("{}={name}", page.key());
    let own = format!("href=\"{}#main\"", page.address(name));
    let after = after.replace("href=\"#main\"", &own);
    format!("{before}\n<base href=\"../\">\n<meta name=\"oxrtc-query\" content=\"{query}\">{after}")
}

/// `GET /<name>/` and `GET /<name>/publish`.
async fn serve(state: ApiState, headers: HeaderMap, name: String, page: Page) -> Response {
    let settings = state.settings();
    if !settings.web_ui || !usable(&name) {
        return text(StatusCode::NOT_FOUND, "not found").into_response();
    }
    if state.hub.get(&name).is_none() {
        return text(StatusCode::NOT_FOUND, "stream not found").into_response();
    }
    let Some(asset) = crate::web::ASSETS.iter().find(|asset| asset.path == page.file()) else {
        return text(StatusCode::NOT_FOUND, "not found").into_response();
    };
    let html = String::from_utf8_lossy(asset.body);
    let body = axum::body::Bytes::from(rebase(&html, &name, page));
    crate::web::serve_page(asset.path, asset.kind, body, &headers, &settings.framing.directive(), true)
}

/// `GET /<name>/`.
pub(crate) async fn player(State(state): State<ApiState>, Path(name): Path<String>, headers: HeaderMap) -> Response {
    serve(state, headers, name, Page::Player).await
}

/// `GET /<name>/publish`.
pub(crate) async fn publisher(State(state): State<ApiState>, Path(name): Path<String>, headers: HeaderMap) -> Response {
    serve(state, headers, name, Page::Publisher).await
}

/// `GET /<name>`: `302` to `/<name>/`, the query kept (MediaMTX's answer,
/// measured on 1.21.3), under the proxy's prefix when there is one.
pub(crate) async fn redirect(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if !state.settings().web_ui || !usable(&name) || state.hub.get(&name).is_none() {
        let reason = if usable(&name) { "stream not found" } else { "not found" };
        return text(StatusCode::NOT_FOUND, reason).into_response();
    }
    let prefix = crate::resource::public_prefix(&state, &headers);
    let target = match uri.query() {
        Some(query) => format!("{prefix}/{name}/?{query}"),
        None => format!("{prefix}/{name}/"),
    };
    let mut response = StatusCode::FOUND.into_response();
    if let Ok(value) = HeaderValue::from_str(&target) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_plain_segment_that_no_other_route_uses() {
        for good in ["cam", "cam-1", "a.b_c", &"n".repeat(MAX_NAME)] {
            assert!(usable(good), "{good}");
        }
        for bad in ["", ".", "..", "a/b", "a b", "api", "ui", "stream", "streams", "static", "index.html", "login.html"]
        {
            assert!(!usable(bad), "{bad}");
        }
        assert!(!usable(&"n".repeat(MAX_NAME + 1)));
        assert!(!usable("favicon.ico") && !usable("v3") && !usable("metrics"));
    }

    #[test]
    fn the_pages_are_found_by_their_shape() {
        assert_eq!(page_of("/cam/"), Some(("cam", Page::Player)));
        assert_eq!(page_of("/cam/publish"), Some(("cam", Page::Publisher)));
        for no in ["/cam", "/cam/whip", "/api/", "/api/publish", "/cam/publish/", "/", "//", "/a b/"] {
            assert_eq!(page_of(no), None, "{no}");
        }
    }

    #[test]
    fn the_copy_names_the_root_the_stream_and_its_own_skip_link() {
        let html = "<head>\n<title>x</title></head><body><a class=\"skip\" href=\"#main\">Skip</a></body>";
        let copy = rebase(html, "cam", Page::Publisher);
        assert!(copy.starts_with("<head>\n<base href=\"../\">\n<meta name=\"oxrtc-query\" content=\"dst=cam\">"));
        assert!(copy.contains("href=\"cam/publish#main\""), "{copy}");
        assert!(rebase(html, "cam", Page::Player).contains("content=\"src=cam\""));
        assert!(rebase(html, "cam", Page::Player).contains("href=\"cam/#main\""));
    }
}
