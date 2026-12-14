//! The harnesses of the `hass_storage` and `hass_entries` fuzz targets (`fuzz/`)
//! and of their proptest twins: any bytes are read or refused, within the
//! bounds of [`crate::files`], with no panic, and nothing a file holds that is a
//! secret ever shows in a `Debug`.

use oxrtc_core::spec::{MAX_SPEC_LEN, SourceSpec};

use crate::files::{
    self, Candidate, ConfigEntry, FileError, Kind, MAX_CAMERA_ENTITIES, MAX_DEVICES, MAX_ENTRIES, MAX_NAME_BYTES,
    candidates, read_config_entries, read_devices, read_entities,
};

/// The byte that separates the three files in one fuzz input.
pub const SEPARATOR: u8 = 0x1e;

/// The domains the entries harness picks from: every adapter, a live one, and
/// one the tables do not know.
const DOMAINS: [&str; 6] = ["generic", "mjpeg", "foscam", "reolink", "onvif", "somecam"];

fn check_kind(candidate: &Candidate) -> Result<(), String> {
    let shown = format!("{:?} {}", candidate.kind, candidate.info);
    match &candidate.kind {
        Kind::Static { spec, .. } => {
            if spec.expose().len() > MAX_SPEC_LEN {
                return Err("a static source longer than the source limit".to_owned());
            }
            if SourceSpec::parse(spec.expose()).is_err() {
                return Err("a static source that does not parse again".to_owned());
            }
            if spec.expose() != spec.redacted() && shown.contains(spec.expose()) {
                return Err("a source with a secret in it shows it in a Debug".to_owned());
            }
        }
        Kind::NeedsLive(reason) | Kind::Unsupported(reason) => {
            if reason.len() > 512 {
                return Err(format!("a reason of {} bytes", reason.len()));
            }
        }
    }
    if candidate.title.len() > MAX_NAME_BYTES || candidate.title.chars().any(char::is_control) {
        return Err("a title that is long or holds a control character".to_owned());
    }
    Ok(())
}

/// Reads `data` as the three files, cut at [`SEPARATOR`] (config entries,
/// entity registry, device registry), and joins what they give.
pub fn storage_bytes(data: &[u8]) -> Result<(), String> {
    let mut parts = data.split(|&byte| byte == SEPARATOR);
    let (first, second, third) =
        (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let entries = read_config_entries(first);
    let entities = read_entities(second);
    let devices = read_devices(third);
    for result in [entries.as_ref().err(), entities.as_ref().err(), devices.as_ref().err()].into_iter().flatten() {
        // Every refusal is one of the five, and says nothing of the bytes.
        let said = format!("{result} {result:?}");
        if matches!(result, FileError::Io { .. }) || said.len() > 200 {
            return Err(format!("an unexpected refusal: {said}"));
        }
    }
    let entries = entries.map(|r| r.items).unwrap_or_default();
    let entities = entities.map(|r| r.items).unwrap_or_default();
    let devices = devices.map(|r| r.items).unwrap_or_default();
    if entries.len() > MAX_ENTRIES || entities.len() > MAX_CAMERA_ENTITIES || devices.len() > MAX_DEVICES {
        return Err("more records kept than the bounds allow".to_owned());
    }
    if entities.iter().any(|entity| !entity.entity_id.starts_with("camera.")) {
        return Err("an entity that is not a camera was kept".to_owned());
    }
    let list = candidates(&entries, &entities, &devices);
    if list.len() > entries.len() {
        return Err("more candidates than entries".to_owned());
    }
    list.iter().try_for_each(check_kind)
}

/// Builds one config entry out of `data` and runs its adapter. The first byte
/// picks the domain; the rest is cut at [`SEPARATOR`] into the entry's `data`,
/// its `options` and its `title`, each read as JSON of any type (what does not
/// parse is `null`): whatever the type of any field, the entry reads and its
/// adapter answers.
pub fn entries_bytes(data: &[u8]) -> Result<(), String> {
    let (&pick, rest) = data.split_first().unwrap_or((&0, &[]));
    let domain = DOMAINS.get(usize::from(pick) % DOMAINS.len()).copied().unwrap_or("generic");
    let mut parts = rest.split(|&byte| byte == SEPARATOR);
    let mut next = || {
        serde_json::from_slice::<serde_json::Value>(parts.next().unwrap_or_default()).unwrap_or(serde_json::Value::Null)
    };
    let (entry_data, options, title) = (next(), next(), next());
    let value =
        serde_json::json!({"entry_id": "e1", "domain": domain, "title": title, "data": entry_data, "options": options});
    let entry: ConfigEntry =
        serde_json::from_value(value).map_err(|e| format!("an entry of any field types must read: {e}"))?;
    let shown = format!("{entry:?}");
    for (key, value) in entry.data.iter().chain(entry.options.iter()) {
        if let Some(text) = value.as_str()
            && text.len() >= 8
            && ![entry.title.as_str(), entry.entry_id.as_str(), entry.domain.as_str()]
                .iter()
                .any(|own| own.contains(text))
            && shown.contains(text)
        {
            return Err(format!("the value of {key:?} shows in the Debug of an entry"));
        }
    }
    let list = files::candidates(std::slice::from_ref(&entry), &[], &[]);
    if list.len() > 1 {
        return Err("one entry gave several candidates".to_owned());
    }
    list.iter().try_for_each(check_kind)
}

/// The harness of the `hass_ws_message` target: any bytes as a frame from
/// Home Assistant's WebSocket. Text that is not UTF-8 never reaches the parser
/// (the WebSocket layer refuses it first); the rest is parsed or refused,
/// never a panic, and what is read holds nothing it was not given: every
/// string within the input's length and the error cap, no control character
/// in anything the operator may see, a batch within [`crate::ws::conn::MAX_BATCH`].
pub fn ws_message(data: &[u8]) -> Result<(), String> {
    use crate::error::MAX_MESSAGE_CHARS;
    use crate::ws::conn::{Frame, MAX_BATCH, parse_frames};

    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let frames = match parse_frames(text) {
        Ok(frames) => frames,
        Err(error) => {
            let shown = error.to_string();
            if shown.chars().count() > 400 {
                return Err(format!("an error of {} characters", shown.chars().count()));
            }
            return Ok(());
        }
    };
    if frames.len() > MAX_BATCH || frames.len() > data.len() {
        return Err(format!("{} frames out of {} bytes", frames.len(), data.len()));
    }
    let clean = |what: &str, s: &str| -> Result<(), String> {
        if s.chars().count() > MAX_MESSAGE_CHARS || s.chars().any(char::is_control) || s.len() > data.len() {
            return Err(format!("{what} is not tidy: {} bytes", s.len()));
        }
        Ok(())
    };
    for frame in &frames {
        match frame {
            Frame::AuthOk { version: Some(v) } => clean("a version", v)?,
            Frame::AuthInvalid { message } => clean("an auth_invalid message", message)?,
            Frame::Result { outcome: Err(e), .. } => {
                clean("an error code", &e.code)?;
                clean("an error message", &e.message)?;
            }
            _ => {}
        }
    }
    Ok(())
}
