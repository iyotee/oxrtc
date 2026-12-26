//! MPEG-TS made here and sent at a port, for the tests that need no FFmpeg.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::{Codec, Frame, TrackInfo};
use oxrtc_mpegts::{MuxOptions, StreamMux};

/// A transport stream of `frames` Opus packets of 20 ms, the tables every
/// 100 ms, written by the crate's own muxer.
pub fn opus_ts(frames: usize) -> Vec<u8> {
    let tracks = [TrackInfo::audio(Codec::Opus, 48_000, 2)];
    let mut mux = StreamMux::new(&tracks, MuxOptions { muxdelay_ms: 0, ..MuxOptions::default() }).unwrap();
    let mut out = mux.tables().to_vec();
    for n in 0..frames {
        let mut packet = vec![0xF8, 0xFF, 0xFE];
        packet.extend((0..40).map(|i| u8::try_from((n + i) % 251).unwrap()));
        let frame = Frame::new(0, i64::try_from(n).unwrap() * 960, true, Bytes::from(packet));
        out.extend_from_slice(&mux.push(0, &frame).unwrap());
    }
    out
}

/// A thread that sends `bytes` in datagrams of `datagram` bytes at `port` of
/// the loopback, one every `every`, and stops when dropped.
pub struct Sender {
    pub local_port: u16,
    pub sent: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Sender {
    pub fn start(bytes: Vec<u8>, port: u16, datagram: usize, every: Duration) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let local_port = socket.local_addr().unwrap().port();
        let (stop, sent) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (stop_in, sent_in) = (stop.clone(), sent.clone());
        let thread = std::thread::spawn(move || {
            for piece in bytes.chunks(datagram) {
                if stop_in.load(Ordering::Relaxed) {
                    break;
                }
                let _ = socket.send_to(piece, ("127.0.0.1", port));
                sent_in.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(every);
            }
        });
        Self { local_port, sent, stop, thread: Some(thread) }
    }

    /// Waits for the last datagram to go.
    pub fn finish(mut self) {
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
