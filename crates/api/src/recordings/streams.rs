//! `GET /api/recordings` and `GET /api/recordings/segments`: the streams that
//! have recordings and the files of one, MediaMTX 1.21.3's control API v3
//! (`/v3/recordings/list` and `/v3/recordings/get/{name}`) with fields of
//! oxrtc's beside its own.

use axum::extract::{Request, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use oxrtc_playback::FileSegment;
use oxrtc_playback::answer_streams::{StreamPage, segments_json, streams_json};

use super::{add_next, answer, came_in, known, named, refused, unanswered};
use crate::ApiState;
use crate::paths_query::PathsQuery;
use crate::routes::Query;

/// `GET /api/recordings?page=&itemsPerPage=`: the streams that have
/// recordings, a page of them (`page` from 0, 100 a page as MediaMTX's v3).
/// The files shown are bounded together by `playback.max_entries`: past it a
/// stream shows its newest files and `segmentCount` says how many it has.
pub(crate) async fn streams(State(state): State<ApiState>, uri: Uri) -> Response {
    let asked = match Query::of(&uri).map_err(|e| e.message().to_owned()).and_then(|q| PathsQuery::read(&q)) {
        Ok(asked) => asked,
        Err(why) => return refused(StatusCode::BAD_REQUEST, &why),
    };
    let mut summaries = match state.recordings.catalog.streams().await {
        Ok(summaries) => summaries,
        Err(error) => return unanswered("", &error),
    };
    summaries.sort_by(|a, b| a.name.cmp(&b.name));
    let (window, page_count) = asked.window(summaries.len());
    let item_count = summaries.len();
    let mut budget = state.recordings.limits.max_entries;
    let mut items = Vec::new();
    for summary in summaries.drain(..).skip(window.start).take(window.len()) {
        let files = match state.recordings.catalog.segments(&summary.name).await {
            Ok(files) => files,
            Err(error) => return unanswered(&summary.name, &error),
        };
        let keep = files.len().min(budget);
        budget -= keep;
        let shown = files.get(files.len() - keep..).unwrap_or_default().to_vec();
        items.push(StreamPage { summary, shown });
    }
    answer(StatusCode::OK, streams_json(item_count, page_count, &items))
}

/// `GET /api/recordings/segments?src=`: the files of one stream, oldest
/// first, from `offset` for `limit` of them (at most `playback.max_entries`,
/// a `Link` header naming the rest).
pub(crate) async fn segments(State(state): State<ApiState>, request: Request) -> Response {
    let (params, name) = match named(request.uri().query()) {
        Ok(named) => named,
        Err(refusal) => return *refusal,
    };
    if let Err(refusal) = known(&state, &name).await {
        return *refusal;
    }
    let page = match params.page() {
        Ok(page) => page,
        Err(why) => return refused(StatusCode::BAD_REQUEST, &why),
    };
    let files = match state.recordings.catalog.segments(&name).await {
        Ok(files) => files,
        Err(error) => return unanswered(&name, &error),
    };
    let most = state.recordings.limits.max_entries;
    let count = page.limit.map_or(most, |limit| limit.min(most));
    let shown: Vec<FileSegment> = files.iter().skip(page.offset).take(count).copied().collect();
    let mut response = answer(StatusCode::OK, segments_json(&name, files.len(), &shown));
    let next = page.offset.saturating_add(shown.len());
    if next < files.len() {
        let origin =
            came_in(&state, request.extensions(), request.headers(), format!("{}/api/recordings", state.base_path));
        let mut target = format!("{}://{}{}/segments?src=", origin.scheme, origin.host, origin.prefix);
        oxrtc_playback::answer::query_escape(&name, &mut target);
        target.push_str(&format!("&offset={next}&limit={count}"));
        add_next(&mut response, &target);
    }
    response
}
