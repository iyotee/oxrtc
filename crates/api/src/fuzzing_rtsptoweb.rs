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
    older_server(body)?;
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

/// What the older server's form and the batch bodies promise (HASSHM2): the
/// form's address is bounded and has no control character, its offer reads
/// back, the name made from an address is `rtspw_` and 16 hex digits and is a
/// stream name, the same for the same address; a batch is bounded and its
/// ids are strings.
fn older_server(body: &[u8]) -> Result<(), String> {
    if let Ok((url, offer)) = forms::stream_form(body) {
        if url.is_empty() || url.len() > forms::MAX_FORM_URL_LEN || url.chars().any(char::is_control) {
            return Err(format!("a form address of {} bytes taken", url.len()));
        }
        let name = forms::ephemeral_name(&url);
        let digits = name.strip_prefix(forms::EPHEMERAL_PREFIX).unwrap_or_default();
        if digits.len() != 16 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("a name made from an address that is not rtspw_ and 16 hex digits: {name}"));
        }
        if oxrtc_core::hub::validate_name(&name).is_err()
            || !forms::valid_id(&name)
            || name != forms::ephemeral_name(&url)
        {
            return Err(format!("a name made from an address that is not stable and valid: {name}"));
        }
        let again = format!(
            "url=x&sdp64={}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, offer.as_bytes())
        );
        match forms::stream_form(again.as_bytes()) {
            Ok((_, back)) if back == offer => {}
            other => return Err(format!("an sdp64 that does not read back: {other:?}")),
        }
    }
    if let Ok(items) = forms::batch_add(body) {
        if items.is_empty() || items.len() > forms::MAX_BATCH {
            return Err(format!("a batch of {} streams taken", items.len()));
        }
        for (_, read) in items {
            if let Ok(definition) = read
                && (definition.url.is_empty() || definition.url.len() > oxrtc_core::spec::MAX_SPEC_LEN)
            {
                return Err("a batch source past its bound taken".into());
            }
        }
    }
    if let Ok(ids) = forms::batch_delete(body)
        && (ids.is_empty() || ids.len() > forms::MAX_BATCH)
    {
        return Err(format!("a batch delete of {} ids taken", ids.len()));
    }
    Ok(())
}
