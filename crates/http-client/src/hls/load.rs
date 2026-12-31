//! One request for a playlist, and what a URI in it means.

use oxrtc_core::SourceError;
use oxrtc_hls_playlist::{Context, Limits, Master, Playlist, parse_in};
use oxrtc_net::Class;
use url::Url;

use crate::client::{Client, Request};

/// What a playlist request brought.
pub(super) enum Loaded {
    Playlist(Box<Playlist>),
    /// `304`: the copy held is the current one.
    NotModified,
}

/// An answered playlist request.
pub(super) struct Answer {
    pub(super) body: Loaded,
    /// The URL that answered, redirects followed: relative URIs resolve against it.
    pub(super) url: Url,
    /// The address class it came from: what its URIs may reach (D238).
    pub(super) class: Option<Class>,
    pub(super) etag: Option<String>,
    pub(super) last_modified: Option<String>,
}

/// `GET`s a playlist and parses it; `master` is the playlist that named it,
/// for the variables it may import (`EXT-X-DEFINE`).
pub(super) async fn load(
    client: &Client,
    url: &Url,
    request: &Request,
    master: Option<&Master>,
) -> Result<Answer, SourceError> {
    let reply = client.get(url, request).await?;
    let url = reply.url().unwrap_or(url).clone();
    let class = reply.peer_class();
    let etag = reply.head().etag.clone();
    let last_modified = reply.head().last_modified.clone();
    if reply.is_not_modified() {
        return Ok(Answer { body: Loaded::NotModified, url, class, etag, last_modified });
    }
    let bytes = reply.bytes().await?;
    let context = Context { imports: master.map_or(&[], |m| m.variables.as_slice()), query: url.query() };
    let playlist =
        parse_in(&bytes, &Limits::default(), &context).map_err(|e| SourceError::Protocol(format!("hls: {e}")))?;
    Ok(Answer { body: Loaded::Playlist(Box::new(playlist)), url, class, etag, last_modified })
}

/// A URI of a playlist against the playlist's own URL (RFC 3986). Only `http`
/// and `https` are ever asked for: a playlist that names `file:` or `data:`
/// names nothing.
pub(super) fn resolve(base: &Url, reference: &str) -> Option<Url> {
    let mut url = base.join(reference).ok()?;
    url.set_fragment(None);
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uri_resolves_against_the_playlist_and_only_http_is_named() {
        let base = Url::parse("http://cam.example/a/b/index.m3u8?token=1").unwrap();
        let to = |r| resolve(&base, r).map(String::from);
        assert_eq!(to("s1.m4s").as_deref(), Some("http://cam.example/a/b/s1.m4s"));
        assert_eq!(to("../s 1.ts#x").as_deref(), Some("http://cam.example/a/s%201.ts"));
        assert_eq!(to("//other.example/s.ts").as_deref(), Some("http://other.example/s.ts"));
        for refused in ["file:///etc/passwd", "data:text/plain,a", "rtsp://cam.example/", "ftp://cam.example/s"] {
            assert_eq!(to(refused), None, "{refused}");
        }
    }
}
