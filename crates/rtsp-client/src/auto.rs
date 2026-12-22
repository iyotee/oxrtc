//! `#transport=auto` (F13C3, D144): UDP first, TCP when UDP does not work.
//!
//! MediaMTX's `automatic` (measured on 1.21.3, `scripts/rtsp_auto_measure.py`)
//! switches in two cases: the camera answers 461 to the UDP SETUP (the same
//! SETUP is sent again over TCP on the connection it has, one round trip), and
//! no UDP packet arrives within 3 s of PLAY (TEARDOWN, then DESCRIBE, SETUP
//! and PLAY again over TCP: the first picture is 3 s late), and it forgets
//! both with the connection. This client does the same two things, and two
//! better ones:
//!
//! * a source that fell back remembers it (`transport.rs`), so a reconnection
//!   does not pay the silence again, and UDP is tried again at growing
//!   spacing;
//! * after a short grace without a UDP packet a TCP session is opened beside
//!   the UDP one, and the first of the two to deliver is kept: the picture of
//!   a camera behind a network that drops UDP comes about the grace plus a
//!   handshake after PLAY, not 3 s.
//!
//! The first is for the cameras that answer 461; the second needs no second
//! connection when the UDP packets come within the grace, which is the case of
//! every camera that works. `#transport=udp` never comes here: an operator who
//! forces UDP gets its error.

use std::time::Duration;

use futures_util::StreamExt;
use oxrtc_core::SourceError;
use retina::client::PacketItem;
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::codec::classify_error;
use crate::driver::{Opened, RtspDriver};
use crate::transport::Wire;

/// What a playing session delivers first: an item, an error, or its end.
pub(crate) type First = Option<Result<PacketItem, retina::Error>>;

impl RtspDriver {
    /// Connects the source: the carrier its transport says, or for `auto` the
    /// one the policy picks, with the item the session has already delivered
    /// when the policy had to wait for one.
    pub(crate) async fn open(&self, max_frame: usize) -> Result<(Opened, Option<First>), SourceError> {
        match self.fixed() {
            Some(wire) => Ok((self.connect(wire, max_frame).await?, None)),
            None => self.open_auto(max_frame).await,
        }
    }

    async fn open_auto(&self, max_frame: usize) -> Result<(Opened, Option<First>), SourceError> {
        if self.policy.pick() == Wire::Tcp {
            let mut opened = self.connect(Wire::Tcp, max_frame).await?;
            let left = self.policy.remaining().map_or(0, |left| left.as_secs());
            opened.fallback = Some(format!("udp: failed before, tried again in {left} s"));
            return Ok((opened, None));
        }
        let mut udp = self.connect(Wire::Udp, max_frame).await?;
        let settings = self.target.udp;
        if udp.wire == Wire::Tcp || settings.silence_ms == 0 {
            // The camera refused UDP at SETUP (`handshake` said so), or the
            // file says never to switch for silence.
            return Ok((udp, None));
        }
        let silence = Duration::from_millis(u64::from(settings.silence_ms));
        let grace = match settings.grace_ms {
            0 => silence,
            ms => Duration::from_millis(u64::from(ms)).min(silence),
        };
        let started = Instant::now();
        if let Ok(first) = tokio::time::timeout(grace, udp.playing.next()).await {
            return Ok((udp, Some(first)));
        }
        // No packet within the grace. TCP is tried beside UDP, unless the
        // grace is the whole silence.
        let deadline = started + silence;
        let mut tcp_error = None;
        let tcp = self.connect_first(max_frame);
        tokio::pin!(tcp);
        let mut raced = grace < silence;
        let mut won = None;
        while raced {
            tokio::select! {
                biased;
                first = udp.playing.next() => return Ok((udp, Some(first))),
                done = &mut tcp, if tcp_error.is_none() => match done {
                    Ok(pair) => {
                        won = Some(pair);
                        raced = false;
                    }
                    Err(e) => {
                        debug!(source = %self.label, error = %e, "the TCP session opened beside UDP failed");
                        tcp_error = Some(e);
                    }
                },
                () = tokio::time::sleep_until(deadline) => raced = false,
            }
        }
        // UDP is given up: it sent nothing for the whole silence, or TCP
        // delivered before it did. What is learned does not wait for the TCP
        // session to work (a camera that rations its sessions refuses it,
        // and still has no UDP to give).
        let waited = started.elapsed();
        let memory = self.policy.fell_back();
        let ms = waited.as_millis();
        warn!(
            source = %self.label,
            "no UDP packet in {ms} ms; reading over TCP, UDP is tried again in {} s",
            memory.as_secs()
        );
        let tcp_opened = match won {
            Some(pair) => Ok(pair),
            // The whole silence has passed (or the grace was all of it): UDP
            // is given up. A TCP session that failed beside it is tried
            // again alone, the camera may ration its sessions.
            None => {
                let beside = match tcp_error {
                    None if grace < silence => Some(tcp.await),
                    Some(e) => Some(Err(e)),
                    None => None,
                };
                match beside {
                    Some(Ok(pair)) => Ok(pair),
                    _ => {
                        drop(udp);
                        self.connect_first(max_frame).await
                    }
                }
            }
        };
        let (mut opened, first) = tcp_opened?;
        opened.fallback = Some(format!("udp: no packet in {ms} ms"));
        Ok((opened, Some(first)))
    }

    /// A TCP session and the first item it delivers: the one that has to
    /// work for UDP to be given up.
    async fn connect_first(&self, max_frame: usize) -> Result<(Opened, First), SourceError> {
        let mut opened = self.connect(Wire::Tcp, max_frame).await?;
        let first = tokio::time::timeout(self.target.stall_timeout, opened.playing.next())
            .await
            .map_err(|_| SourceError::Stalled)?;
        match first {
            None => Err(SourceError::Ended),
            Some(Err(e)) => Err(classify_error(&e)),
            first => Ok((opened, first)),
        }
    }
}
