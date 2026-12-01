//! `stream.mp4`'s `rotate`, `scale` and the redirect of Safari (P7, D69), as
//! go2rtc 1.9.15's `internal/mp4/mp4.go` does them.
//!
//! `rotate=90|180|270` (and `0`) turns the picture by writing the video
//! track's transformation matrix in the init segment, `scale=<x>:<y>` writes
//! its pixel aspect ratio (`pasp`): the media is untouched, the player turns
//! or stretches what it shows (Chromium, Firefox and VLC read the matrix;
//! Safari does not; the aspect ratio is read by most players but not Firefox).
//! go2rtc reads both with `core.Atoi`: a value that is not a whole number is
//! 0, which turns nothing; an angle outside the four, or a scale with a side
//! that is 0 or no colon, patches nothing. Here the request is served as
//! go2rtc serves it and the log says which value was set aside.
//!
//! Safari plays no progressive MP4 stream: go2rtc answers its `stream.mp4`
//! (a `User-Agent` with ` Safari/` and no ` Chrome/`, and no `duration`)
//! with a redirect to `stream.m3u8` and the same query, plus `mp4` when it has
//! none, so that the page it was in gets HLS in fragmented MP4 instead.

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;

use crate::routes::Query;
use crate::unread::{Ignored, whole};

/// What a request asks of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Retouch {
    /// A quarter turn (90, 180, 270), nothing for 0 and for what cannot be read.
    pub rotate: Option<u16>,
    /// The pixel aspect ratio `x:y`.
    pub scale: Option<(u32, u32)>,
}

impl Retouch {
    /// The request's `rotate` and `scale`, and what was set aside.
    pub(crate) fn of(query: &Query) -> (Self, Vec<Ignored>) {
        let mut ignored = Vec::new();
        let mut retouch = Self::default();
        if let Some(value) = query.first("rotate").filter(|v| !v.is_empty()) {
            match whole(value) {
                Some(0) => {}
                Some(degrees @ (90 | 180 | 270)) => retouch.rotate = u16::try_from(degrees).ok(),
                Some(_) => ignored.push(Ignored::new("rotate", value, "ignored: 0, 90, 180 or 270 turn the picture")),
                None => ignored.push(Ignored::new("rotate", value, "ignored: not a whole number of degrees")),
            }
        }
        if let Some(value) = query.first("scale").filter(|v| !v.is_empty()) {
            let sides = value.split_once(':').and_then(|(x, y)| Some((whole(x)?, whole(y)?)));
            match sides {
                Some((x, y)) if x > 0 && y > 0 => {
                    let held = |side: u64| u32::try_from(side).unwrap_or(u32::MAX);
                    retouch.scale = Some((held(x), held(y)));
                    if held(x) as u64 != x || held(y) as u64 != y {
                        ignored.push(Ignored::new("scale", value, "read as at most 4294967295 a side"));
                    }
                }
                _ => ignored.push(Ignored::new("scale", value, "ignored: <x>:<y>, two positive whole numbers")),
            }
        }
        (retouch, ignored)
    }

    /// The init segment as the request wants it.
    pub(crate) fn apply(&self, init: Bytes) -> Bytes {
        if self.rotate.is_none() && self.scale.is_none() {
            return init;
        }
        let mut patched = init.to_vec();
        if let Some(degrees) = self.rotate {
            oxrtc_mp4::rotate(&mut patched, i64::from(degrees));
        }
        if let Some((x, y)) = self.scale {
            oxrtc_mp4::pixel_aspect(&mut patched, x, y);
        }
        Bytes::from(patched)
    }
}

/// Whether this `User-Agent` is Safari's: go2rtc's test, ` Safari/` without
/// ` Chrome/` (Chrome's and Edge's say both).
fn is_safari(headers: &HeaderMap) -> bool {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    agent.contains(" Safari/") && !agent.contains(" Chrome/")
}

/// go2rtc's answer to Safari's `stream.mp4`: `301` to `stream.m3u8?<the query>`
/// (and `&mp4` when the query has none), unless the query has `duration`.
/// `None` for every other request.
pub(crate) fn safari_redirect(headers: &HeaderMap, raw_query: &str, query: &Query) -> Option<Response> {
    if !is_safari(headers) || query.has("duration") {
        return None;
    }
    let mut target = format!("stream.m3u8?{raw_query}");
    if !query.has("mp4") {
        target.push_str("&mp4");
    }
    // Go resolves a relative target against the request's directory.
    let location = HeaderValue::from_str(&format!("/api/{target}")).ok()?;
    let body = format!("<a href=\"{}\">Moved Permanently</a>.\n\n", html_escape(&format!("/api/{target}")));
    let mut response = (StatusCode::MOVED_PERMANENTLY, body).into_response();
    let headers = response.headers_mut();
    headers.insert(header::LOCATION, location);
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    Some(response)
}

/// The escapes Go's `htmlEscape` makes in a redirect's body.
fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&#34;").replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str) -> Query {
        Query::of(&format!("/api/stream.mp4?{text}").parse().unwrap()).unwrap()
    }

    fn of(text: &str) -> (Retouch, Vec<String>) {
        let (retouch, ignored) = Retouch::of(&query(text));
        (retouch, ignored.into_iter().map(|i| i.key).collect())
    }

    fn body_of(response: Response) -> String {
        let bytes = futures_executor_block(axum::body::to_bytes(response.into_body(), 4096));
        String::from_utf8(bytes.unwrap().to_vec()).unwrap()
    }

    fn futures_executor_block<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
    }

    fn agent(text: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::USER_AGENT, HeaderValue::from_str(text).unwrap());
        headers
    }

    const SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
    const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

    #[test]
    fn rotate_and_scale_are_read_as_go2rtc_reads_them() {
        assert_eq!(of("src=x&rotate=90"), (Retouch { rotate: Some(90), scale: None }, vec![]));
        // A plus sign in a query is a space (Go's Query too): it takes `%2B` to be Atoi's plus.
        assert_eq!(of("src=x&rotate=%2B270").0.rotate, Some(270));
        assert_eq!(of("src=x&rotate=+270").0.rotate, None, "a space and 270: go2rtc's Atoi reads 0");
        assert_eq!(of("src=x&rotate=0").0, Retouch::default(), "0 turns nothing, and says nothing");
        assert_eq!(of("src=x&rotate=").1.len(), 0);
        for odd in ["45", "-90", "360", "abc", "1.5"] {
            let (retouch, ignored) = of(&format!("src=x&rotate={odd}"));
            assert_eq!((retouch.rotate, ignored), (None, vec!["rotate".to_owned()]), "{odd}");
        }
        assert_eq!(of("src=x&scale=4:3").0.scale, Some((4, 3)));
        assert_eq!(of("src=x&scale=16:9&rotate=180").0, Retouch { rotate: Some(180), scale: Some((16, 9)) });
        for odd in ["4", "4:", ":3", "0:3", "4:0", "a:b", "-4:3", "4:3:2", "4.5:3"] {
            let (retouch, ignored) = of(&format!("src=x&scale={odd}"));
            assert_eq!((retouch.scale, ignored), (None, vec!["scale".to_owned()]), "{odd}");
        }
        // A side past 32 bits is held, and said.
        assert_eq!(
            of("src=x&scale=99999999999:1"),
            (Retouch { rotate: None, scale: Some((u32::MAX, 1)) }, vec!["scale".to_owned()])
        );
        // The first value of a repeated key, as go2rtc's Get.
        assert_eq!(of("src=x&rotate=90&rotate=180").0.rotate, Some(90));
    }

    proptest::proptest! {
        /// A value of any text is read without a panic and held to what a header carries.
        #[test]
        fn any_value_is_read(rotate in "\\PC{0,40}", scale in "\\PC{0,40}") {
            let encode = |text: &str| form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
            let (retouch, _) = Retouch::of(&query(&format!("src=x&rotate={}&scale={}", encode(&rotate), encode(&scale))));
            if let Some(degrees) = retouch.rotate {
                proptest::prop_assert!(matches!(degrees, 90 | 180 | 270));
            }
            if let Some((x, y)) = retouch.scale {
                proptest::prop_assert!(x > 0 && y > 0);
            }
        }
    }

    #[test]
    fn safari_is_sent_to_hls_as_go2rtc_sends_it() {
        let redirect = |agent_text: &str, text: &str| safari_redirect(&agent(agent_text), text, &query(text));
        let response = redirect(SAFARI, "src=cam").unwrap();
        assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(response.headers()[header::LOCATION], "/api/stream.m3u8?src=cam&mp4");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
        // go2rtc's body, byte for byte (measured on 1.9.15): the resolved address, escaped.
        assert_eq!(body_of(response), "<a href=\"/api/stream.m3u8?src=cam&amp;mp4\">Moved Permanently</a>.\n\n");
        // `mp4` in the query is not added again, whatever its value.
        for with in ["src=cam&mp4", "src=cam&mp4=flac", "mp4&src=cam"] {
            let location = redirect(SAFARI, with).unwrap().headers()[header::LOCATION].to_str().unwrap().to_owned();
            assert_eq!(location, format!("/api/stream.m3u8?{with}"));
        }
        // go2rtc's own string with no query: the `?` and the `&mp4`.
        assert_eq!(redirect(SAFARI, "").unwrap().headers()[header::LOCATION], "/api/stream.m3u8?&mp4");
        // Not Safari, not redirected: Chrome and Edge say Safari too; `duration` is a recording.
        assert!(redirect(CHROME, "src=cam").is_none());
        assert!(redirect("VLC/3.0.20 LibVLC/3.0.20", "src=cam").is_none());
        assert!(redirect(SAFARI, "src=cam&duration=5").is_none());
        assert!(redirect(SAFARI, "src=cam&duration=").is_none(), "go2rtc's Has: the key is enough");
        assert!(safari_redirect(&HeaderMap::new(), "src=cam", &query("src=cam")).is_none());
    }
}
