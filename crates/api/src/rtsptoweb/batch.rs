//! RTSPtoWeb's batch routes (HASSHM2): `POST /streams/multi/control/add` and
//! `/delete`. Each stream is made or removed as its own route does it (the
//! same checks, the same registry, the same caps), and the answer says what
//! became of each: `200 {"status": 1|0, "payload": {"<id>": {"status": 1|0,
//! "payload": "success"|"<reason>"}}}`, status `0` overall when any failed.

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use serde_json::{Map, Value, json};

use super::answers;
use super::forms;
use crate::ApiState;

/// The batch routes.
pub fn router() -> Router<ApiState> {
    Router::new().route("/streams/multi/control/add", post(add)).route("/streams/multi/control/delete", post(delete))
}

/// What became of each stream, and whether all went well.
#[derive(Default)]
struct Outcomes {
    each: Map<String, Value>,
    failed: bool,
}

impl Outcomes {
    fn record(&mut self, id: String, outcome: Result<(), String>) {
        let result = match outcome {
            Ok(()) => json!({"status": 1, "payload": "success"}),
            Err(reason) => {
                self.failed = true;
                json!({"status": 0, "payload": oxrtc_core::spec::redact(&reason)})
            }
        };
        self.each.insert(id, result);
    }

    fn answer(self) -> Response {
        answers::json(StatusCode::OK, &json!({"status": i32::from(!self.failed), "payload": self.each}))
    }
}

async fn add(State(state): State<ApiState>, body: Bytes) -> Response {
    if let Err(stop) = super::routes::may_change(&state) {
        return stop.into();
    }
    let items = match forms::batch_add(&body) {
        Ok(items) => items,
        Err(reason) => return answers::fail(StatusCode::BAD_REQUEST, &reason),
    };
    let shim = &state.rtsp_to_web;
    let mut outcomes = Outcomes::default();
    for (id, read) in items {
        let outcome = match read {
            _ if !forms::valid_id(&id) => Err(forms::ID_RULE.to_owned()),
            Err(reason) => Err(reason),
            Ok(definition) => shim
                .registry
                .add(&state.hub, shim.settings.max_streams, shim.settings.idle, &id, &definition)
                .map_err(|refusal| refusal.parts().1.to_owned()),
        };
        outcomes.record(id, outcome);
    }
    outcomes.answer()
}

async fn delete(State(state): State<ApiState>, body: Bytes) -> Response {
    if let Err(stop) = super::routes::may_change(&state) {
        return stop.into();
    }
    let ids = match forms::batch_delete(&body) {
        Ok(ids) => ids,
        Err(reason) => return answers::fail(StatusCode::BAD_REQUEST, &reason),
    };
    let mut outcomes = Outcomes::default();
    for id in ids {
        let outcome = if forms::valid_id(&id) {
            state.rtsp_to_web.registry.remove(&state.hub, &id).map_err(|refusal| refusal.parts().1.to_owned())
        } else {
            Err(forms::ID_RULE.to_owned())
        };
        if outcome.is_ok() {
            state.preloads.release(&forms::stream_name(&id));
        }
        outcomes.record(id, outcome);
    }
    outcomes.answer()
}
