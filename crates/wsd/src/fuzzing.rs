//! The harness of the `wsd_datagram` fuzz target (`fuzz/`) and its stable
//! property test: a stream of datagrams, from several sources, in any
//! order, fed to [`crate::message::parse_envelope`] and then to a
//! [`crate::collector::Collector`] the way [`crate::probe::Probe::run`]'s
//! read loop does. The bound on matches per envelope and the bound on
//! devices collected must hold, and nothing here may ever panic, on any
//! bytes a hostile camera or a hostile prober could send.

use crate::collector::{Collector, MAX_DEVICES};
use crate::message::{self, parse_envelope};

pub use crate::fuzzing_responder::wsd_responder;

/// At most this many (source, datagram) pairs are read out of one fuzzer
/// input: long enough to exercise the collector's own 1024-device bound
/// (each pair can add at most one device), short enough that a very long
/// input still runs in bounded time.
const MAX_STREAM: usize = 1200;

/// Decodes `data` into a stream of `(source, datagram)` pairs: one byte for
/// the source (several sources inside one input), two big-endian bytes for
/// the next datagram's length (capped at [`message::MAX_ENVELOPE`]), then
/// that many bytes; repeats until the input is exhausted or [`MAX_STREAM`]
/// pairs have been read. This framing is this target's own: it only needs
/// to put several datagrams from several sources in front of the collector,
/// not round-trip anything, so it does not reuse [`message::build_probe`].
pub(crate) fn decode_stream(data: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    let mut rest = data;
    while out.len() < MAX_STREAM {
        let Some((&source, after_source)) = rest.split_first() else { break };
        let Some((len_bytes, after_len)) = after_source.split_first_chunk::<2>() else { break };
        let len = (usize::from(len_bytes[0]) << 8 | usize::from(len_bytes[1])).min(message::MAX_ENVELOPE);
        let take = len.min(after_len.len());
        let Some(chunk) = after_len.get(..take) else { break };
        out.push((source, chunk.to_vec()));
        rest = after_len.get(take..).unwrap_or_default();
    }
    out
}

/// The fuzz target's entry point.
pub fn wsd_datagram(data: &[u8]) -> Result<(), String> {
    let mut collector = Collector::new();
    for (source, datagram) in decode_stream(data) {
        let from = std::net::SocketAddr::from(([203, 0, 113, source], 3702));
        let parsed = parse_envelope(&datagram);
        if parsed.matches.len() > message::MAX_MATCHES {
            return Err(format!("{} matches in one envelope, bound {}", parsed.matches.len(), message::MAX_MATCHES));
        }
        for raw in &parsed.matches {
            collector.add(raw, from, None);
        }
        if collector.len() > MAX_DEVICES {
            return Err(format!("{} devices collected, bound {MAX_DEVICES}", collector.len()));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
