//! `list`: the spans of a stream's recordings, MediaMTX 1.21.3's array.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use oxrtc_playback::answer::list_json;
use oxrtc_playback::{Page, Params, Range};

use super::{Origin, answer, came_in, known, named, refused, unanswered};
use crate::ApiState;

/// `GET /api/recordings/list`.
pub(crate) async fn list(State(state): State<ApiState>, request: Request) -> Response {
    let prefix = format!("{}/api/recordings", state.base_path);
    let origin = came_in(&state, request.extensions(), request.headers(), prefix);
    write(&state, request.uri().query(), &origin).await
}

/// The answer to a `list` of `query` that came in at `origin`.
pub(crate) async fn write(state: &ApiState, query: Option<&str>, origin: &Origin) -> Response {
    let (params, name) = match named(query) {
        Ok(named) => named,
        Err(refusal) => return *refusal,
    };
    // MediaMTX asks whether there is such a stream before it reads the times.
    if let Err(refusal) = known(state, &name).await {
        return *refusal;
    }
    let (range, page) = match asked(&params) {
        Ok(asked) => asked,
        Err(why) => return refused(StatusCode::BAD_REQUEST, &why),
    };
    let spans = match state.recordings.catalog.list(&name, range).await {
        Ok(spans) => spans,
        Err(error) => return unanswered(&name, &error),
    };
    let most = state.recordings.limits.max_entries;
    let count = page.limit.map_or(most, |limit| limit.min(most));
    let shown: Vec<_> = spans.iter().skip(page.offset).take(count).copied().collect();
    let base = format!("{}://{}{}", origin.scheme, origin.host, origin.prefix);
    let mut response = answer(StatusCode::OK, list_json(&shown, &format!("{base}/get"), &name));
    let next = page.offset.saturating_add(shown.len());
    if next < spans.len() {
        // The rest, as RFC 8288 names the next page.
        let mut link = format!("<{base}/list?path={name}&offset={next}&limit={count}");
        for (key, time) in [("start", range.start), ("end", range.end)] {
            if let Some(time) = time {
                // `+` and `:` are what a time holds that a query cannot.
                let text = time.to_string().replace('+', "%2B").replace(':', "%3A");
                link.push_str(&format!("&{key}={text}"));
            }
        }
        link.push_str(">; rel=\"next\"");
        if let Ok(link) = HeaderValue::from_str(&link) {
            response.headers_mut().insert(header::LINK, link);
        }
    }
    response
}

fn asked(params: &Params) -> Result<(Range, Page), String> {
    Ok((params.range()?, params.page()?))
}
