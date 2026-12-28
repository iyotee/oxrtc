//! One request, from an endpoint's rule and the events it carries: the
//! address, the headers, the body and the signature. Pure: no clock of its
//! own, no I/O.

use std::time::Duration;

use bytes::Bytes;
use serde_json::Value;

use crate::config::{Body, Endpoint, Method};
use crate::event::{HookEvent, ServerInfo, random_hex};
use crate::render::{Vars, form_encode};
use crate::rfc3339;
use crate::scrub::url_needles;
use crate::secret::Secret;
use crate::sign::signature_header;
use crate::template::Var;
use crate::transport::HookRequest;
use crate::url::UrlError;

/// What an endpoint read from the environment at load.
#[derive(Debug, Clone, Default)]
pub struct EndpointEnv {
    /// `headers_env`: the header and its value.
    pub headers: Vec<(String, String)>,
    /// The signing secrets, the current one first.
    pub secrets: Vec<Secret>,
    /// Every value read: never to appear in a log or an answer.
    pub values: Vec<String>,
}

/// One event of a request, with what the rule captured.
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    /// The event.
    pub event: &'a HookEvent,
    /// The groups the stream selector captured.
    pub groups: &'a [String],
    /// Attempts that failed before this one.
    pub failed: u32,
}

/// A request ready to send.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// What the transport sends.
    pub request: HookRequest,
    /// The pieces of the address that an answer must not be allowed to echo.
    pub needles: Vec<String>,
    /// This attempt's number, from 1.
    pub attempt: u32,
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The values of a delivery: the event's own fields, and every data field
/// that has a variable of its name (`reader_type`, `source_id`, `query`...).
#[must_use]
pub fn vars_of(item: &Item<'_>, server_name: &str) -> Vars {
    let event = item.event;
    let mut vars = Vars::new();
    vars.set(Var::Event, event.type_name())
        .set(Var::EventId, event.id.clone())
        .set(Var::Time, rfc3339::format(event.time_ms))
        .set(Var::TimeUnix, (event.time_ms / 1000).to_string())
        .set(Var::Seq, event.seq.to_string())
        .set(Var::Server, server_name)
        .set(Var::Stream, event.stream.clone().unwrap_or_default())
        .set(Var::Attempt, (item.failed + 1).to_string());
    vars.set_groups(item.groups);
    for (key, value) in &event.data {
        if let Some(var) = Var::from_name(key) {
            vars.set(var, text_of(value));
        }
    }
    vars
}

fn flatten(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) if !prefix.is_empty() || !map.is_empty() => {
            for (key, inner) in map {
                let name = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
                flatten(&name, inner, out);
            }
        }
        other => out.push((prefix.to_owned(), text_of(other))),
    }
}

fn form_body(envelope: &Value) -> String {
    let mut pairs = Vec::new();
    flatten("", envelope, &mut pairs);
    pairs.iter().map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v))).collect::<Vec<_>>().join("&")
}

/// The request for `items` (one event, or a batch of them), the `attempt`th
/// time. `now_secs` stamps the signature.
///
/// # Errors
/// The address a template made is not valid (a value that grew it past 2 KiB).
pub fn prepare(
    endpoint: &Endpoint,
    env: &EndpointEnv,
    server: ServerInfo<'_>,
    boot_id: &str,
    items: &[Item<'_>],
    now_secs: u64,
) -> Result<Prepared, UrlError> {
    let first = items.first().ok_or(UrlError::Empty)?;
    let vars = vars_of(first, server.name);
    let url = endpoint.url.render(&vars)?;
    let attempt = items.iter().map(|i| i.failed).max().unwrap_or(0) + 1;
    let batch = endpoint.batch.is_some();
    let envelopes: Vec<Value> = items.iter().map(|i| i.event.envelope(server, boot_id)).collect();
    let body: Bytes = match (&endpoint.body, endpoint.method) {
        (_, Method::Get) | (Body::None, _) => Bytes::new(),
        (Body::Json, _) if batch => Bytes::from(Value::Array(envelopes.clone()).to_string()),
        (Body::Json, _) => Bytes::from(envelopes.first().map(Value::to_string).unwrap_or_default()),
        (Body::Form, _) => Bytes::from(envelopes.first().map(form_body).unwrap_or_default()),
        (Body::Template(template), _) => Bytes::from(template.render(&vars)),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    if !body.is_empty()
        && let Some(content_type) = &endpoint.content_type
    {
        headers.push(("Content-Type".to_owned(), content_type.clone()));
    }
    let mut needles = Vec::new();
    for (name, template) in &endpoint.headers {
        let value = template.render(&vars);
        needles.push(value.clone());
        headers.push((name.clone(), value));
    }
    headers.extend(env.headers.iter().cloned());
    let (label, id) = if batch && items.len() > 1 {
        ("batch".to_owned(), format!("batch_{}", random_hex::<16>()))
    } else {
        (first.event.type_name(), first.event.id.clone())
    };
    headers.push(("X-Oxrtc-Event".to_owned(), label));
    headers.push(("X-Oxrtc-Attempt".to_owned(), attempt.to_string()));
    if let Some(signature) = signature_header(&env.secrets, &id, now_secs, &body) {
        headers.push(("webhook-id".to_owned(), id));
        headers.push(("webhook-timestamp".to_owned(), now_secs.to_string()));
        headers.push(("webhook-signature".to_owned(), signature));
    }
    needles.extend(url_needles(url.expose()));
    let request = HookRequest {
        method: match endpoint.method {
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Get => "GET",
        }
        .to_owned(),
        url,
        headers,
        body,
        deadline: Duration::from_millis(u64::from(endpoint.timeout_ms)),
    };
    Ok(Prepared { request, needles, attempt })
}

#[cfg(test)]
#[path = "deliver_tests.rs"]
mod tests;
