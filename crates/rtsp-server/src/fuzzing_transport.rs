//! The `Transport` harness: any bytes as the value of a `Transport` header.

use rtsp_types::headers::TRANSPORT;
use rtsp_types::{Message, StatusCode};

use crate::transport::{
    self, Bad, LowerTransport, MAX_HEADER_BYTES, MAX_OFFERS, Offer, Profile, Role, assign_channels, choose,
    choose_among, tcp_answer, udp_answer,
};
use crate::wire::{encode, reply};

/// Every subset of the three transports, as `rtsp.transports` could name them.
fn allowed_sets() -> Vec<Vec<LowerTransport>> {
    let all = [LowerTransport::Tcp, LowerTransport::Udp, LowerTransport::Multicast];
    (0..8u8)
        .map(|mask| all.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, t)| *t).collect())
        .collect()
}

fn fits(offer: &Offer, allowed: &[LowerTransport], role: Role) -> bool {
    let mode = match role {
        Role::Reader => offer.mode_play || !offer.mode_record,
        Role::Publisher => offer.mode_record || !offer.mode_play,
    };
    // What runs today is TCP alone.
    offer.profile == Profile::Avp
        && mode
        && offer.lower == Some(LowerTransport::Tcp)
        && allowed.contains(&LowerTransport::Tcp)
}

/// Any bytes as a `Transport` value. Never a panic; a value of more than
/// [`MAX_HEADER_BYTES`] or more than [`MAX_OFFERS`] offers is refused and no
/// other is, for that reason; every pair of channels or ports read is a real
/// pair; the offer chosen, for any set of allowed transports and either end of
/// the session, is the first that fits, and the answer written for it is made
/// of the characters of a number-only answer, parses back (here and through
/// `rtsp-types`' response parser) to the channels granted, and carries no byte
/// of the offer's text.
pub fn transport_header(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    let offers = match transport::parse(&text) {
        Ok(offers) => offers,
        Err(Bad::TooLong) if text.len() > MAX_HEADER_BYTES => return Ok(()),
        Err(Bad::TooLong) => return Err(format!("{} bytes refused as too long", text.len())),
        Err(Bad::TooMany) => return Ok(()),
        Err(_) => return Ok(()),
    };
    if text.len() > MAX_HEADER_BYTES {
        return Err(format!("{} bytes read, the cap is {MAX_HEADER_BYTES}", text.len()));
    }
    if offers.len() > MAX_OFFERS {
        return Err(format!("{} offers read, the cap is {MAX_OFFERS}", offers.len()));
    }
    for offer in &offers {
        if offer.channels.is_some_and(|(a, b)| a >= b) {
            return Err(format!("channels {:?} are no pair", offer.channels));
        }
        for ports in [offer.client_ports, offer.server_ports].into_iter().flatten() {
            if ports.0 == 0 || ports.0 >= ports.1 {
                return Err(format!("ports {ports:?} are no pair"));
            }
        }
    }
    // A server that runs UDP too: the first offer that fits is still the one
    // taken, and the answer to a UDP one holds the client's ports as numbers.
    for allowed in allowed_sets() {
        let running = [LowerTransport::Tcp, LowerTransport::Udp];
        let chosen = choose_among(&offers, &allowed, &running, Role::Reader);
        let first = offers.iter().find(|offer| {
            offer.profile == Profile::Avp
                && (offer.mode_play || !offer.mode_record)
                && offer.lower.is_some_and(|lower| running.contains(&lower) && allowed.contains(&lower))
        });
        if chosen != first {
            return Err(format!("{allowed:?} with UDP: chose {chosen:?}, the first that fits is {first:?}"));
        }
        let Some(offer) = chosen.filter(|offer| offer.lower == Some(LowerTransport::Udp)) else { continue };
        let Some(ports) = offer.client_ports else { continue };
        let answer = udp_answer(ports, (8000, 8001), 0xDEAD_BEEF);
        if !answer.bytes().all(|b| b.is_ascii_alphanumeric() || b"/;=-_".contains(&b)) {
            return Err(format!("the answer {answer:?} holds more than numbers and the grammar"));
        }
        match transport::parse(&answer).map_err(|why| format!("our answer {answer:?} is refused: {why:?}"))?.as_slice()
        {
            [one]
                if one.lower == Some(LowerTransport::Udp)
                    && one.client_ports == Some(ports)
                    && one.server_ports == Some((8000, 8001)) => {}
            other => return Err(format!("our answer {answer:?} reads back as {other:?}")),
        }
    }
    for allowed in allowed_sets() {
        for role in [Role::Reader, Role::Publisher] {
            let chosen = choose(&offers, &allowed, role);
            let first = offers.iter().find(|offer| fits(offer, &allowed, role));
            if chosen != first {
                return Err(format!("{allowed:?} {role:?}: chose {chosen:?}, the first that fits is {first:?}"));
            }
            let Some(offer) = chosen else { continue };
            let channels = assign_channels(offer.channels, &[])
                .ok_or_else(|| format!("no channels for {offer:?} with none taken"))?;
            if offer.channels.is_some_and(|asked| asked != channels) {
                return Err(format!("asked for {:?}, granted {channels:?}", offer.channels));
            }
            let answer = tcp_answer(channels, Some(0xDEAD_BEEF), role);
            if !answer.bytes().all(|b| b.is_ascii_alphanumeric() || b"/;=-".contains(&b)) {
                return Err(format!("the answer {answer:?} holds more than numbers and the grammar"));
            }
            let back = transport::parse(&answer).map_err(|why| format!("our answer {answer:?} is refused: {why:?}"))?;
            match back.as_slice() {
                [one] if one.lower == Some(LowerTransport::Tcp) && one.channels == Some(channels) => {}
                other => return Err(format!("our answer {answer:?} reads back as {other:?}")),
            }
            // As a header of a response: the same text after one more parse.
            let request = rtsp_types::Request::builder(rtsp_types::Method::Setup, rtsp_types::Version::V1_0)
                .request_uri(rtsp_types::Url::parse("rtsp://h/x").map_err(|e| e.to_string())?)
                .header(rtsp_types::headers::CSEQ, "1")
                .build(Vec::new());
            let bytes = encode(&reply(&request, StatusCode::Ok).header(TRANSPORT, answer.as_str()).build(Vec::new()));
            let (message, consumed) =
                Message::<Vec<u8>>::parse(bytes.as_ref()).map_err(|e| format!("response does not parse: {e:?}"))?;
            let Message::Response(response) = message else { return Err("response parses as a request".to_owned()) };
            if consumed != bytes.len() || response.header(&TRANSPORT).map(|v| v.as_str()) != Some(answer.as_str()) {
                return Err(format!("the answer {answer:?} is not what the response carries"));
            }
        }
    }
    Ok(())
}
