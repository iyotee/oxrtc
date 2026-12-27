//! The harness of the device-stream parts reader and the AES-128-CBC
//! decrypt, for the fuzz target (`fuzz/`) and the property tests: any bytes,
//! cut anywhere, stay within the reader's own bounds and never panic. Unlike
//! other readers in this workspace, this one is not asked to give the same
//! parts whatever the cut: [`PartsReader`]'s `MAX_BUFFERED_PARTS` is a flow-control
//! bound tied to how often the caller drains it (`next_part`), by design (a
//! consumer that falls behind sees `ConsumerTooSlow`, the way a real,
//! slow-reading connection would) - comparing a chunked read, which this
//! harness drains after every `feed`, against one giant `feed` of the whole
//! stream (which cannot drain until its single internal loop is done) would
//! make the cap itself look like a cross-chunk inconsistency. What stays
//! true at any chunk size: the reader's own bounds (headers, part body,
//! buffered parts) hold, and the cipher never panics or grows the buffer it
//! was given - random bytes decrypt to random bytes, or a `BadPadding`
//! error, either way with no indexing past what `data` holds.

use crate::aes_cbc;
use crate::multipart::{MAX_BUFFERED_PARTS, MAX_PART_BODY, Part, PartsReader};

/// Every part [`PartsReader`] gives for `stream` fed in chunks of `chunk`
/// bytes, each part whose body is a non-empty multiple of 16 bytes run
/// through [`aes_cbc::decrypt_cbc`] under `key`/`iv` (never trusted to
/// return anything in particular - only to return, or report
/// [`crate::aes_cbc::CryptoError`], and never to touch a byte past `part.body`).
fn read(boundary: &str, chunk: usize, key: &[u8; 16], iv: &[u8; 16], stream: &[u8]) -> Result<Vec<Part>, String> {
    let mut reader = PartsReader::new(boundary);
    let mut parts = Vec::new();
    for piece in stream.chunks(chunk.max(1)) {
        if reader.feed(piece).is_err() {
            // An error ends the stream: what came before it stands, the way
            // a real connection would be closed on the first bad part.
            return Ok(parts);
        }
        while let Some(part) = reader.next_part() {
            if part.headers.len() > 16 {
                return Err(format!("{} headers on one part, bound 16", part.headers.len()));
            }
            if part.body.len() > MAX_PART_BODY {
                return Err(format!("a part of {} bytes, bound {MAX_PART_BODY}", part.body.len()));
            }
            if !part.body.is_empty() && part.body.len() % 16 == 0 {
                let mut body = part.body.clone();
                let before = body.len();
                let _ = aes_cbc::decrypt_cbc(key, iv, &mut body);
                if body.len() > before {
                    return Err("decrypt grew the buffer it was given".to_owned());
                }
            }
            parts.push(part);
        }
        if parts.len() > MAX_BUFFERED_PARTS * 64 {
            return Err(format!("{} parts collected with no consumer bound in sight", parts.len()));
        }
    }
    Ok(parts)
}

/// `stream` through the reader in chunks of `chunk` bytes, draining every
/// part as soon as it is complete (as `session::Session::read_raw_part`
/// does): the reader's own bounds hold and the cipher never panics,
/// whatever `chunk` is.
pub fn tapo_stream(boundary: &str, chunk: usize, key: &[u8; 16], iv: &[u8; 16], stream: &[u8]) -> Result<(), String> {
    read(boundary, chunk, key, iv, stream).map(|_| ())
}

/// [`tapo_stream`] from bytes, the way the fuzz target and the proptest
/// twin both drive it: the first byte picks the chunk size, the next 32
/// the key and IV, the rest is the stream.
pub fn tapo_stream_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&[chunk], rest)) = data.split_first_chunk::<1>() else { return Ok(()) };
    let Some((key, rest)) = rest.split_first_chunk::<16>() else { return Ok(()) };
    let Some((iv, stream)) = rest.split_first_chunk::<16>() else { return Ok(()) };
    tapo_stream("device-stream-boundary--", usize::from(chunk) + 1, key, iv, stream)
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
