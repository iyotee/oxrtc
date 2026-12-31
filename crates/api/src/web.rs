//! The web interface (M5 F8): this server's own pages, written for it and
//! embedded in the binary - no framework, no build step, nothing fetched from
//! another site.
//!
//! The pages are served at the names go2rtc gives its own (`/`,
//! `index.html`, `stream.html`, `links.html`, `add.html`, `config.html`,
//! `log.html`, `net.html`), so that a link or a bookmark to one of go2rtc's
//! keeps working; their style sheet, scripts and icon under `/ui/`. They are
//! behind the API's authentication and its cross-site rule like every route
//! (`crate::auth`, `crate::cross_site`), and every answer carries a strict
//! Content-Security-Policy (scripts and styles of this server only, no inline
//! script or style, no plug-in, no other site's frame), `nosniff`, a
//! same-origin frame rule and an `ETag`. `api.web_ui: false` answers `404` for each
//! (D50), read at every request so that a reload moves it (F22RL3).

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::ApiState;

/// One embedded file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Asset {
    /// Where it is served.
    pub(crate) path: &'static str,
    /// Its `Content-Type`.
    pub(crate) kind: &'static str,
    /// Its bytes.
    pub(crate) body: &'static [u8],
    /// Served without a credential: the login page and what it needs (D58).
    pub(crate) public: bool,
}

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";

macro_rules! asset {
    ($path:literal, $file:literal, $kind:expr) => {
        Asset { path: $path, kind: $kind, body: include_bytes!(concat!("web/", $file)), public: false }
    };
    (public $path:literal, $file:literal, $kind:expr) => {
        Asset { path: $path, kind: $kind, body: include_bytes!(concat!("web/", $file)), public: true }
    };
}

/// Every file of the interface, by the path it is served at.
pub(crate) const ASSETS: &[Asset] = &[
    asset!("/", "index.html", HTML),
    asset!("/index.html", "index.html", HTML),
    asset!("/stream.html", "stream.html", HTML),
    asset!("/links.html", "links.html", HTML),
    asset!("/add.html", "add.html", HTML),
    asset!("/config.html", "config.html", HTML),
    asset!("/log.html", "log.html", HTML),
    asset!("/net.html", "net.html", HTML),
    asset!("/hooks.html", "hooks.html", HTML),
    asset!("/paths.html", "paths.html", HTML),
    asset!("/recordings.html", "recordings.html", HTML),
    asset!("/publish.html", "publish.html", HTML),
    asset!("/webrtc.html", "webrtc.html", HTML),
    asset!(public "/login.html", "login.html", HTML),
    asset!(public "/ui/style.css", "style.css", CSS),
    asset!(public "/ui/login.js", "login.js", JS),
    asset!("/ui/common.js", "common.js", JS),
    asset!("/ui/streams.js", "streams.js", JS),
    asset!("/ui/session.js", "session.js", JS),
    asset!("/ui/player.js", "player.js", JS),
    asset!("/ui/talk_parts.js", "talk_parts.js", JS),
    asset!("/ui/talk.js", "talk.js", JS),
    asset!("/ui/hls.js", "hls.js", JS),
    asset!("/ui/links.js", "links.js", JS),
    asset!("/ui/add_finders.js", "add_finders.js", JS),
    asset!("/ui/add_virtual.js", "add_virtual.js", JS),
    asset!("/ui/add.js", "add.js", JS),
    asset!("/ui/config.js", "config.js", JS),
    asset!("/ui/log.js", "log.js", JS),
    asset!("/ui/net.js", "net.js", JS),
    asset!("/ui/hooks.js", "hooks.js", JS),
    asset!("/ui/paths.js", "paths.js", JS),
    asset!("/ui/recordings_parts.js", "recordings_parts.js", JS),
    asset!("/ui/recordings_timeline.js", "recordings_timeline.js", JS),
    asset!("/ui/recordings.js", "recordings.js", JS),
    asset!("/ui/recordings.css", "recordings.css", CSS),
    asset!("/ui/whip_parts.js", "whip_parts.js", JS),
    asset!("/ui/whip.js", "whip.js", JS),
    asset!("/ui/publish.js", "publish.js", JS),
    asset!("/ui/publish_capture.js", "publish_capture.js", JS),
    asset!("/ui/selftest.js", "selftest.js", JS),
    asset!("/ui/webrtc_parts.js", "webrtc_parts.js", JS),
    asset!("/ui/webrtc.js", "webrtc.js", JS),
    asset!("/ui/webrtc.css", "webrtc.css", CSS),
    asset!(public "/ui/icon.svg", "icon.svg", SVG),
    asset!(public "/ui/logo-light.svg", "logo-light.svg", SVG),
    asset!(public "/ui/logo-dark.svg", "logo-dark.svg", SVG),
];

/// The paths of the interface (for the documents and the tests).
pub fn paths() -> impl Iterator<Item = &'static str> {
    ASSETS.iter().map(|a| a.path)
}

/// The interface's routes behind the credential (`public` false) or
/// without it (`public` true: the login page, its script, the style sheet,
/// the icon and the logo): `GET` (and so `HEAD`) of each file.
/// The sites that may frame them (`api.frame_ancestors`) and whether they
/// are served at all (`api.web_ui`) are read from the settings of each
/// request, so that a reload moves both (F22RL3); with the interface off a
/// file answers as any path that is not one does.
pub(crate) fn router(public: bool) -> Router<ApiState> {
    ASSETS.iter().filter(|asset| asset.public == public).fold(Router::new(), |router, asset| {
        let asset = *asset;
        router.route(
            asset.path,
            get(move |State(state): State<ApiState>, headers: HeaderMap| async move {
                let settings = state.settings();
                if !settings.web_ui {
                    // As any path that is not a page answers behind the
                    // credential: `401` without it, `404` with it.
                    return if crate::auth::passes(&state, &settings, &headers) {
                        crate::routes::text(StatusCode::NOT_FOUND, "not found").into_response()
                    } else {
                        crate::auth::unauthorized(&settings, &headers)
                    };
                }
                serve(asset, &headers, &settings.framing.directive())
            }),
        )
    })
}

/// Whether `path` is a page of the interface behind the credential (one a
/// browser without it is sent to the login page from, D58).
pub(crate) fn is_page(path: &str) -> bool {
    ASSETS.iter().any(|asset| asset.path == path && asset.kind == HTML && !asset.public)
}

/// Longest `Host` written into the policy's WebSocket sources.
const MAX_HOST: usize = 255;

/// The request's `Host` when it is a plain authority (a name or an address
/// and a port): what the policy may name as this server's WebSocket origin.
fn host_of(headers: &HeaderMap) -> Option<&str> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let plain = !host.is_empty()
        && host.len() <= MAX_HOST
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'));
    plain.then_some(host)
}

/// The Content-Security-Policy of every file: this server's own scripts and
/// styles only (no inline script, no inline style, no `eval`), media from
/// this server and the `blob:` URLs MSE plays from, requests and
/// WebSockets to this server only, no plug-in, no `<base>`, forms posted
/// here only, and framed by this server's own pages only unless
/// `frame_ancestors` (the directive of `api.frame_ancestors`, D59) names
/// more. A browser that does not take `'self'` for a WebSocket (CSP level 2)
/// gets the request's own host for `ws:` and `wss:`.
pub(crate) fn content_security_policy(headers: &HeaderMap, frame_ancestors: &str) -> String {
    let sockets = host_of(headers).map(|host| format!(" ws://{host} wss://{host}")).unwrap_or_default();
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; media-src 'self' blob:; \
         connect-src 'self'{sockets}; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
         {frame_ancestors}"
    )
}

/// FNV-1a over the bytes: the file's `ETag`.
pub(crate) fn tag_of(body: &[u8]) -> String {
    let hash = body
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3));
    format!("\"{hash:016x}\"")
}

/// Whether `If-None-Match` names `tag` (or `*`).
pub(crate) fn not_modified(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|v| v == "*" || v.strip_prefix("W/").unwrap_or(v) == tag)
}

/// The pages that turn the browser into a camera (`publish.html`, and go2rtc's
/// `webrtc.html` that does so for `?dst=`): the only ones the policy lets capture,
/// and the only ones whose own frame may ask for it.
const CAPTURE_PAGES: [&str; 2] = ["/publish.html", "/webrtc.html"];

/// The player, whose Talk control sends this browser's microphone to a camera's
/// speaker (F12B3): its own origin may open the microphone, and nothing else.
const TALK_PAGE: &str = "/stream.html";

/// The player's: the microphone, for this origin (an embedding page that
/// `frame-ancestors` let in may delegate it with `allow="microphone"`).
const TALK_PERMISSIONS: &str =
    "camera=(), microphone=(self), display-capture=(), geolocation=(), payment=(), usb=(), fullscreen=(self)";

/// The `Permissions-Policy` of every file but the player and the capture
/// pages: no camera, no microphone, no screen, so a page of another site that frames one of them
/// cannot ask for any (and an embedding page cannot delegate it).
const PERMISSIONS: &str =
    "camera=(), microphone=(), display-capture=(), geolocation=(), payment=(), usb=(), fullscreen=(self)";
/// The capture pages': their own origin may capture, and an embedding page may
/// delegate it with `allow="camera; microphone; display-capture"` (the
/// delegation only reaches a frame the `frame-ancestors` directive let in).
const CAPTURE_PERMISSIONS: &str =
    "camera=(self), microphone=(self), display-capture=(self), geolocation=(), payment=(), usb=(), fullscreen=(self)";

/// The policy and the permissions of one file: a capture page's policy also
/// names `mediastream:` for media (the camera's own stream in its preview).
pub(crate) fn policy_of(path: &str, headers: &HeaderMap, frame_ancestors: &str) -> (String, &'static str) {
    let policy = content_security_policy(headers, frame_ancestors);
    if CAPTURE_PAGES.contains(&path) {
        (policy.replacen("media-src 'self' blob:", "media-src 'self' blob: mediastream:", 1), CAPTURE_PERMISSIONS)
    } else if path == TALK_PAGE {
        (policy, TALK_PERMISSIONS)
    } else {
        (policy, PERMISSIONS)
    }
}

fn serve(asset: Asset, headers: &HeaderMap, frame_ancestors: &str) -> Response {
    serve_page(asset.path, asset.kind, axum::body::Bytes::from_static(asset.body), headers, frame_ancestors, false)
}

/// A file as every answer of the interface carries it. `rebased`: the body
/// names its own `<base>` (the pages under `/<name>/`, F11 WHIPR3), which the
/// policy then allows, to this server's origin.
pub(crate) fn serve_page(
    path: &str,
    kind: &'static str,
    body: axum::body::Bytes,
    headers: &HeaderMap,
    frame_ancestors: &str,
    rebased: bool,
) -> Response {
    let tag = tag_of(&body);
    let mut response =
        if not_modified(headers, &tag) { StatusCode::NOT_MODIFIED.into_response() } else { body.into_response() };
    let out = response.headers_mut();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    let (mut policy, permissions) = policy_of(path, headers, frame_ancestors);
    if rebased {
        policy = policy.replacen("base-uri 'none'", "base-uri 'self'", 1);
    }
    if let Ok(policy) = HeaderValue::from_str(&policy) {
        out.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    out.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // Kept when the policy lets other sites frame the page: a browser that
    // reads `frame-ancestors` follows it and leaves this header aside (CSP
    // level 2; measured in headless Edge 158), and one that reads only this
    // header refuses every other site.
    out.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    out.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    out.insert("cross-origin-opener-policy", HeaderValue::from_static("same-origin"));
    out.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    out.insert("permissions-policy", HeaderValue::from_static(permissions));
    // Asked again each time, answered 304 while the binary is the same.
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(tag) = HeaderValue::from_str(&tag) {
        out.insert(header::ETAG, tag);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELF: &str = "frame-ancestors 'self'";

    fn with(name: header::HeaderName, value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(name, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn the_policy_names_a_plain_host_for_websockets_and_nothing_else() {
        let policy = content_security_policy(&with(header::HOST, "192.168.1.10:1984"), SELF);
        assert!(policy.contains("connect-src 'self' ws://192.168.1.10:1984 wss://192.168.1.10:1984;"), "{policy}");
        let policy = content_security_policy(&with(header::HOST, "[::1]:1984"), SELF);
        assert!(policy.contains("ws://[::1]:1984"), "{policy}");
        for bad in ["evil; script-src *", "a b", "x'y", &"h".repeat(300)] {
            let policy = content_security_policy(&with(header::HOST, bad), SELF);
            assert!(policy.contains("connect-src 'self';"), "{bad}: {policy}");
        }
        assert!(content_security_policy(&HeaderMap::new(), SELF).contains("connect-src 'self';"));
    }

    #[test]
    fn the_policy_allows_no_inline_code_and_no_other_site() {
        let policy = content_security_policy(&HeaderMap::new(), SELF);
        assert!(!policy.contains("unsafe"), "{policy}");
        assert!(!policy.contains('*'), "{policy}");
        assert!(!policy.contains("http"), "{policy}");
        for directive in ["default-src 'none'", "script-src 'self'", "style-src 'self'", "frame-ancestors 'self'"] {
            assert!(policy.contains(directive), "{directive}: {policy}");
        }
    }

    #[test]
    fn only_the_capture_pages_may_capture_and_their_policy_names_the_camera_stream() {
        let headers = HeaderMap::new();
        let (policy, permissions) = policy_of("/publish.html", &headers, SELF);
        assert!(policy.contains("media-src 'self' blob: mediastream:;"), "{policy}");
        assert_eq!(policy.matches("mediastream:").count(), 1, "{policy}");
        assert!(!policy.contains("unsafe") && !policy.contains('*'), "{policy}");
        for grant in ["camera=(self)", "microphone=(self)", "display-capture=(self)"] {
            assert!(permissions.contains(grant), "{grant}: {permissions}");
        }
        for asset in ASSETS.iter().filter(|a| !CAPTURE_PAGES.contains(&a.path) && a.path != TALK_PAGE) {
            let (policy, permissions) = policy_of(asset.path, &headers, SELF);
            assert!(!policy.contains("mediastream:"), "{}: {policy}", asset.path);
            for denied in ["camera=()", "microphone=()", "display-capture=()"] {
                assert!(permissions.contains(denied), "{}: {denied} not in {permissions}", asset.path);
            }
        }
    }

    #[test]
    fn the_player_may_open_the_microphone_and_nothing_else() {
        let (policy, permissions) = policy_of(TALK_PAGE, &HeaderMap::new(), SELF);
        assert!(permissions.contains("microphone=(self)"), "{permissions}");
        for denied in ["camera=()", "display-capture=()", "geolocation=()"] {
            assert!(permissions.contains(denied), "{denied}: {permissions}");
        }
        // The page plays no capture of its own: the policy is every other page's.
        assert_eq!(policy, content_security_policy(&HeaderMap::new(), SELF));
    }

    #[test]
    fn a_tag_is_matched_strong_weak_listed_or_starred() {
        let tag = tag_of(b"abc");
        assert_eq!(tag.len(), 18);
        assert_ne!(tag, tag_of(b"abd"));
        assert!(not_modified(&with(header::IF_NONE_MATCH, &tag), &tag));
        assert!(not_modified(&with(header::IF_NONE_MATCH, &format!("W/{tag}")), &tag));
        assert!(not_modified(&with(header::IF_NONE_MATCH, &format!("\"x\", {tag}")), &tag));
        assert!(not_modified(&with(header::IF_NONE_MATCH, "*"), &tag));
        assert!(!not_modified(&with(header::IF_NONE_MATCH, "\"x\""), &tag));
        assert!(!not_modified(&HeaderMap::new(), &tag));
    }

    #[test]
    fn only_the_login_page_and_what_it_needs_are_public() {
        let public: Vec<&str> = ASSETS.iter().filter(|a| a.public).map(|a| a.path).collect();
        assert_eq!(
            public,
            ["/login.html", "/ui/style.css", "/ui/login.js", "/ui/icon.svg", "/ui/logo-light.svg", "/ui/logo-dark.svg"]
        );
        assert!(is_page("/") && is_page("/stream.html") && is_page("/config.html"));
        assert!(!is_page("/login.html") && !is_page("/ui/common.js") && !is_page("/api") && !is_page("/nope.html"));
        let login = std::str::from_utf8(ASSETS.iter().find(|a| a.path == "/login.html").unwrap().body).unwrap();
        for part in login.split("src=\"").skip(1).chain(login.split("href=\"").skip(1)) {
            let target = part.split('"').next().unwrap();
            if target.starts_with('#') {
                continue;
            }
            assert!(
                public.contains(&format!("/{target}").as_str()),
                "the login page needs {target}, which is not public"
            );
        }
    }

    #[test]
    fn every_file_is_served_once_and_every_page_names_only_files_served_here() {
        let mut seen = std::collections::HashSet::new();
        for asset in ASSETS {
            assert!(seen.insert(asset.path), "{} twice", asset.path);
            assert!(!asset.body.is_empty(), "{} is empty", asset.path);
        }
        for asset in ASSETS.iter().filter(|a| a.kind == HTML) {
            let page = std::str::from_utf8(asset.body).unwrap();
            assert!(!page.contains("<script>"), "{}: an inline script", asset.path);
            assert!(!page.contains("style="), "{}: an inline style", asset.path);
            assert!(!page.contains("://"), "{}: a link to another site", asset.path);
            for part in page.split("src=\"").skip(1).chain(page.split("href=\"").skip(1)) {
                let target = part.split('"').next().unwrap();
                let file = target.split('?').next().unwrap();
                // The API's own routes, which every page reads.
                if file.is_empty() || file.starts_with('#') || file.starts_with("api/") {
                    continue;
                }
                assert!(
                    seen.contains(format!("/{file}").as_str()),
                    "{} names {target}, which is not served",
                    asset.path
                );
            }
        }
    }
}
