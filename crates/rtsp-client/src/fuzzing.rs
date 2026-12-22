//! Harness of the fuzz target `source_spec` (`fuzz/`) and of the property
//! tests that run the same code on stable (`fuzzing_tests.rs`): the options of
//! a camera source, read from any text.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by itself.

use std::time::Duration;

use oxrtc_core::{SourceSpec, SpecError};

use crate::options::{ClientTransport, Transport};
use crate::target::{self, Defaults, Target};

/// A password that no refusal, no listing and no debug text may repeat.
const SECRET: &str = "hunter2zz";

const SCHEMES: [&str; 9] =
    ["rtsp", "rtsps", "rtspx", "rtsq", "rtsp+ws", "rtsps+ws", "rtsp+http", "rtsps+http", "rtsp+ftp"];

/// Any text as the options of a camera source, once as a whole spec and once
/// after a URL with a password, for each scheme this client reads and each
/// default transport.
///
/// Read, a source is a camera or our own relay or is refused with a message
/// that is bounded and never repeats the password; a camera's stall timeout is
/// within `#timeout`'s range, its URL carries no user information, `#verify`
/// is only ever on for a camera with TLS under it, a tunnel has a host and a target, `rtspx` is TLS with the scheme
/// `rtsps` once read, and only a transport this client does is accepted (`#any_port` only over UDP).
pub fn camera_source(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let defaults = |transport| Defaults {
        stall_timeout: Duration::from_secs(15),
        transport,
        udp: crate::UdpSettings::default(),
        bind: None,
    };
    if let Ok(spec) = SourceSpec::parse(text) {
        let _ = target::parse(&spec, &[8554], defaults(ClientTransport::Tcp));
    }
    // Each scheme with a password in its URL, and go2rtc's tunnel with one in the tunnel's.
    let mut sources: Vec<String> =
        SCHEMES.iter().map(|scheme| format!("{scheme}://user:{SECRET}@camera.example:554/live#{text}")).collect();
    sources.push(format!("rtsp://camera.example/live#transport=ws://admin:{SECRET}@tunnel.example:8080/ws?k=1#{text}"));
    sources.push(format!("rtsp://camera.example/live#transport=wss://admin:{SECRET}@tunnel.example/ws#{text}"));
    for raw in sources {
        let Ok(spec) = SourceSpec::parse(&raw) else { continue };
        for transport in [ClientTransport::Tcp, ClientTransport::Udp, ClientTransport::Multicast, ClientTransport::Auto]
        {
            match target::parse(&spec, &[8554], defaults(transport)) {
                Ok(Target::Camera(camera)) => {
                    if format!("{camera:?}").contains(SECRET) {
                        return Err("the password is in the debug text of a camera".into());
                    }
                    if camera.url.password().is_some() || !camera.url.username().is_empty() {
                        return Err("the camera's URL kept its user information".into());
                    }
                    if !(1..=3600).contains(&camera.stall_timeout.as_secs()) {
                        return Err(format!("a stall timeout of {:?}", camera.stall_timeout));
                    }
                    if camera.verify && !camera.uses_tls() {
                        return Err(format!("#verify on for a {} source with no TLS", camera.scheme));
                    }
                    if let Some(tunnel) = &camera.tunnel {
                        if tunnel.host.is_empty() || !tunnel.target.starts_with('/') || tunnel.port == 0 {
                            return Err(format!(
                                "a tunnel to {:?} port {} asking {:?}",
                                tunnel.host, tunnel.port, tunnel.target
                            ));
                        }
                        let secure = spec.base().starts_with("rtsps+")
                            || spec.fragment("transport").is_some_and(|t| t.starts_with("wss://"));
                        if tunnel.tls != secure {
                            return Err(format!("a tunnel whose TLS is {} for {raw:?}", tunnel.tls));
                        }
                    }
                    if camera.tls != matches!(camera.scheme, "rtsps" | "rtspx") {
                        return Err(format!("tls is {} for {}", camera.tls, camera.scheme));
                    }
                    if camera.scheme == "rtspx" && camera.url.scheme() != "rtsps" {
                        return Err("rtspx is not named rtsps once read".into());
                    }
                    if !matches!(
                        camera.transport,
                        Transport::Rtp(ClientTransport::Tcp | ClientTransport::Udp | ClientTransport::Auto)
                    ) {
                        return Err(format!("{:?} accepted before it is done", camera.transport));
                    }
                    if camera.any_port
                        && !matches!(camera.transport, Transport::Rtp(ClientTransport::Udp | ClientTransport::Auto))
                    {
                        return Err(format!("#any_port on over {:?}", camera.transport));
                    }
                }
                Ok(Target::Loopback { .. }) => {}
                Err(error) => {
                    let said = error.to_string();
                    if said.contains(SECRET) {
                        return Err(format!("the password is in a refusal: {said}"));
                    }
                    if said.len() > 400 {
                        return Err(format!("a refusal of {} bytes", said.len()));
                    }
                    if !matches!(error, SpecError::Invalid(_) | SpecError::Unsupported(_)) {
                        return Err(format!("an unexpected refusal: {error:?}"));
                    }
                }
            }
        }
    }
    Ok(())
}

/// UDP datagrams of any sequence, length and spacing through the reorder
/// buffer a UDP source puts its packets in (F13C2).
///
/// The first three bytes are the buffer's bounds; each four after them are a
/// datagram: its sequence number, how long after the last one it came (in
/// 2 ms steps, so a wait is crossed now and then), and its length class.
///
/// Whatever arrives: packets come out strictly forward (never one twice, never
/// one behind another), nothing is held beyond the bounds, every datagram is
/// delivered or counted as repeated or late (none is kept for ever), and a
/// buffer left alone releases all it holds.
pub fn udp_stream(data: &[u8]) -> Result<(), String> {
    use retina::client::{ReorderOptions, ReorderProbe};
    let Some((head, events)) = data.split_at_checked(3) else { return Ok(()) };
    let &[window, packets, kib] = head else { return Ok(()) };
    let options = ReorderOptions {
        window: Duration::from_millis(u64::from(window) % 201),
        max_packets: usize::from(packets % 64) + 1,
        max_bytes: usize::from(kib) * 1024,
    };
    let bound = options.max_bytes.max(65_536);
    let mut probe = ReorderProbe::new(options.clone());
    let (mut now, mut arrived, mut delivered) = (0u64, 0u64, 0u64);
    let mut last: Option<u16> = None;
    let mut check = |seqs: &[u16], delivered: &mut u64| -> Result<(), String> {
        for &seq in seqs {
            if let Some(prev) = last {
                // A jump past the buffer goes on from the new number: up to
                // 0x7fff past the one expected, which is 0x8000 past the last.
                let step = seq.wrapping_sub(prev);
                if step == 0 || step > 0x8000 {
                    return Err(format!("{seq} delivered after {prev}"));
                }
            }
            last = Some(seq);
            *delivered += 1;
        }
        Ok(())
    };
    for &[seq_hi, seq_lo, gap, size] in events.as_chunks::<4>().0 {
        now += u64::from(gap) * 2;
        let seq = u16::from_be_bytes([seq_hi, seq_lo]);
        let len = 12 + usize::from(size) * 250;
        arrived += 1;
        check(&probe.arrive(seq, now, len), &mut delivered)?;
        let (packets, bytes) = probe.held();
        if packets > options.max_packets || bytes > bound {
            return Err(format!(
                "{packets} packets and {bytes} bytes held, bounds {} and {bound}",
                options.max_packets
            ));
        }
    }
    check(&probe.expire(now + 1_000_000), &mut delivered)?;
    let (packets, bytes) = probe.held();
    if packets != 0 || bytes != 0 {
        return Err(format!("{packets} packets and {bytes} bytes still held after the end"));
    }
    let stats = probe.stats();
    if delivered + stats.duplicate + stats.late != arrived {
        return Err(format!(
            "{arrived} arrived, {delivered} delivered, {} repeated, {} late",
            stats.duplicate, stats.late
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
