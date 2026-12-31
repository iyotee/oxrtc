//! The harnesses of the `hass_storage` and `hass_entries` fuzz targets (`fuzz/`)
//! and of their proptest twins: any bytes are read or refused, within the
//! bounds of [`crate::files`], with no panic, and nothing a file holds that is a
//! secret ever shows in a `Debug`.

use oxrtc_core::spec::{SourceSpec, max_spec_len};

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
            if spec.expose().len() > max_spec_len(spec.expose()) {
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
            // What a camera's WebRTC exchange reads out of any value (HASAPI3): the same bytes as the
            // client configuration and as an event of the offer's subscription.
            Frame::Result { outcome: Ok(value), .. } => webrtc_config(value, data.len())?,
            Frame::Event { event, .. } => webrtc_event(event, data.len())?,
            _ => {}
        }
    }
    Ok(())
}

/// The paths of the files one input of [`yaml_bytes`] holds, in the order of
/// its parts (cut at [`SEPARATOR`]).
pub const YAML_FILES: [&str; 6] =
    ["configuration.yaml", "secrets.yaml", "cameras.yaml", "cams/a.yaml", "cams/b.yaml", "cams/sub/c.yaml"];

/// A set that remembers every path it was asked for.
struct Audited {
    inner: files::MemSet,
    asked: std::cell::RefCell<Vec<String>>,
}

impl files::FileSet for Audited {
    fn read(&self, path: &str) -> Result<(Vec<u8>, files::Stamp), files::SetError> {
        self.asked.borrow_mut().push(path.to_owned());
        self.inner.read(path)
    }

    fn list(&self, path: &str) -> Result<(Vec<files::DirEntry>, files::Stamp), files::SetError> {
        self.asked.borrow_mut().push(format!("{path}/"));
        self.inner.list(path)
    }
}

/// The harness of the `hass_yaml` target: the input is cut at [`SEPARATOR`]
/// into the files of [`YAML_FILES`], read as a Home Assistant configuration
/// directory held in memory. Any bytes are read or refused, no file outside
/// the set is ever asked for, no more than [`files::MAX_FILES`] files are
/// opened, every refusal and note is short and without control characters, the
/// cameras are bounded, and what comes out of them is well formed (a source
/// that parses again, a clean title, no secret in a `Debug`).
pub fn yaml_bytes(data: &[u8]) -> Result<(), String> {
    let mut set = files::MemSet::new();
    for (path, part) in YAML_FILES.iter().zip(data.split(|&byte| byte == SEPARATOR)) {
        set = set.with(path, part);
    }
    let audited = Audited { inner: set, asked: std::cell::RefCell::new(Vec::new()) };
    let outcome = files::read_yaml(&audited);
    let asked = audited.asked.borrow();
    let reads = asked.iter().filter(|path| !path.ends_with('/')).count();
    if reads > files::MAX_FILES {
        return Err(format!("{reads} files opened"));
    }
    let known_dirs = ["/", "cams/", "cams/sub/"];
    if let Some(stray) =
        asked.iter().find(|path| !YAML_FILES.contains(&path.as_str()) && !known_dirs.contains(&path.as_str()))
    {
        // Only what `join` normalised reaches a set: a path that is absolute,
        // has an empty or `..` component, or holds a backslash or a NUL got
        // past it (a `..` inside a longer name is a name).
        let bad = (stray.starts_with('/') && stray != "/")
            || stray.split('/').any(|part| part == "..")
            || stray.contains("//")
            || stray.contains('\\')
            || stray.contains('\0');
        if bad {
            return Err(format!("a path outside the set was asked for: {stray:?}"));
        }
    }
    let read = match outcome {
        Ok(read) => read,
        Err(error) => {
            let said = format!("{error} {error:?}");
            if said.len() > 300 || said.chars().any(char::is_control) {
                return Err(format!("an untidy refusal: {said:?}"));
            }
            return Ok(());
        }
    };
    if read.cameras.len() > files::MAX_YAML_CAMERAS {
        return Err(format!("{} cameras kept", read.cameras.len()));
    }
    if read.notes.len() > 33 || read.notes.iter().any(|note| note.len() > 400 || note.chars().any(char::is_control)) {
        return Err("a note that is long, untidy or too many".to_owned());
    }
    let shown = format!("{read:?}");
    for camera in &read.cameras {
        for value in camera.config.values().filter_map(serde_json::Value::as_str) {
            if value.len() >= 8 && shown.contains(value) && !camera.platform.contains(value) {
                return Err("the value of a camera key shows in a Debug".to_owned());
            }
        }
    }
    let list = files::yaml_candidates(&read.cameras, &[]);
    if list.len() > read.cameras.len() {
        return Err("more candidates than cameras".to_owned());
    }
    list.iter().try_for_each(check_kind)
}

/// The `camera/webrtc/get_client_config` reader over any value: at most
/// [`MAX_ICE_SERVERS`] servers of at most [`MAX_ICE_URLS`] URLs, each a STUN or
/// TURN URL within [`MAX_FIELD_BYTES`], and a data channel label that is tidy.
fn webrtc_config(value: &serde_json::Value, input: usize) -> Result<(), String> {
    use crate::modes::webrtc_wire::{MAX_FIELD_BYTES, MAX_ICE_SERVERS, MAX_ICE_URLS, parse_client_config};

    let config = parse_client_config(value);
    if config.ice_servers.len() > MAX_ICE_SERVERS {
        return Err(format!("{} ICE servers", config.ice_servers.len()));
    }
    for server in &config.ice_servers {
        if server.urls.is_empty() || server.urls.len() > MAX_ICE_URLS {
            return Err(format!("an ICE server with {} URLs", server.urls.len()));
        }
        for url in &server.urls {
            let lower = url.to_ascii_lowercase();
            let known = ["stun:", "stuns:", "turn:", "turns:"].iter().any(|scheme| lower.starts_with(scheme));
            if !known || url.len() > MAX_FIELD_BYTES.min(input) || url.chars().any(char::is_control) {
                return Err(format!("an ICE URL that is not tidy: {} bytes", url.len()));
            }
        }
    }
    match &config.data_channel {
        Some(label)
            if label.is_empty() || label.len() > MAX_FIELD_BYTES.min(input) || label.chars().any(char::is_control) =>
        {
            Err(format!("a data channel label that is not tidy: {} bytes", label.len()))
        }
        _ => Ok(()),
    }
}

/// The offer subscription's event reader over any value: an answer within
/// [`oxrtc_core::MAX_SDP_BYTES`], a candidate within [`MAX_CANDIDATE_BYTES`], a session
/// id within [`MAX_SESSION_ID_BYTES`], nothing longer than the input.
fn webrtc_event(value: &serde_json::Value, input: usize) -> Result<(), String> {
    use crate::error::MAX_MESSAGE_CHARS;
    use crate::modes::webrtc_wire::{Event, MAX_CANDIDATE_BYTES, MAX_SESSION_ID_BYTES, parse_event};

    let tidy = |what: &str, s: &str, max: usize| {
        if s.len() > max.min(input) || s.chars().any(char::is_control) {
            Err(format!("{what} is not tidy: {} bytes", s.len()))
        } else {
            Ok(())
        }
    };
    match parse_event(value) {
        Err(_) => Ok(()),
        Ok(Event::Session(id)) => tidy("a session id", &id, MAX_SESSION_ID_BYTES),
        Ok(Event::Answer(sdp)) if sdp.is_empty() || sdp.len() > oxrtc_core::MAX_SDP_BYTES.min(input) => {
            Err(format!("an answer of {} bytes out of {input}", sdp.len()))
        }
        Ok(Event::Candidate(line)) => tidy("a candidate", &line, MAX_CANDIDATE_BYTES),
        Ok(Event::Error { code, message }) => {
            if code.chars().count() > MAX_MESSAGE_CHARS || message.chars().count() > MAX_MESSAGE_CHARS {
                return Err("an error event past the cap".to_owned());
            }
            tidy("an error code", &code, usize::MAX)?;
            tidy("an error message", &message, usize::MAX)
        }
        Ok(_) => Ok(()),
    }
}
