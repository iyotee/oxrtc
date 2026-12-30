//! What the real-path tests put around the state machines: a socket, and the
//! few AMF0 commands that get a real client to publish or play (the command
//! layer itself is SRV2's), the media of an FLV file, and the processes of the
//! reference servers.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

pub mod media;
pub mod peers;

use std::time::Duration;

use bytes::{Bytes, BytesMut};
use oxrtc_rtmp::message::{AUDIO, COMMAND_AMF0, DATA_AMF0, VIDEO};
use oxrtc_rtmp::{
    ChunkLimits, ChunkReader, ChunkWriter, ClientHandshake, Control, Flow, LimitType, Message, ServerHandshake,
    UserControl,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The longest any peer is waited for.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// A value of AMF0, as much of it as these tests write.
pub enum Amf<'a> {
    Text(&'a str),
    Number(f64),
    Null,
    Object(&'a [(&'a str, Amf<'a>)]),
}

fn amf_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&u16::try_from(text.len()).unwrap().to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

pub fn amf(out: &mut Vec<u8>, value: &Amf) {
    match value {
        Amf::Text(text) => {
            out.push(2);
            amf_text(out, text);
        }
        Amf::Number(number) => {
            out.push(0);
            out.extend_from_slice(&number.to_be_bytes());
        }
        Amf::Null => out.push(5),
        Amf::Object(members) => {
            out.push(3);
            for (name, value) in *members {
                amf_text(out, name);
                amf(out, value);
            }
            out.extend_from_slice(&[0, 0, 9]);
        }
    }
}

/// The name and transaction number of an AMF0 command, and the bytes after
/// them.
pub fn command(payload: &[u8]) -> Option<(String, f64, &[u8])> {
    if payload.first() != Some(&2) {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([payload[1], payload[2]]));
    let name = String::from_utf8_lossy(&payload[3..3 + length]).into_owned();
    let rest = &payload[3 + length..];
    if rest.first() != Some(&0) {
        return Some((name, 0.0, rest));
    }
    let number = f64::from_be_bytes(rest[1..9].try_into().unwrap());
    Some((name, number, &rest[9..]))
}

/// Whether `payload` holds `text` anywhere: enough to find a status code.
pub fn holds(payload: &[u8], text: &str) -> bool {
    payload.windows(text.len()).any(|w| w == text.as_bytes())
}

/// One connection, through the crate's reader, writer and flow control.
pub struct Wire {
    socket: TcpStream,
    input: BytesMut,
    pub reader: ChunkReader,
    pub writer: ChunkWriter,
    pub flow: Flow,
    /// Every byte the peer sent, the handshake's included, up to 1 MiB.
    pub received: Vec<u8>,
}

impl Wire {
    fn new(socket: TcpStream) -> Self {
        socket.set_nodelay(true).unwrap();
        Self {
            socket,
            input: BytesMut::new(),
            reader: ChunkReader::new(ChunkLimits::default()),
            writer: ChunkWriter::default(),
            flow: Flow::default(),
            received: Vec::new(),
        }
    }

    async fn fill(&mut self) -> bool {
        let mut buffer = vec![0u8; 16 * 1024];
        match tokio::time::timeout(TIMEOUT, self.socket.read(&mut buffer)).await.expect("the peer said nothing") {
            Ok(0) | Err(_) => false,
            Ok(n) => {
                self.keep(&buffer[..n]);
                true
            }
        }
    }

    fn keep(&mut self, bytes: &[u8]) {
        if self.received.len() < 1 << 20 {
            self.received.extend_from_slice(bytes);
        }
        self.input.extend_from_slice(bytes);
    }

    /// A client's handshake as a server takes it.
    pub async fn accept(socket: TcpStream) -> (Self, ServerHandshake) {
        let mut wire = Self::new(socket);
        let mut handshake = ServerHandshake::new(0);
        while !handshake.is_done() {
            assert!(wire.fill().await, "closed during the handshake");
            let mut out = Vec::new();
            let used = handshake.advance(&wire.input, &mut out).unwrap();
            let _ = wire.input.split_to(used);
            wire.socket.write_all(&out).await.unwrap();
        }
        (wire, handshake)
    }

    /// A client's handshake; `start` is `ClientHandshake::plain` or `digest`.
    pub async fn connect(
        socket: TcpStream,
        start: impl FnOnce(&mut Vec<u8>) -> ClientHandshake,
    ) -> (Self, ClientHandshake, Vec<u8>) {
        let mut wire = Self::new(socket);
        let mut out = Vec::new();
        let mut handshake = start(&mut out);
        wire.socket.write_all(&out).await.unwrap();
        while !handshake.is_done() {
            assert!(wire.fill().await, "closed during the handshake");
            let mut out = Vec::new();
            let used = handshake.advance(&wire.input, &mut out).unwrap();
            let _ = wire.input.split_to(used);
            wire.socket.write_all(&out).await.unwrap();
        }
        let server = wire.received.clone();
        (wire, handshake, server)
    }

    /// The next message, the acknowledgements and control replies sent on the
    /// way. `None` once the peer has closed.
    pub async fn next(&mut self) -> Option<Message> {
        loop {
            let before = self.input.len();
            let read = self.reader.read(&mut self.input).expect("a chunk stream we cannot read");
            if let Some(ack) = self.flow.received(before - self.input.len()) {
                self.send(&ack.message()).await;
            }
            if let Some(message) = read {
                if let Some(reply) =
                    Control::parse(message.type_id, &message.payload).and_then(|c| self.flow.on_control(&c))
                {
                    self.send(&reply.message()).await;
                }
                return Some(message);
            }
            if !self.fill().await {
                return None;
            }
        }
    }

    /// The next message and the number of bytes read for it, with no control
    /// reply and no acknowledgement: for a caller that has a session of its
    /// own to answer them. `None` once the peer has closed.
    pub async fn next_counted(&mut self) -> Option<(Message, usize)> {
        let mut used = 0;
        loop {
            let before = self.input.len();
            let read = self.reader.read(&mut self.input).expect("a chunk stream we cannot read");
            used += before - self.input.len();
            if let Some(message) = read {
                return Some((message, used));
            }
            if !self.fill().await {
                return None;
            }
        }
    }

    /// Takes what the peer sent without waiting; false once it has closed.
    pub fn drain(&mut self) -> bool {
        let mut buffer = [0u8; 4096];
        loop {
            match self.socket.try_read(&mut buffer) {
                Ok(0) => return false,
                Ok(n) => self.keep(&buffer[..n]),
                Err(e) => return e.kind() == std::io::ErrorKind::WouldBlock,
            }
        }
    }

    /// Bytes written by hand.
    pub async fn raw(&mut self, bytes: &[u8]) {
        self.socket.write_all(bytes).await.unwrap();
    }

    pub async fn send(&mut self, message: &Message) -> bool {
        self.send_times(message, 1).await
    }

    /// The same message `times` over, in one write.
    pub async fn send_times(&mut self, message: &Message, times: usize) -> bool {
        let mut out = Vec::new();
        for _ in 0..times {
            self.writer.write(message, &mut out).unwrap();
        }
        self.socket.write_all(&out).await.is_ok()
    }

    pub async fn command(&mut self, stream_id: u32, values: &[Amf<'_>]) {
        let mut payload = Vec::new();
        for value in values {
            amf(&mut payload, value);
        }
        let message =
            Message { chunk_stream_id: 3, timestamp: 0, type_id: COMMAND_AMF0, stream_id, payload: payload.into() };
        self.send(&message).await;
    }

    /// What a server says to `connect`: the window, the bandwidth, a stream
    /// begin, its chunk size and the result.
    async fn answer_connect(&mut self, transaction: f64) {
        let window = self.flow.announce(2_500_000);
        self.send(&window.message()).await;
        self.send(&Control::SetPeerBandwidth { size: 2_500_000, limit: LimitType::Dynamic }.message()).await;
        self.send(&Control::UserControl(UserControl::StreamBegin(0)).message()).await;
        let mut out = Vec::new();
        self.writer.set_chunk_size(4096, &mut out).unwrap();
        self.socket.write_all(&out).await.unwrap();
        self.command(
            0,
            &[
                Amf::Text("_result"),
                Amf::Number(transaction),
                Amf::Object(&[("fmsVer", Amf::Text("FMS/3,0,1,123")), ("capabilities", Amf::Number(31.0))]),
                Amf::Object(&[
                    ("level", Amf::Text("status")),
                    ("code", Amf::Text("NetConnection.Connect.Success")),
                    ("objectEncoding", Amf::Number(0.0)),
                ]),
            ],
        )
        .await;
    }

    pub async fn status(&mut self, code: &str) {
        let info = [("level", Amf::Text("status")), ("code", Amf::Text(code))];
        self.command(1, &[Amf::Text("onStatus"), Amf::Number(0.0), Amf::Null, Amf::Object(&info)]).await;
    }

    /// Answers a client's commands until it says `publish` or `play`, and
    /// returns that word with every message it sent on the way.
    pub async fn welcome(&mut self) -> (String, Vec<Message>) {
        let mut seen = Vec::new();
        loop {
            let message = self.next().await.expect("closed before publish or play");
            seen.push(message.clone());
            if message.type_id != COMMAND_AMF0 {
                continue;
            }
            let (name, transaction, _) = command(&message.payload).expect("an AMF0 command");
            match name.as_str() {
                "connect" => self.answer_connect(transaction).await,
                "createStream" => {
                    let values = [Amf::Text("_result"), Amf::Number(transaction), Amf::Null, Amf::Number(1.0)];
                    self.command(0, &values).await;
                }
                "releaseStream" | "FCPublish" => {
                    self.command(0, &[Amf::Text("_result"), Amf::Number(transaction), Amf::Null]).await;
                }
                "getStreamLength" => {
                    let values = [Amf::Text("_result"), Amf::Number(transaction), Amf::Null, Amf::Number(0.0)];
                    self.command(0, &values).await;
                }
                "publish" => {
                    self.status("NetStream.Publish.Start").await;
                    return (name, seen);
                }
                "play" => {
                    self.send(&Control::UserControl(UserControl::StreamBegin(1)).message()).await;
                    self.status("NetStream.Play.Reset").await;
                    self.status("NetStream.Play.Start").await;
                    return (name, seen);
                }
                _ => {}
            }
        }
    }
}

/// A media message of an FLV tag, on the chunk streams a server uses.
pub fn media_message(type_id: u8, timestamp: u32, payload: Bytes) -> Message {
    let chunk_stream_id = match type_id {
        AUDIO => 4,
        VIDEO => 6,
        DATA_AMF0 => 5,
        _ => 3,
    };
    Message { chunk_stream_id, timestamp, type_id, stream_id: 1, payload }
}
