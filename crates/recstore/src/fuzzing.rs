//! The harnesses of `fuzz/fuzz_targets/recstore_name.rs` and
//! `recstore_mtxi.rs`, and of their property tests: each returns the name of
//! the invariant that broke.

use std::path::Component;
use std::time::{Duration, UNIX_EPOCH};

use jiff::tz::{Offset, TimeZone};

use crate::name::{MAX_COMPONENT_LEN, Platform, is_stream_name};
use crate::template::{Container, PathTemplate, Var};
use crate::{MTXI_LEN, Mtxi};

fn take<const N: usize>(data: &mut &[u8]) -> [u8; N] {
    let mut out = [0; N];
    for (to, from) in out.iter_mut().zip(data.iter()) {
        *to = *from;
    }
    *data = data.get(N..).unwrap_or_default();
    out
}

/// Thirteen bytes of choices (1: a platform and a container; 8 and 2: a time;
/// 2: a zone's offset), then three lines: a template, a stream name and a path
/// below the template's root.
///
/// A template is refused or makes paths; a path made is under the root, each
/// of its parts one the platform reads as itself, and is read back as the same
/// stream and time; whatever is read from any path is a stream name. Nothing
/// panics.
pub fn recstore_name(mut data: &[u8]) -> Result<(), String> {
    let [choice] = take::<1>(&mut data);
    let seconds = u64::from_be_bytes(take(&mut data)) % 10_100_000_000;
    let micros = u32::from(u16::from_be_bytes(take(&mut data))) * 15;
    let minutes = i32::from(i16::from_be_bytes(take(&mut data))) % 1_560;
    let text = String::from_utf8_lossy(data);
    let mut lines = text.splitn(3, '\n');
    let (template, stream, below) =
        (lines.next().unwrap_or(""), lines.next().unwrap_or(""), lines.next().unwrap_or(""));

    let platform = match choice % 3 {
        0 => Platform::Windows,
        1 => Platform::MacOs,
        _ => Platform::Unix,
    };
    let container = if choice & 4 == 0 { Container::Fmp4 } else { Container::MpegTs };
    let Ok(template) = PathTemplate::parse_for(template, container, platform) else {
        return Ok(());
    };
    let zone = TimeZone::fixed(Offset::from_seconds(minutes * 60).map_err(|e| e.to_string())?);

    if let Some(read) = template.decode(&template.root().join(below), &zone)
        && !is_stream_name(&read.stream)
    {
        return Err("a path was read as no stream name".into());
    }
    let _ = template.stream_dirs(stream);

    let start = UNIX_EPOCH + Duration::new(seconds, micros * 1000);
    let Ok(path) = template.encode(stream, start, &zone) else {
        return Ok(());
    };
    if !is_stream_name(stream) {
        return Err("a path was made of what is no stream name".into());
    }
    let made = path.strip_prefix(template.root()).map_err(|_| "a path outside the root")?;
    let mut parts = 0;
    for part in made.components() {
        let Component::Normal(part) = part else {
            return Err("a part that is not a plain name".into());
        };
        let part = part.to_str().ok_or("a part that is not UTF-8")?;
        if part.len() > MAX_COMPONENT_LEN || platform.misreads(part) {
            return Err(format!("a part the platform reads as another: {part:?}"));
        }
        parts += 1;
    }
    if parts != template.parts.len() {
        return Err("a part more or less than the template's".into());
    }
    let read = template.decode(&path, &zone).ok_or_else(|| format!("not read back: {made:?}"))?;
    let start = if template.holds(Var::Micros) { start } else { UNIX_EPOCH + Duration::from_secs(seconds) };
    if read.stream != stream || read.start != start {
        return Err(format!("read back as another: {made:?}"));
    }
    Ok(())
}

/// Any bytes as a box and as the start of a segment file: a box read is
/// written back as it was, one found is in the bytes, and the bytes written as
/// a box inside `moov/udta` are found. Nothing panics.
pub fn recstore_mtxi(data: &[u8]) -> Result<(), String> {
    if let Some(read) = Mtxi::parse(data)
        && read.to_box().as_slice() != data
    {
        return Err("a box written back otherwise".into());
    }
    if let Some(found) = Mtxi::find(data) {
        let body = found.to_box();
        let body = body.get(8..).unwrap_or_default();
        if !data.windows(body.len()).any(|window| window == body) {
            return Err("a box found that is not in the file".into());
        }
    }
    let mut stream = data;
    let mtxi = Mtxi {
        stream_id: take(&mut stream),
        segment_number: u64::from_be_bytes(take(&mut stream)),
        dts_ns: i64::from_be_bytes(take(&mut stream)),
        wall_ns: i64::from_be_bytes(take(&mut stream)),
    };
    let mut file = Vec::new();
    for (kind, body_len) in [(b"moov", MTXI_LEN + 8), (b"udta", MTXI_LEN)] {
        file.extend_from_slice(&u32::try_from(body_len + 8).map_err(|e| e.to_string())?.to_be_bytes());
        file.extend_from_slice(kind);
    }
    file.extend_from_slice(&mtxi.to_box());
    // What follows the box in the file changes nothing.
    file.extend_from_slice(stream);
    if Mtxi::find(&file) != Some(mtxi) {
        return Err("a box written is not found".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
