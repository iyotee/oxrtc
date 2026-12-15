//! What FFmpeg 8.0.1, go2rtc 1.9.15 and MediaMTX 1.21.3 were captured sending
//! (`tests/fixtures/*.bin`: the first bytes of a connection, the handshake
//! included; `-publish` and `-play` are a client's, `-server` a server's),
//! read again: what the table of D86 states. The captures are written by the
//! tests of `ffmpeg.rs` and `references.rs` with `OXRTC_RTMP_CAPTURE=<dir>`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use bytes::BytesMut;
use oxrtc_rtmp::message::{AUDIO, COMMAND_AMF0, DATA_AMF0, VIDEO};
use oxrtc_rtmp::{
    ChunkLimits, ChunkReader, ClientHandshake, Control, Form, Message, ReaderStats, Scheme, ServerHandshake,
};

struct Session {
    form: Form,
    messages: Vec<Message>,
    stats: ReaderStats,
    chunk_size: usize,
}

/// Reads one capture in reads of `step` bytes.
fn read(name: &str, step: usize) -> Session {
    let path = format!("{}/tests/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"));
    let data = std::fs::read(path).unwrap();
    let (form, used) = if name.ends_with("-server") {
        let mut handshake = ClientHandshake::plain(0, &mut Vec::new()).unwrap();
        let used = handshake.advance(&data, &mut Vec::new()).unwrap();
        assert!(handshake.is_done());
        (handshake.server_form(), used)
    } else {
        let mut handshake = ServerHandshake::new(0);
        let used = handshake.advance(&data, &mut Vec::new()).unwrap();
        assert!(handshake.is_done());
        (handshake.form(), used)
    };
    let mut reader = ChunkReader::new(ChunkLimits::default());
    let mut input = BytesMut::new();
    let mut messages = Vec::new();
    for piece in data[used..].chunks(step) {
        input.extend_from_slice(piece);
        while let Some(message) = reader.read(&mut input).unwrap() {
            messages.push(message);
        }
    }
    Session { form, messages, stats: reader.stats(), chunk_size: reader.chunk_size() }
}

impl Session {
    /// The AMF0 strings that start the command and data messages: their names.
    fn commands(&self) -> Vec<String> {
        self.messages
            .iter()
            .filter(|m| matches!(m.type_id, COMMAND_AMF0 | DATA_AMF0) && m.payload.first() == Some(&2))
            .map(|m| {
                let length = usize::from(u16::from_be_bytes([m.payload[1], m.payload[2]]));
                String::from_utf8_lossy(&m.payload[3..3 + length]).into_owned()
            })
            .collect()
    }

    fn controls(&self) -> Vec<Control> {
        self.messages.iter().filter_map(|m| Control::parse(m.type_id, &m.payload)).collect()
    }

    fn says(&self, text: &str) -> bool {
        self.messages.iter().any(|m| m.payload.windows(text.len()).any(|w| w == text.as_bytes()))
    }

    fn media(&self) -> usize {
        self.messages.iter().filter(|m| matches!(m.type_id, AUDIO | VIDEO)).count()
    }
}

const PUBLISH: [&str; 6] = ["connect", "releaseStream", "FCPublish", "createStream", "publish", "@setDataFrame"];
const SIGNED: Form = Form::Digest(Scheme::DigestFirst);

/// A capture, the form of its handshake, the chunk size it announces, the
/// `flashVer` of its `connect` (none from a server) and the names of its
/// command and data messages.
type Row = (&'static str, Form, usize, Option<&'static str>, &'static [&'static str]);

const TABLE: [Row; 7] = [
    ("ffmpeg-8-publish", SIGNED, 4096, Some("FMLE/3.0 (compatible; Lavf"), &PUBLISH),
    ("ffmpeg-8-play", SIGNED, 128, Some("LNX 9,0,124,2"), &["connect", "createStream", "getStreamLength", "play"]),
    ("go2rtc-1.9.15-publish", Form::Plain, 4096, Some("FMLE/3.0 (compatible; FMSc/1.0)"), &PUBLISH),
    (
        "go2rtc-1.9.15-play",
        Form::Plain,
        4096,
        Some("FMLE/3.0 (compatible; FMSc/1.0)"),
        &["connect", "createStream", "play"],
    ),
    ("go2rtc-1.9.15-server", Form::Plain, 4096, None, &["_result", "_result", "onStatus", "@setDataFrame"]),
    ("mediamtx-1.21.3-play", Form::Plain, 65536, Some("LNX 9,0,124,2"), &["connect", "createStream", "play"]),
    (
        "mediamtx-1.21.3-server",
        Form::Plain,
        65536,
        None,
        &["_result", "_result", "onStatus", "onStatus", "onStatus", "onStatus", "@setDataFrame"],
    ),
];

#[test]
fn every_capture_reads_as_the_table_says_whatever_the_reads() {
    for (name, form, chunk_size, flash_ver, commands) in TABLE {
        let whole = read(name, usize::MAX);
        for step in [1, 7, 1000] {
            let cut = read(name, step);
            assert_eq!((cut.messages, cut.stats), (whole.messages.clone(), whole.stats), "{name} by {step}");
        }
        let stats = whole.stats;
        assert_eq!((stats.too_long, stats.over_budget, stats.dropped), (0, 0, 0), "{name}");
        assert_eq!((whole.form, whole.chunk_size), (form, chunk_size), "{name}");
        assert_eq!(whole.commands(), commands, "{name}");
        if let Some(flash_ver) = flash_ver {
            assert!(whole.says(flash_ver), "{name}: no {flash_ver}");
        }
        // Every client and server announces its chunk size but FFmpeg's
        // player, and go2rtc starts every message with a whole header.
        let announced = whole.controls().contains(&Control::SetChunkSize(u32::try_from(chunk_size).unwrap()));
        assert_eq!(announced, name != "ffmpeg-8-play", "{name}");
        if name.starts_with("go2rtc") {
            assert_eq!(stats.chunks[1..3], [0, 0], "{name}");
        }
        // A session with media has some.
        let media = !name.ends_with("-play");
        assert_eq!(whole.media() > 0, media, "{name}: {} media", whole.media());
    }
}
