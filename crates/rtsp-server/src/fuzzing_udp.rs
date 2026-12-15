//! The UDP harness: any bytes as a datagram that reaches the shared RTCP
//! socket, and as an item of a reader's send queue.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use crate::udp::fuzzing::{Packet, Session, Table, Taken, packets, parse_rtcp};

const CLIENT: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10));
const STRANGER: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11));
/// The SSRC the registered session's stream is sent with.
const OURS: u32 = 0xA1B2_C3D4;

/// Any bytes as the datagram of a client's RTCP port and as a queued item.
/// Never a panic; the reading holds its bounds (at most 8 packets, 31 blocks
/// or sources each); a datagram that yields anything opens with a version 2
/// report that has no padding; a registered session is kept or ended only by
/// bytes that name its own stream (a report with a block about its SSRC) or
/// its own reporter, and never by a datagram of another address or port; and
/// the cutting of a send item gives packets that lie inside it.
pub fn udp_datagram(data: &[u8]) -> Result<(), String> {
    let found = parse_rtcp(data);
    if found.len() > 8 {
        return Err(format!("{} packets read, the cap is 8", found.len()));
    }
    for packet in &found {
        let count = match packet {
            Packet::Report { blocks, .. } => blocks.len(),
            Packet::Bye { sources } => sources.len(),
        };
        if count > 31 {
            return Err(format!("{count} entries in one packet, a count has five bits"));
        }
    }
    if !found.is_empty() {
        let head = *data.first().ok_or("packets read from no bytes")?;
        let kind = *data.get(1).ok_or("packets read from one byte")?;
        if head >> 6 != 2 || head & 0x20 != 0 || !(200..=201).contains(&kind) {
            return Err(format!("read from a datagram opening {head:#04x} {kind}"));
        }
    }
    let table = Arc::new(Table::default());
    let session = Session::new();
    let _registered =
        table.register(CLIENT, (5000, 5001), OURS, &session).map_err(|why| format!("registration: {why:?}"))?;
    if table.take_rtcp(STRANGER, 5001, &found) != Taken::Stranger
        || table.take_rtcp(CLIENT, 5003, &found) != Taken::Stranger
    {
        return Err("an unregistered address or port was taken for a client".to_owned());
    }
    let about_us =
        found.iter().any(|p| matches!(p, Packet::Report { blocks, .. } if blocks.iter().any(|b| b.source == OURS)));
    let taken = table.take_rtcp(CLIENT, 5001, &found);
    if taken == Taken::Report && !about_us {
        return Err("a report that is not about our stream kept the session".to_owned());
    }
    if taken == Taken::Goodbye && !about_us {
        return Err("a goodbye ended a session whose client never reported on our stream".to_owned());
    }
    if (taken == Taken::Report) != session.last_report().is_some() && taken != Taken::Goodbye {
        return Err(format!("{taken:?} and a last report of {:?}", session.last_report()));
    }
    // The send queue's framing, on the same bytes.
    let mut used = 0usize;
    for (_, packet) in packets(data) {
        used = used.checked_add(4 + packet.len()).ok_or("sizes overflow")?;
    }
    if used > data.len() {
        return Err(format!("{used} bytes of packets cut from {} bytes", data.len()));
    }
    Ok(())
}
