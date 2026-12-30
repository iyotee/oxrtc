//! The RTCP a client sends back over UDP: receiver reports, sender reports
//! and goodbyes, read from one datagram (RFC 3550 sections 6.4 and 6.6), and
//! the receiver report this server sends a publisher.
//!
//! The datagram is a stranger's until it names a session this server runs, so
//! the reading is bounded and total: at most [`MAX_PACKETS`] packets of
//! [`MAX_BLOCKS`] blocks, every length checked against what is left, and the
//! first packet must be a report as RFC 3550 appendix A.2 asks. Nothing here
//! indexes or slices without a check.

/// Most RTCP packets read from one datagram (a compound is a report, an SDES
/// and perhaps a goodbye).
pub(crate) const MAX_PACKETS: usize = 8;

/// A report block: what a receiver says it got of one source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Block {
    /// The SSRC of the source the block is about.
    pub(crate) source: u32,
    /// Fraction lost since the last report, in 256ths.
    pub(crate) fraction_lost: u8,
    /// Packets lost since the start (signed: duplicates make it negative).
    pub(crate) cumulative_lost: i32,
    /// The highest sequence number received, with its cycle count.
    pub(crate) highest_seq: u32,
    /// The interarrival jitter, in the stream's clock units.
    pub(crate) jitter: u32,
}

/// One RTCP packet of interest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packet {
    /// A receiver report (a sender report's blocks come out as the same).
    Report { reporter: u32, blocks: Vec<Block> },
    /// A goodbye of one or more sources.
    Bye { sources: Vec<u32> },
    /// The sender information of a sender report: what a publisher says its
    /// RTP timestamp `rtp` was at the NTP time `ntp_seconds`.`ntp_fraction`.
    Sender { ssrc: u32, ntp_seconds: u32, ntp_fraction: u32, rtp: u32 },
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn blocks(body: &[u8], count: usize) -> Option<Vec<Block>> {
    (0..count)
        .map(|n| {
            let at = n.checked_mul(24)?;
            let word = be32(body, at.checked_add(4)?)?;
            Some(Block {
                source: be32(body, at)?,
                fraction_lost: (word >> 24) as u8,
                // 24 bits, signed.
                cumulative_lost: ((word & 0x00ff_ffff) << 8) as i32 >> 8,
                highest_seq: be32(body, at.checked_add(8)?)?,
                jitter: be32(body, at.checked_add(12)?)?,
            })
        })
        .collect()
}

/// The reports and goodbyes of one datagram, in order. A datagram that is no
/// RTCP, or whose first packet is no report, yields nothing; a packet that
/// is cut short ends the reading with what came before it.
pub(crate) fn parse(datagram: &[u8]) -> Vec<Packet> {
    let mut found = Vec::new();
    let mut rest = datagram;
    let mut first = true;
    for _ in 0..MAX_PACKETS {
        let Some(&head) = rest.first() else { break };
        let kind = rest.get(1).copied().unwrap_or(0);
        let words =
            rest.get(2..4).and_then(|w| <[u8; 2]>::try_from(w).ok()).map_or(0, |w| usize::from(u16::from_be_bytes(w)));
        let length = (words + 1) * 4;
        // Version 2; the first packet of a compound is a report and carries
        // no padding (RFC 3550 A.2).
        let version_ok = head >> 6 == 2;
        let first_ok = !first || ((200..=201).contains(&kind) && head & 0x20 == 0);
        let Some((packet, tail)) = rest.split_at_checked(length) else { break };
        if !version_ok || !first_ok {
            break;
        }
        first = false;
        let count = usize::from(head & 0x1f);
        let body = packet.get(4..).unwrap_or_default();
        match kind {
            200 => {
                // SSRC, then the 20 bytes of sender information.
                if let (Some(reporter), Some(list)) = (be32(body, 0), body.get(24..))
                    && let Some(blocks) = blocks(list, count)
                {
                    found.push(Packet::Report { reporter, blocks });
                }
                if let (Some(ssrc), Some(ntp_seconds), Some(ntp_fraction), Some(rtp)) =
                    (be32(body, 0), be32(body, 4), be32(body, 8), be32(body, 12))
                {
                    found.push(Packet::Sender { ssrc, ntp_seconds, ntp_fraction, rtp });
                }
            }
            201 => {
                if let (Some(reporter), Some(list)) = (be32(body, 0), body.get(4..))
                    && let Some(blocks) = blocks(list, count)
                {
                    found.push(Packet::Report { reporter, blocks });
                }
            }
            203 => {
                let sources: Option<Vec<u32>> = (0..count).map(|n| be32(body, n.checked_mul(4)?)).collect();
                if let Some(sources) = sources {
                    found.push(Packet::Bye { sources });
                }
            }
            _ => {}
        }
        rest = tail;
    }
    found
}

/// The sender information of the first sender report in `datagram`, as
/// `(ssrc, ntp seconds, ntp fraction, rtp time)`.
pub(crate) fn sender_report(datagram: &[u8], at: std::time::Instant) -> Option<(u32, super::inbound::SenderInfo)> {
    parse(datagram).into_iter().find_map(|packet| match packet {
        Packet::Sender { ssrc, ntp_seconds, ntp_fraction, rtp } => {
            Some((ssrc, super::inbound::SenderInfo { ntp_seconds, ntp_fraction, rtp, at }))
        }
        _ => None,
    })
}

/// The compound a receiver sends a publisher every few seconds: a receiver
/// report with one block about `source`, and the SDES with the CNAME that
/// RFC 3550 6.1 asks every compound to carry.
pub(crate) fn receiver_report(reporter: u32, source: u32, block: &oxrtc_depacketize::reception::Block) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + 24 + 16);
    out.extend_from_slice(&[0x81, 201, 0, 7]);
    out.extend_from_slice(&reporter.to_be_bytes());
    out.extend_from_slice(&source.to_be_bytes());
    let loss = (u32::from(block.fraction_lost) << 24) | (block.cumulative_lost as u32 & 0x00ff_ffff);
    for word in [loss, block.highest_seq, block.jitter, block.last_sr, block.delay_since_sr] {
        out.extend_from_slice(&word.to_be_bytes());
    }
    with_cname(out, reporter)
}

/// The compound sent once, at `RECORD`, before anything has arrived: a report
/// with no block. It tells a publisher its server is there and opens a
/// stateful firewall's way back for the publisher's datagrams (MediaMTX sends
/// the same).
pub(crate) fn opening_report(reporter: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + 16);
    out.extend_from_slice(&[0x80, 201, 0, 1]);
    out.extend_from_slice(&reporter.to_be_bytes());
    with_cname(out, reporter)
}

/// `out` with the SDES that ends a compound.
fn with_cname(mut out: Vec<u8>, reporter: u32) -> Vec<u8> {
    const CNAME: &[u8] = b"oxrtc";
    // SDES: one chunk, SSRC then CNAME, ended and padded to a word.
    let item = 2 + CNAME.len();
    let chunk = (4 + item + 1).div_ceil(4) * 4;
    let words = (4 + chunk) / 4 - 1;
    out.extend_from_slice(&[0x81, 202]);
    out.extend_from_slice(&(words as u16).to_be_bytes());
    out.extend_from_slice(&reporter.to_be_bytes());
    out.extend_from_slice(&[1, CNAME.len() as u8]);
    out.extend_from_slice(CNAME);
    out.resize(out.len() + (chunk - 4 - item), 0);
    out
}

#[cfg(test)]
#[path = "rtcp_tests.rs"]
pub(crate) mod tests;
