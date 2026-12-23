//! `POST /api/v1/config/rollback?to=<n>` (F21G3): the stream change `n` of
//! the history touched is put back as it was just before that change.
//!
//! It is one more change, validated and applied as any other (so a source
//! that can no longer be built refuses it and nothing moves), recorded in the
//! history as a `rollback` (which a later rollback can undo in turn), and
//! carried to the file with `?persist=true`. Changes made to the same stream
//! after `n` are superseded: the answer's `stream` is what the stream holds
//! now. A source that is in both states keeps running, so the rollback of a
//! bad source restarts that source once, and a stream's readers stay.

use axum::extract::{Request, State};
use axum::http::StatusCode;

use super::write::{Turn, admit};
use super::{Answer, Meta, refuse};
use crate::ApiState;
use crate::routes::Query;

/// `POST /api/v1/config/rollback?to=<n>[&persist=true][&dry_run=true]`.
pub(crate) async fn rollback(State(state): State<ApiState>, request: Request) -> Answer {
    let meta = Meta::of(&request)?;
    admit(&state, &meta)?;
    let query = Query::of(request.uri()).map_err(|e| refuse(StatusCode::BAD_REQUEST, e.message()))?;
    let n: u64 = query
        .first("to")
        .and_then(|raw| raw.parse().ok())
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "to must be the number of a change in the history"))?;
    let change = state.config_v1.history.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(n);
    let Some(change) = change else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("no change {n} in the history (it keeps the last {})", super::history::KEEP),
        ));
    };
    let turn = Turn::begin(&state, &meta, &change.stream).await?;
    turn.commit("rollback", change.before).await
}
