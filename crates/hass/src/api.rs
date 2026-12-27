//! Typed calls over a [`Client`]: what the `hass:` source asks Home Assistant.
//!
//! * `ping`: one round trip.
//! * `camera/capabilities {entity_id}`: `frontend_stream_types` (`hls`,
//!   `web_rtc`) of one camera - which modes it can serve.
//! * the camera listing: `subscribe_entities` with an include of the `camera`
//!   domain, read once (its first event is the whole table, compressed) and
//!   then ended with `unsubscribe_events`, so a big installation never ships
//!   every state; `get_states` is the bounded fallback.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::error::{HassError, tidy};
use crate::ws::Client;

/// Most cameras a listing keeps.
pub const MAX_CAMERAS: usize = 4096;
/// Most stream types one camera lists.
pub const MAX_STREAM_TYPES: usize = 8;

/// A way Home Assistant's frontend can be handed a camera's picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamType {
    /// `hls`.
    Hls,
    /// `web_rtc`.
    WebRtc,
    /// Anything else Home Assistant adds later.
    Other(String),
}

/// What `camera/capabilities` said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// `frontend_stream_types`, in Home Assistant's order.
    pub stream_types: Vec<StreamType>,
}

impl Capabilities {
    /// Whether the camera offers WebRTC through Home Assistant.
    pub fn webrtc(&self) -> bool {
        self.stream_types.contains(&StreamType::WebRtc)
    }

    /// Whether the camera offers HLS.
    pub fn hls(&self) -> bool {
        self.stream_types.contains(&StreamType::Hls)
    }
}

/// A camera entity of the instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    /// `camera.front_door`.
    pub entity_id: String,
    /// `friendly_name`, when it has one.
    pub name: Option<String>,
    /// `idle`, `streaming`, `unavailable`...
    pub state: String,
}

/// The typed calls of one connection.
#[derive(Debug, Clone)]
pub struct HassApi {
    client: Client,
}

impl HassApi {
    /// Calls over `client`.
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    /// The connection under it.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// One `ping` round trip.
    pub async fn ping(&self) -> Result<Duration, HassError> {
        let started = Instant::now();
        self.client.call("ping", Value::Null).await?;
        Ok(started.elapsed())
    }

    /// `camera/capabilities` of `entity_id`. An unknown or switched-off camera
    /// is [`HassError::NotFound`] (Home Assistant says `home_assistant_error`
    /// with "Camera not found" or "Camera is off": `components/camera/helper.py`).
    pub async fn capabilities(&self, entity_id: &str) -> Result<Capabilities, HassError> {
        let answer = match self.client.call("camera/capabilities", json!({"entity_id": entity_id})).await {
            Ok(answer) => answer,
            Err(HassError::Command { code, message })
                if code == "home_assistant_error" && message.starts_with("Camera ") =>
            {
                return Err(HassError::NotFound(format!("{entity_id}: {message}")));
            }
            Err(other) => return Err(other),
        };
        let types = answer.result.get("frontend_stream_types").and_then(Value::as_array);
        let stream_types = types
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .take(MAX_STREAM_TYPES)
                    .map(|name| match name {
                        "hls" => StreamType::Hls,
                        "web_rtc" => StreamType::WebRtc,
                        other => StreamType::Other(tidy(other)),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Capabilities { stream_types })
    }

    /// The cameras of the instance, by `subscribe_entities` (then `get_states`
    /// when that is refused).
    pub async fn cameras(&self) -> Result<Vec<CameraInfo>, HassError> {
        match self.cameras_by_subscription().await {
            Err(HassError::Command { .. }) => self.cameras_by_states().await,
            other => other,
        }
    }

    async fn cameras_by_subscription(&self) -> Result<Vec<CameraInfo>, HassError> {
        let mut subscription =
            self.client.subscribe("subscribe_entities", json!({"include": {"domains": ["camera"]}})).await?;
        let first = tokio::time::timeout(Duration::from_secs(10), subscription.events.recv()).await;
        self.client.unsubscribe(subscription);
        let event = first
            .map_err(|_| HassError::Timeout(10_000))?
            .ok_or_else(|| HassError::Closed("the listing ended".to_owned()))?;
        let table = event
            .get("a")
            .and_then(Value::as_object)
            .ok_or_else(|| HassError::Protocol("the entity listing has no table".to_owned()))?;
        let mut cameras: Vec<CameraInfo> = table
            .iter()
            .filter(|(id, _)| crate::spec::is_camera_entity(id))
            .take(MAX_CAMERAS)
            .map(|(id, entry)| CameraInfo {
                entity_id: id.clone(),
                name: entry.pointer("/a/friendly_name").and_then(Value::as_str).map(tidy),
                state: entry.get("s").and_then(Value::as_str).map(tidy).unwrap_or_default(),
            })
            .collect();
        cameras.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        Ok(cameras)
    }

    async fn cameras_by_states(&self) -> Result<Vec<CameraInfo>, HassError> {
        let answer = self.client.call("get_states", Value::Null).await?;
        let states = answer
            .result
            .as_array()
            .ok_or_else(|| HassError::Protocol("get_states did not answer a list".to_owned()))?;
        let mut cameras: Vec<CameraInfo> = states
            .iter()
            .filter_map(|s| {
                let id = s.get("entity_id")?.as_str()?;
                crate::spec::is_camera_entity(id).then(|| CameraInfo {
                    entity_id: id.to_owned(),
                    name: s.pointer("/attributes/friendly_name").and_then(Value::as_str).map(tidy),
                    state: s.get("state").and_then(Value::as_str).map(tidy).unwrap_or_default(),
                })
            })
            .take(MAX_CAMERAS)
            .collect();
        cameras.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        Ok(cameras)
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
