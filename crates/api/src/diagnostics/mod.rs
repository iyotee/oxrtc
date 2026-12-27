//! `GET /api/v1/diagnostics` (F21D4): the support bundle. A zip a person
//! attaches to a bug report, with what it takes to understand the server
//! without asking for ten follow-up questions.
//!
//! * The effective configuration with every secret replaced, the versions
//!   (oxrtc, the Rust compiler, FFmpeg, the system, the CPU count), the
//!   listeners, the limits and their use, the readers by kind (their peers
//!   only with `?addresses=1`), the stack text of `GET /api/stack`, the
//!   metrics page, the last [`sections::LOG_LINES`] log lines, the panic
//!   counter and the last changes made through the configuration routes.
//! * `Action::ConfigRead`: the bundle holds the configuration's shape. A
//!   caller the API does not let read the configuration is refused `403`
//!   naming the key.
//! * Bounded: [`MAX_BUNDLE`] bytes at most (a file that does not fit is cut
//!   and says so), one bundle at a time (a second asks `429` with
//!   `Retry-After`), built off the request threads.
//! * No secret: each file goes through the process's redaction (the user
//!   information of a URL, a secret query value, every value registered as a
//!   secret) and through the user names the configuration holds
//!   ([`mask::Names`]). A test plants a secret in every place.

mod mask;
mod sections;
mod zip;

use axum::extract::State;
use axum::http::{HeaderValue, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::ApiState;
use crate::control_v1::authz::{self, Action};
use crate::control_v1::fail;

/// The most a bundle holds, the zip's own bytes included.
pub(crate) const MAX_BUNDLE: usize = 8 << 20;
/// The most one file holds.
const MAX_ENTRY: usize = 2 << 20;
/// What the zip's headers take, kept out of the budget.
const OVERHEAD: usize = 4096;
/// Said at the end of a file that was cut.
const CUT: &str = "\n[cut: the bundle holds at most 8 MiB]\n";

/// Cuts `data` to `limit` bytes at a line end, saying so.
fn cut(mut data: Vec<u8>, limit: usize) -> Vec<u8> {
    if data.len() <= limit {
        return data;
    }
    let keep = limit.saturating_sub(CUT.len());
    data.truncate(keep);
    if let Some(end) = data.iter().rposition(|b| *b == b'\n') {
        data.truncate(end + 1);
    }
    data.extend_from_slice(CUT.as_bytes());
    data
}

/// The archive of `entries` within [`MAX_BUNDLE`]: the first files are kept
/// whole, the last are cut or left out.
fn pack(entries: Vec<sections::Entry>) -> Option<Vec<u8>> {
    let mut archive = zip::Zip::new();
    let mut budget = MAX_BUNDLE.saturating_sub(OVERHEAD);
    for entry in entries {
        let data = cut(entry.data, MAX_ENTRY.min(budget));
        budget = budget.saturating_sub(data.len());
        archive.add(entry.name, &data).ok()?;
    }
    archive.finish().ok()
}

/// `GET /api/v1/diagnostics[?addresses=1]`.
pub(crate) async fn get(State(state): State<ApiState>, uri: Uri) -> Response {
    if let Err(error) = authz::allow(&state, Action::ConfigRead) {
        return error.into_response();
    }
    let Ok(_turn) = state.bundle_gate.clone().try_acquire_owned() else {
        let mut busy =
            fail(axum::http::StatusCode::TOO_MANY_REQUESTS, "a bundle is being made; try again in a few seconds")
                .into_response();
        busy.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
        return busy;
    };
    let addresses = uri.query().is_some_and(|q| q.split('&').any(|pair| pair == "addresses=1"));
    let entries = sections::collect(&state, addresses).await;
    let Ok(Some(archive)) = tokio::task::spawn_blocking(move || pack(entries)).await else {
        return fail(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "the bundle could not be written").into_response();
    };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let disposition = format!("attachment; filename=\"oxrtc-diagnostics-{stamp}.zip\"");
    let mut response = Response::new(axum::body::Body::from(archive));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::sections::Entry;
    use super::*;

    #[test]
    fn a_file_over_its_cap_is_cut_at_a_line_and_says_so() {
        let data = "line of text\n".repeat(1000).into_bytes();
        let cut = cut(data, 1000);
        assert!(cut.len() <= 1000);
        let text = String::from_utf8(cut).unwrap();
        assert!(text.ends_with(CUT), "{text:?}");
        assert!(text.trim_end_matches(CUT).ends_with("text\n"));
        assert_eq!(super::cut(b"short".to_vec(), 1000), b"short");
    }

    #[test]
    fn the_bundle_never_exceeds_its_cap_and_the_last_files_pay() {
        let big = |name| Entry { name, data: vec![b'x'; 5 << 20] };
        // Four files at their cap are 8 MiB: the last must pay.
        let entries = vec![
            Entry { name: "README.txt", data: b"head".to_vec() },
            big("a.txt"),
            big("b.txt"),
            big("c.txt"),
            big("d.txt"),
            Entry { name: "log.txt", data: vec![b'l'; 1 << 20] },
        ];
        let archive = pack(entries).unwrap();
        assert!(archive.len() <= MAX_BUNDLE, "{} bytes", archive.len());
        assert!(archive.windows(4).any(|w| w == b"head"), "the first file is whole");
    }
}
