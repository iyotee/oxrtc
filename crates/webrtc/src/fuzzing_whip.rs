//! The harness of what a publisher's offer makes this server read: the lines
//! that send, the codecs it receives on them, the lines it refuses, and the
//! answer str0m makes of the rest ([`whip_offer`]).

use std::net::SocketAddr;
use std::sync::Arc;

use str0m::change::SdpOffer;

use crate::candidates::LocalCandidates;
use crate::client::codecs::{ACCEPTED, Role, config_for};
use crate::ingest::offer::{MAX_PUBLISH_LINES, media_lines, read};
use crate::ingest::rewrite::for_str0m;
use crate::negotiate::negotiate;
use crate::{MAX_NAMED, MAX_PUBLISH_OFFER_BYTES};

/// Any bytes as a publisher's offer, taken as `accept_publisher` takes one:
/// past the size and line bounds it is refused before str0m sees it; otherwise
/// the lines are read, and each must keep the bounds (at most 24 codecs, each
/// one this server receives, once, of the line's kind; at most [`MAX_NAMED`]
/// names, once each), the refused positions name lines of the offer and none
/// of them also carries a track, and the offer with its refused lines written
/// in is answered or refused by str0m without a panic - the answer receiving
/// only (`recvonly` or `inactive`, never `sendonly` or `sendrecv`) and
/// listing no codec the offer did not.
pub fn whip_offer(data: &[u8]) -> Result<(), String> {
    if data.len() > MAX_PUBLISH_OFFER_BYTES {
        return Ok(());
    }
    let text = String::from_utf8_lossy(data);
    if media_lines(&text) > MAX_PUBLISH_LINES {
        return Ok(());
    }
    let Ok(offer) = SdpOffer::from_sdp_string(&text) else { return Ok(()) };
    let total = offer.media_lines.len();
    let found = read(&offer);
    if found.lines.len() + found.refused.len() > total {
        return Err(format!("{} lines and {} refusals for {total} lines", found.lines.len(), found.refused.len()));
    }
    if found.named.len() > MAX_NAMED || has_duplicate(&found.named) {
        return Err(format!("names {:?}", found.named));
    }
    for line in &found.lines {
        if line.codecs.is_empty() || line.codecs.len() > 24 || has_duplicate(&line.codecs) {
            return Err(format!("codecs of a line: {:?}", line.codecs));
        }
        if let Some(wrong) = line.codecs.iter().find(|c| !ACCEPTED.contains(c) || c.kind() != line.kind) {
            return Err(format!("{wrong:?} on a {:?} line", line.kind));
        }
    }
    if found.refused.iter().any(|at| *at >= total) || has_duplicate(&found.refused) {
        return Err(format!("refused {:?} of {total} lines", found.refused));
    }
    if found
        .lines
        .iter()
        .any(|l| offer.media_lines.iter().enumerate().any(|(at, m)| m.mid() == l.mid && found.refused.contains(&at)))
    {
        return Err("a refused line also carries a track".into());
    }
    let written = SdpOffer::from_sdp_string(&for_str0m(&text, &found.refused))
        .map_err(|_| "the offer with its refused lines no longer reads".to_owned())?;
    let local = LocalCandidates { host: vec![SocketAddr::from(([127, 0, 0, 1], 5000))], ..LocalCandidates::default() };
    let crypto = Arc::new(str0m::crypto::from_feature_flags());
    let cert = crypto.dtls_provider.generate_certificate().ok_or("no certificate")?;
    let config = config_for(&ACCEPTED, Role::Answer).set_ice_lite(true).set_crypto_provider(crypto).set_dtls_cert(cert);
    let Ok((_rtc, answer)) = negotiate(config, &local, written) else { return Ok(()) };
    let answer = answer.to_sdp_string();
    let offered = codec_names(&text);
    for line in answer.lines().map(str::trim) {
        if line == "a=sendonly" || line == "a=sendrecv" {
            return Err(format!("the answer sends: {line}"));
        }
        if let Some(name) = line.strip_prefix("a=rtpmap:").and_then(|rest| rest.split_whitespace().nth(1)) {
            let name = name.to_ascii_lowercase();
            if !offered.contains(&name) {
                return Err(format!("the answer lists {name}, which the offer did not"));
            }
        }
    }
    Ok(())
}

fn has_duplicate<T: PartialEq>(items: &[T]) -> bool {
    items.iter().enumerate().any(|(n, a)| items.iter().skip(n + 1).any(|b| a == b))
}

/// The codec names (`h264/90000`) an SDP's `a=rtpmap` lines give, lower case.
fn codec_names(sdp: &str) -> Vec<String> {
    sdp.lines()
        .filter_map(|line| line.trim().strip_prefix("a=rtpmap:"))
        .filter_map(|rest| rest.split_whitespace().nth(1))
        .map(str::to_ascii_lowercase)
        .collect()
}

#[cfg(test)]
#[path = "fuzzing_whip_tests.rs"]
mod tests;
