//! The fuzz targets' harnesses on stable, under proptest, and their committed
//! seeds.

use std::path::PathBuf;

use bytes::Bytes;
use proptest::prelude::*;

use crate::challenge::fuzzing::rejection_invariants;
use crate::chunk::ChunkWriter;
use crate::fuzzing::{chunk_bytes, client_bytes, commands_bytes, handshake_bytes};
use crate::reply;
use crate::handshake::{ClientHandshake, Scheme};
use crate::message::{AUDIO, COMMAND_AMF0, Control, LimitType, Message, UserControl, VIDEO};
use crate::url::fuzzing::url_invariants;

/// Cases per property: 1000 in `cargo test`, more with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn handshake_random_bytes(data in prop::collection::vec(any::<u8>(), 0..200)) {
        prop_assert_eq!(handshake_bytes(&data), Ok(()));
    }

    /// A version byte, two packets and what follows them, whole or cut short.
    #[test]
    fn handshake_of_whole_handshakes(
        choice in any::<u8>(),
        version in prop::sample::select(vec![3u8, 3, 3, 3, 6, 0x47]),
        packets in prop::collection::vec(any::<u8>(), 3072..3200),
        cut in prop::option::of(0usize..3200),
    ) {
        let mut data = vec![choice, version];
        data.extend_from_slice(&packets);
        if let Some(cut) = cut {
            data.truncate(cut);
        }
        prop_assert_eq!(handshake_bytes(&data), Ok(()));
    }

    #[test]
    fn chunks_of_any_bytes(data in prop::collection::vec(any::<u8>(), 0..3000)) {
        let data = [&[0u8][..], &data].concat();
        prop_assert_eq!(chunk_bytes(&data), Ok(()));
    }

    /// A real chunk stream with bytes changed and its end cut off.
    #[test]
    fn chunks_of_a_damaged_stream(
        bounds in any::<[u8; 2]>(),
        flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut wire = session();
        for (at, value) in flips {
            let i = at.index(wire.len());
            wire[i] = value;
        }
        wire.truncate(cut.index(wire.len() + 1));
        let data = [&[0u8][..], &bounds, &wire].concat();
        prop_assert_eq!(chunk_bytes(&data), Ok(()));
    }

    #[test]
    fn commands_of_any_bytes(data in prop::collection::vec(any::<u8>(), 0..1500)) {
        prop_assert_eq!(commands_bytes(&data), Ok(()));
    }

    /// Records the way a client writes a session: commands of the handlers'
    /// names with small arguments, media after them.
    #[test]
    fn commands_of_plausible_scripts(
        first in any::<u8>(),
        records in prop::collection::vec(
            (0u8..9, 0u8..6, prop::collection::vec(any::<u8>(), 0..12), any::<u8>()),
            1..80,
        ),
    ) {
        let mut data = vec![first];
        for (kind, stream, body, choice) in records {
            data.extend_from_slice(&[kind, stream, body.len() as u8, choice]);
            data.extend_from_slice(&body);
        }
        prop_assert_eq!(commands_bytes(&data), Ok(()));
    }

    #[test]
    fn chunks_written_are_read_back(data in prop::collection::vec(any::<u8>(), 0..400)) {
        let data = [&[1u8][..], &data].concat();
        prop_assert_eq!(chunk_bytes(&data), Ok(()));
    }

    #[test]
    fn url_random_text(text in ".{0,300}") {
        prop_assert_eq!(url_invariants(&text), Ok(()));
    }

    /// A URL shaped close to a real one: scheme, optional user information, a
    /// host, an optional port, an application and key with a query, and the
    /// client's own fragments (`#app=`, `#key=`, the TLS options).
    #[test]
    fn url_of_plausible_urls(
        scheme in prop::sample::select(vec!["rtmp", "rtmps", "rtmpx"]),
        userinfo in prop::option::of("[A-Za-z0-9]{1,8}:[A-Za-z0-9]{1,8}"),
        host in prop::sample::select(vec!["cam.example", "192.0.2.10", "[2001:db8::1]"]),
        port in prop::option::of(1u16..65535),
        app in "[A-Za-z0-9_-]{1,8}",
        key in "[A-Za-z0-9:_-]{0,16}",
        query in prop::option::of("[A-Za-z0-9&=_-]{0,20}"),
        fragments in prop::collection::vec(
            prop_oneof![
                "[A-Za-z0-9_-]{1,8}".prop_map(|v| format!("#app={v}")),
                "[A-Za-z0-9:_-]{0,16}".prop_map(|v| format!("#key={v}")),
                Just("#verify".to_owned()),
                Just("#insecure".to_owned()),
                "[0-9a-fA-F]{64}".prop_map(|v| format!("#fingerprint=sha256:{v}")),
            ],
            0..4,
        ),
    ) {
        let auth = userinfo.map(|u| format!("{u}@")).unwrap_or_default();
        let port = port.map(|p| format!(":{p}")).unwrap_or_default();
        let query = query.map(|q| format!("?{q}")).unwrap_or_default();
        let text = format!("{scheme}://{auth}{host}{port}/{app}/{key}{query}{}", fragments.concat());
        prop_assert_eq!(url_invariants(&text), Ok(()));
    }

    #[test]
    fn client_random_bytes(data in proptest::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(client_bytes(&data), Ok(()));
    }

    /// A server's answers in any order and any number, as the chunk stream.
    #[test]
    fn client_answers_in_any_order(
        step in any::<u8>(),
        said in proptest::collection::vec(0usize..8, 0..24),
    ) {
        let mut data = vec![step];
        let mut writer = ChunkWriter::default();
        for which in said {
            writer.write(&answers()[which], &mut data).unwrap();
        }
        prop_assert_eq!(client_bytes(&data), Ok(()));
    }

    #[test]
    fn rejection_random_text(text in ".{0,400}") {
        prop_assert_eq!(rejection_invariants(&text), Ok(()));
    }

    /// A description shaped like a server's: the scheme's token, the query with
    /// the fields at any length and any content a server could put there.
    #[test]
    fn rejection_of_plausible_descriptions(
        authmod in prop::sample::select(vec!["adobe", "llnw", "basic"]),
        code in prop::option::of("code=[0-9]{3} need auth; "),
        reason in prop::sample::select(vec!["needauth", "authfailed", "nosuchuser", "other", ""]),
        user in "[A-Za-z0-9@._-]{0,12}",
        salt in "[A-Za-z0-9+/=]{0,300}",
        challenge in "[A-Za-z0-9+/=]{0,40}",
        opaque in "[A-Za-z0-9+/=]{0,40}",
        nonce in "[A-Za-z0-9]{0,40}",
    ) {
        let code = code.unwrap_or_default();
        let text = format!(
            "[ AccessManager.Reject ] : [ {code}authmod={authmod} ] : ?reason={reason}&user={user}&salt={salt}&challenge={challenge}&opaque={opaque}&nonce={nonce}"
        );
        prop_assert_eq!(rejection_invariants(&text), Ok(()));
    }
}

/// A short session as a publisher writes it: controls, a command, media.
fn session() -> Vec<u8> {
    let mut writer = ChunkWriter::default();
    let mut wire = Vec::new();
    let message = |id, timestamp, type_id, stream_id, payload: &[u8]| Message {
        chunk_stream_id: id,
        timestamp,
        type_id,
        stream_id,
        payload: Bytes::copy_from_slice(payload),
    };
    writer.write(&Control::WindowAckSize(2_500_000).message(), &mut wire).unwrap();
    writer.write(&message(3, 0, COMMAND_AMF0, 0, &[2; 200]), &mut wire).unwrap();
    writer.set_chunk_size(64, &mut wire).unwrap();
    for n in 0..4 {
        writer.write(&message(6, n * 40, VIDEO, 1, &[9; 150]), &mut wire).unwrap();
        writer.write(&message(4, n * 23, AUDIO, 1, &[8; 21]), &mut wire).unwrap();
    }
    writer.write(&message(320, 0x0100_0000, VIDEO, 1, &[7; 100]), &mut wire).unwrap();
    writer.write(&Control::Abort(6).message(), &mut wire).unwrap();
    let ping = Control::UserControl(UserControl::PingRequest(1));
    writer.write(&ping.message(), &mut wire).unwrap();
    let bandwidth = Control::SetPeerBandwidth { size: 1, limit: LimitType::Dynamic };
    writer.write(&bandwidth.message(), &mut wire).unwrap();
    wire
}

/// What a server says to a player, one of each kind.
fn answers() -> [Message; 8] {
    [
        Control::SetChunkSize(4096).message(),
        reply::connect_result(1.0, 0, None),
        reply::error(1.0, "NetConnection.Connect.Rejected", "code=403 need auth; authmod=adobe"),
        reply::stream_created(2.0, 1),
        reply::status(1, reply::Level::Status, "NetStream.Play.Start", ""),
        reply::status(1, reply::Level::Error, "NetStream.Play.StreamNotFound", "no"),
        reply::status(1, reply::Level::Status, "NetStream.Play.UnpublishNotify", ""),
        Control::UserControl(UserControl::PingRequest(7)).message(),
    ]
}

/// The order a server that serves a stream says them in, as a seed.
fn player_session(order: &[usize]) -> Vec<u8> {
    let mut data = vec![64];
    let mut writer = ChunkWriter::default();
    for &which in order {
        writer.write(&answers()[which], &mut data).unwrap();
    }
    data
}

fn seed_dir(target: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds").join(target)
}

fn written_seeds() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let mut plain = vec![0u8];
    ClientHandshake::plain(0, &mut plain).unwrap();
    plain.extend_from_slice(&[0; 1536]);
    let mut digest = vec![1u8];
    ClientHandshake::digest(0, Scheme::DigestFirst, &mut digest).unwrap();
    digest.extend_from_slice(&[0; 1536]);
    let mut server = vec![8u8, 3];
    server.extend_from_slice(&[0; 3072]);
    let reading = [&[0u8, 255, 255][..], &session()].concat();
    let script: Vec<u8> = (0..120u32).map(|i| (i * 37 % 251) as u8).collect();
    let writing = [&[1u8, 16][..], &script].concat();
    // A session: connect, createStream, publish (every answer "started"),
    // then media, metadata and an aggregate on message stream 1.
    let mut commands = vec![14u8];
    let record = |out: &mut Vec<u8>, kind: u8, stream: u8, choice: u8, body: &[u8]| {
        out.extend_from_slice(&[kind, stream, body.len() as u8, choice]);
        out.extend_from_slice(body);
    };
    record(&mut commands, 0, 0, 0, &[0, 1, 5, 0]);
    record(&mut commands, 0, 0, 0, &[4, 2, 0, 0]);
    record(&mut commands, 0, 1, 0, &[5, 3, 0, 3, 0, 4, 0]);
    for n in 0..20u8 {
        record(&mut commands, 5, 1, n % 5, &[0x17, 1, 0, 0, 0, n]);
    }
    record(&mut commands, 0, 0, 0, &[7, 9, 0, 1]);
    vec![
        ("rtmp_client_replies", "played", player_session(&[0, 1, 3, 4, 7, 6])),
        ("rtmp_client_replies", "rejected", player_session(&[2])),
        ("rtmp_client_replies", "missing", player_session(&[1, 3, 5])),
        ("rtmp_commands", "session", commands),
        ("rtmp_handshake", "plain", plain),
        ("rtmp_handshake", "digest", digest),
        ("rtmp_handshake", "server", server),
        ("rtmp_handshake", "rtmpe", vec![0, 6]),
        ("rtmp_chunks", "session", reading),
        ("rtmp_chunks", "script", writing),
    ]
}

/// The real services' addresses (CLI2's corpus, `url_tests.rs`) as `rtmp_url`
/// seeds, plus the adversarial shapes that drove its parser's edge cases.
fn url_seeds() -> Vec<(&'static str, &'static str)> {
    vec![
        ("reolink", "rtmp://192.0.2.1/bcs/channel0_main.bcs?channel=0&stream=0&user=admin&password=x"),
        ("telegram", "rtmps://dc.rtmp.t.me/s/1234567:AbCdEfGhIjKlMnOp"),
        ("youtube", "rtmps://a.rtmp.youtube.com/live2/xxxx-xxxx-xxxx-xxxx"),
        ("twitch", "rtmps://live.twitch.tv/app/live_123456789_abcDEF"),
        ("facebook", "rtmps://live-api-s.facebook.com/rtmp/FB-key-123?s_bl=1&s_psm=1"),
        ("ipv6", "rtmps://[2001:db8::1]:1936/live/cam1#fingerprint=sha256:ab#verify"),
        ("adversarial", "rtmp://:@host#\u{0}\u{7f}"),
    ]
}

/// The descriptions the stand-in server of CLI2 sent to FFmpeg 8.0.1, as
/// `rtmp_reject` seeds (`challenge_tests.rs` holds what FFmpeg answered).
fn reject_seeds() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "adobe-empty",
            "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=needauth&user=&salt=&challenge=&opaque=",
        ),
        (
            "adobe-full",
            "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=needauth&user=alice&salt=c2FsdHNhbHQ=&challenge=Y2hhbGxlbmdl&opaque=b3BhcXVl",
        ),
        ("adobe-failed", "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=authfailed&user=alice"),
        (
            "llnw-nonce",
            "[ AccessManager.Reject ] : [ code=403 need auth; authmod=llnw ] : ?reason=needauth&user=alice&nonce=nonce123456",
        ),
        ("oddities", "[ authmod=adobe ] : ?reason=needauth&user=a&b&&=&salt=="),
    ]
}
#[test]
fn the_committed_seeds_pass() {
    for (target, harness) in [
        ("rtmp_handshake", handshake_bytes as fn(&[u8]) -> Result<(), String>),
        ("rtmp_chunks", chunk_bytes),
        ("rtmp_commands", commands_bytes),
        ("rtmp_client_replies", client_bytes),
    ] {
        let dir = seed_dir(target);
        let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert!(!found.is_empty(), "no seed in {}", dir.display());
        for seed in found {
            assert_eq!(harness(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
        }
    }
    let dir = seed_dir("rtmp_url");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        let bytes = std::fs::read(&seed).unwrap();
        let Ok(text) = std::str::from_utf8(&bytes) else { continue };
        assert_eq!(url_invariants(text), Ok(()), "{}", seed.display());
    }
    let dir = seed_dir("rtmp_reject");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        let bytes = std::fs::read(&seed).unwrap();
        let Ok(text) = std::str::from_utf8(&bytes) else { continue };
        assert_eq!(rejection_invariants(text), Ok(()), "{}", seed.display());
    }
}

/// Writes the seeds made here again (`cargo test -p oxrtc-rtmp --
/// --ignored write_seeds`); the captured ones are `tests/fixtures`'.
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_seeds() {
    for (target, name, data) in written_seeds() {
        let dir = seed_dir(target);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), data).unwrap();
    }
    let dir = seed_dir("rtmp_url");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in url_seeds() {
        std::fs::write(dir.join(name), text.as_bytes()).unwrap();
    }
    let dir = seed_dir("rtmp_reject");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in reject_seeds() {
        std::fs::write(dir.join(name), text.as_bytes()).unwrap();
    }
}
