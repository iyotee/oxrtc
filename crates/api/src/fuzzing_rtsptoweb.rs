//! The harness of the `rtsptoweb_forms` fuzz target (HASSHM1).

use crate::rtsptoweb::forms;

/// A request of the RTSPtoWeb family, its path then a line end then its body
/// (any bytes), through everything that reads them: an id is accepted only
/// within its bound and alphabet and names a stream the hub accepts; a
/// stream's or a channel's body is a source of at most
/// [`oxrtc_core::spec::MAX_SPEC_LEN`] bytes with no control character and
/// names within their bound, never a panic; an offer read is the base64
/// decoding of what was sent, and writing it back reads the same.
pub fn rtsptoweb_request(data: &[u8]) -> Result<(), String> {
    let (path, body) = match data.iter().position(|b| *b == b'\n') {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    let path = String::from_utf8_lossy(path);
    for segment in path.split('/') {
        if forms::valid_id(segment) {
            if segment.len() > forms::MAX_ID_LEN {
                return Err(format!("an id of {} bytes taken", segment.len()));
            }
            if oxrtc_core::hub::validate_name(&forms::stream_name(segment)).is_err() {
                return Err(format!("an id that names no stream taken: {segment:?}"));
            }
        }
        if forms::valid_channel(segment) && !segment.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("a channel that is not a number taken: {segment:?}"));
        }
    }
    for read in [forms::definition(body), forms::channel_definition(body)] {
        let Ok(definition) = read else { continue };
        if definition.url.is_empty() || definition.url.len() > oxrtc_core::spec::MAX_SPEC_LEN {
            return Err(format!("a source of {} bytes taken", definition.url.len()));
        }
        if definition.url.chars().any(char::is_control) {
            return Err("a source with a control character taken".into());
        }
        for name in [&definition.name, &definition.channel_name].into_iter().flatten() {
            if name.chars().count() > forms::MAX_LABEL_LEN || name.chars().any(char::is_control) {
                return Err(format!("a name past its bound or with a control character taken: {name:?}"));
            }
        }
    }
    if let Ok(offer) = forms::offer(body) {
        let again =
            format!("data={}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, offer.as_bytes()));
        match forms::offer(again.as_bytes()) {
            Ok(back) if back == offer => {}
            other => return Err(format!("an offer that does not read back: {other:?}")),
        }
    }
    Ok(())
}
