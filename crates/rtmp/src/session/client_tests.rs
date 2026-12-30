use bytes::Bytes;
use oxrtc_flv::amf::{AmfValue, Limits};

use super::*;
use crate::reply;
use crate::session::{Action, Event, ServerSession, SessionConfig};

fn config() -> ClientConfig {
    ClientConfig {
        app: "live".to_owned(),
        tc_url: "rtmp://cam/live".to_owned(),
        flash_ver: "FMLE/3.0".to_owned(),
        swf_url: None,
        page_url: None,
        stream: "cam?token=abc".to_owned(),
        four_cc: vec!["hvc1".to_owned()],
        buffer_ms: 3000,
    }
}

fn media(type_id: u8, payload: &'static [u8]) -> Message {
    Message { chunk_stream_id: 4, timestamp: 40, type_id, stream_id: 1, payload: Bytes::from_static(payload) }
}

fn say(session: &mut ClientSession, message: &Message) -> Vec<ClientAction> {
    let mut out = Vec::new();
    session.on_message(message, &mut out);
    out
}

fn events(actions: &[ClientAction]) -> Vec<&ClientEvent> {
    actions.iter().filter_map(|a| if let ClientAction::Event(e) = a { Some(e) } else { None }).collect()
}

fn sent(actions: &[ClientAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| if let ClientAction::Send(m) = a { Command::parse(m, &Limits::default()).ok() } else { None })
        .map(|c| c.name)
        .collect()
}

/// A session that has asked to play on message stream 1.
fn playing() -> ClientSession {
    let mut session = ClientSession::new(config());
    say(&mut session, &reply::connect_result(1.0, 0, None));
    say(&mut session, &reply::stream_created(2.0, 1));
    assert!(session.asked_to_play());
    session
}

#[test]
fn it_reaches_this_crates_own_server_and_is_told_to_play() {
    let mut client = ClientSession::new(config());
    let mut server = ServerSession::new(SessionConfig::default());
    let mut to_server = vec![client.connect()];
    let (mut seen, mut asked) = (Vec::new(), None);
    while let Some(message) = to_server.pop() {
        let mut to_client = Vec::new();
        for action in server.on_message(message) {
            match action {
                Action::Send(m) => to_client.push(m),
                Action::Event(Event::Play { stream_id, target, .. }) => {
                    asked = Some((stream_id, target));
                    for a in server.play_started(stream_id) {
                        if let Action::Send(m) = a {
                            to_client.push(m);
                        }
                    }
                }
                _ => {}
            }
        }
        for m in to_client {
            for action in say(&mut client, &m) {
                match action {
                    ClientAction::Send(m) => to_server.insert(0, m),
                    // The server's `|RtmpSampleAccess` is a data message too.
                    ClientAction::Event(ClientEvent::Media { tag: 18, .. }) => {}
                    ClientAction::Event(e) => seen.push(e),
                }
            }
        }
    }
    assert!(asked.is_some(), "the server never got a play");
    assert_eq!(seen, [ClientEvent::Connected, ClientEvent::Playing]);
}

#[test]
fn play_is_sent_once() {
    let mut session = ClientSession::new(config());
    say(&mut session, &reply::connect_result(1.0, 0, None));
    let first = say(&mut session, &reply::stream_created(2.0, 1));
    assert_eq!(sent(&first), ["play"]);
    assert!(say(&mut session, &reply::stream_created(2.0, 1)).is_empty());
    assert!(say(&mut session, &reply::connect_result(1.0, 0, None)).is_empty());
}

#[test]
fn a_rejected_connect_carries_the_description() {
    let mut session = ClientSession::new(config());
    let why = "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=needauth&user=a&salt=&challenge=&opaque=";
    let out = say(&mut session, &reply::error(1.0, "NetConnection.Connect.Rejected", why));
    assert_eq!(events(&out), [&ClientEvent::Rejected(why.to_owned())]);
    assert!(say(&mut session, &media(VIDEO, b"\x17\x01")).is_empty(), "nothing after a refusal");
}

#[test]
fn a_stream_the_server_lacks_is_refused_and_an_unpublish_ends() {
    let mut session = playing();
    let out = say(&mut session, &reply::status(1, reply::Level::Error, "NetStream.Play.StreamNotFound", "no"));
    assert_eq!(events(&out), [&ClientEvent::Refused("NetStream.Play.StreamNotFound: no".to_owned())]);
    let mut session = playing();
    let out = say(&mut session, &reply::status(1, reply::Level::Status, "NetStream.Play.UnpublishNotify", ""));
    assert_eq!(events(&out), [&ClientEvent::Ended]);
    let mut session = playing();
    let eof = Control::UserControl(UserControl::StreamEof(1)).message();
    assert_eq!(events(&say(&mut session, &eof)), [&ClientEvent::Ended]);
    let mut session = playing();
    let other = Control::UserControl(UserControl::StreamEof(7)).message();
    assert!(say(&mut session, &other).is_empty());
}

#[test]
fn a_ping_is_answered_and_a_window_is_acknowledged() {
    let mut session = playing();
    let out = say(&mut session, &Control::UserControl(UserControl::PingRequest(9)).message());
    let pong = Control::UserControl(UserControl::PingResponse(9)).message();
    assert_eq!(out, [ClientAction::Send(pong)]);
    say(&mut session, &Control::WindowAckSize(100).message());
    assert_eq!(session.received(99), None);
    assert_eq!(session.received(1), Some(Control::Acknowledgement(100).message()));
}

#[test]
fn media_is_handed_on_and_the_writing_verb_is_taken_off() {
    let mut session = playing();
    let out = say(&mut session, &media(AUDIO, b"\xaf\x01x"));
    let expected = ClientEvent::Media { tag: 8, timestamp: 40, payload: Bytes::from_static(b"\xaf\x01x") };
    assert_eq!(events(&out), [&expected]);
    let meta = write_items(&["@setDataFrame".into(), "onMetaData".into(), AmfValue::Null]).unwrap();
    let message = Message { type_id: DATA_AMF0, payload: Bytes::from(meta), ..media(AUDIO, b"") };
    let out = say(&mut session, &message);
    let bare = write_items(&["onMetaData".into(), AmfValue::Null]).unwrap();
    assert_eq!(events(&out), [&ClientEvent::Media { tag: 18, timestamp: 40, payload: Bytes::from(bare) }]);
}

#[test]
fn a_stream_id_that_is_not_one_fails() {
    for id in [0.0, -1.0, f64::NAN, 1e20] {
        let mut session = ClientSession::new(config());
        say(&mut session, &reply::connect_result(1.0, 0, None));
        let values = ["_result".into(), 2.0.into(), AmfValue::Null, id.into()];
        let out = say(&mut session, &super::command(3, 0, &values));
        assert!(matches!(events(&out).as_slice(), [ClientEvent::Failed(_)]), "{id}: {out:?}");
        assert!(!session.asked_to_play());
    }
}

#[test]
fn neither_the_key_nor_an_answer_reaches_a_debug_line() {
    let text = format!("{:?}", ClientSession::new(config()));
    assert!(!text.contains("abc") && !text.contains("cam?"), "{text}");
}

#[test]
fn a_server_that_says_only_its_chunk_size_is_asked_again_without_the_codec_list() {
    let mut session = ClientSession::new(config());
    assert!(!session.connect_unread(), "nothing heard yet");
    say(&mut session, &Control::SetChunkSize(4096).message());
    assert!(session.connect_unread());
    let again = session.connect_without_codecs();
    assert!(!again.payload.windows(10).any(|w| w == b"fourCcList"), "{again:?}");
    assert!(!session.connect_unread(), "asked once");
    // Any other server says something else first, or with it.
    for first in [Control::WindowAckSize(5).message(), reply::connect_result(1.0, 0, None)] {
        let mut session = ClientSession::new(config());
        say(&mut session, &first);
        say(&mut session, &Control::SetChunkSize(4096).message());
        assert!(!session.connect_unread());
    }
    let mut session = ClientSession::new(config());
    say(&mut session, &Control::SetChunkSize(4096).message());
    say(&mut session, &reply::connect_result(1.0, 0, None));
    assert!(!session.connect_unread());
}
