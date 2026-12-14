//! The harness of this crate's XML and SOAP parsers, for the fuzz target
//! (`fuzz/fuzz_targets/soap_xml.rs`) and its proptest twin: any bytes
//! through the reader, the bounded tree builder, the envelope parser and
//! the fault parser never panic, whatever the bounds given (an error is
//! always a normal outcome); and an element the writer builds reads back
//! as it was written.

use crate::fault::Fault;
use crate::soap::Envelope;
use crate::tree;
use crate::writer::Writer;
use crate::xml::{Event, Limits, Reader};

/// `data` through the pull reader alone, to its end or its first error.
pub fn reader_bytes(data: &[u8], limits: Limits) -> Result<(), String> {
    let mut reader = match Reader::new(data, limits) {
        Ok(reader) => reader,
        Err(_) => return Ok(()),
    };
    loop {
        match reader.next() {
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return Ok(()),
        }
    }
}

/// `data` through the bounded tree builder.
pub fn tree_bytes(data: &[u8], limits: Limits, max_nodes: usize) {
    let _ = tree::tree(data, limits, max_nodes);
}

/// `data` through [`Envelope::parse`] and, when it reads as one SOAP
/// envelope, through [`Fault::parse`] as well.
pub fn envelope_bytes(data: &[u8], limits: Limits) {
    if let Ok(envelope) = Envelope::parse(data, limits) {
        let _ = Fault::parse(&envelope);
    }
}

/// The fuzz target's entry point: `data`'s first byte picks small depth,
/// attribute and node bounds (so a short input still reaches them), the
/// rest is read as a document by every entry point above. Never panics;
/// always returns `Ok`, which is the point - the parsers are the thing
/// under test, not this wrapper.
pub fn soap_xml(data: &[u8]) -> Result<(), String> {
    let Some((&pick, rest)) = data.split_first() else { return Ok(()) };
    let mut limits = Limits::DEFAULT;
    limits.max_depth = 1 + usize::from(pick % 16);
    limits.max_attrs = 1 + usize::from(pick % 8);
    reader_bytes(rest, limits)?;
    tree_bytes(rest, limits, 1 + usize::from(pick % 64));
    envelope_bytes(rest, limits);
    Ok(())
}

/// Writes one element named `local`, with `text` as its content, and reads
/// it back: the events the reader gives for it must be the `Start` and
/// (when `text` is not empty) `Text` and `End` the writer meant to write,
/// never more, never fewer. `local` and `text` are the caller's
/// responsibility to keep to what the writer and the reader both accept
/// (no `<`, `&` or control character in `local`; any text in `text`, which
/// the writer escapes).
pub fn roundtrip(local: &str, text: &str) -> Result<(), String> {
    if local.is_empty() || local.contains(['<', '&', '>', ' ', ':', '"', '\'']) {
        return Ok(());
    }
    let mut writer = Writer::new();
    writer.element("", local, &[], text);
    let built = writer.finish();
    let mut reader =
        Reader::new(built.as_bytes(), Limits::DEFAULT).map_err(|e| format!("{built:?} did not read back: {e}"))?;
    let start = reader.next().map_err(|e| format!("{built:?}: {e}"))?;
    let Some(Event::Start { name, .. }) = start else { return Err(format!("{built:?}: no start event")) };
    if name.local != local {
        return Err(format!("wrote {local:?}, read back {:?}", name.local));
    }
    if !text.is_empty() {
        let next = reader.next().map_err(|e| format!("{built:?}: {e}"))?;
        let Some(Event::Text(read_text)) = next else { return Err(format!("{built:?}: no text event for {text:?}")) };
        if read_text != text {
            return Err(format!("wrote text {text:?}, read back {read_text:?}"));
        }
    }
    let end = reader.next().map_err(|e| format!("{built:?}: {e}"))?;
    let Some(Event::End { name: end_name }) = end else { return Err(format!("{built:?}: no end event")) };
    if end_name.local != local {
        return Err(format!("end tag named {:?}, start tag named {local:?}", end_name.local));
    }
    if reader.next().map_err(|e| format!("{built:?}: {e}"))?.is_some() {
        return Err(format!("{built:?}: more events than written"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
