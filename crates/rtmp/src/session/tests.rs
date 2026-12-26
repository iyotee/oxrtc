use bytes::Bytes;
use oxrtc_flv::amf::{AmfValue, Limits, read_items, write_items};

use super::*;
use crate::command::PlayStart;
use crate::message::{AUDIO, COMMAND_AMF0, DATA_AMF0, VIDEO};

fn command(stream_id: u32, values: &[AmfValue]) -> Message {
    Message {
        chunk_stream_id: 3,
        timestamp: 0,
        type_id: COMMAND_AMF0,
        stream_id,
        payload: Bytes::from(write_items(values).unwrap()),
    }
}

fn media(type_id: u8, stream_id: u32, timestamp: u32) -> Message {
    Message { chunk_stream_id: 4, timestamp, type_id, stream_id, payload: Bytes::from_static(&[0x17, 1, 0, 0, 0, 9]) }
}

fn connect_object(app: &str) -> AmfValue {
    AmfValue::object([
        ("app", app.into()),
        ("flashVer", "FMLE/3.0".into()),
        ("tcUrl", format!("rtmp://h/{app}").as_str().into()),
    ])
}

fn connected(app: &str) -> ServerSession {
    let mut session = ServerSession::new(SessionConfig::default());
    session.on_message(command(0, &["connect".into(), 1.0.into(), connect_object(app)]));
    session
}

/// The AMF values of a sent message, when it is a command or data message.
fn values(action: &Action) -> Vec<AmfValue> {
    match action {
        Action::Send(m) if matches!(m.type_id, COMMAND_AMF0 | DATA_AMF0) => {
            read_items(&m.payload, &Limits::default()).unwrap()
        }
        _ => Vec::new(),
    }
}

fn names_of(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|action| {
            let v = values(action);
            let first = v.first()?.as_str()?.to_owned();
            // onStatus: its code.
            match v.get(3).and_then(|info| info.get("code")).and_then(AmfValue::as_str) {
                Some(code) if first == "onStatus" => Some(code.to_owned()),
                _ => Some(first),
            }
        })
        .collect()
}

fn events(actions: &[Action]) -> Vec<&Event> {
    actions.iter().filter_map(|a| if let Action::Event(e) = a { Some(e) } else { None }).collect()
}

fn create_stream(session: &mut ServerSession, transaction: f64) -> u32 {
    let actions = session.on_message(command(0, &["createStream".into(), transaction.into(), AmfValue::Null]));
    values(&actions[0])[3].as_f64().unwrap() as u32
}

#[test]
fn connect_is_answered_as_fms_does_and_in_its_order() {
    let mut session = ServerSession::new(SessionConfig::default());
    let actions = session.on_message(command(0, &["connect".into(), 1.0.into(), connect_object("live")]));
    let kinds: Vec<_> = actions
        .iter()
        .map(|a| match a {
            Action::Send(m) => format!("send {}", m.type_id),
            Action::SetChunkSize(size) => format!("chunk {size}"),
            Action::Event(Event::Connected(_)) => "connected".to_owned(),
            other => format!("{other:?}"),
        })
        .collect();
    // Window Ack Size (5), Set Peer Bandwidth (6), StreamBegin (4), chunk size, _result, event.
    assert_eq!(kinds, ["send 5", "send 6", "send 4", "chunk 4096", "send 20", "connected"]);
    let result = values(&actions[4]);
    assert_eq!(result[0].as_str(), Some("_result"));
    assert_eq!(result[1].as_f64(), Some(1.0));
    assert_eq!(result[3].get("code").and_then(AmfValue::as_str), Some("NetConnection.Connect.Success"));
    assert_eq!(session.connection().map(|c| c.app.as_str()), Some("live"));
    // A second connect is an error, not a second answer.
    let again = session.on_message(command(0, &["connect".into(), 2.0.into(), connect_object("live")]));
    assert_eq!(names_of(&again), ["_error"]);
}

#[test]
fn the_four_cc_list_is_answered_with_what_both_take_in_the_clients_order() {
    let config = SessionConfig { four_cc: vec!["hvc1".into(), "av01".into()], ..SessionConfig::default() };
    let mut session = ServerSession::new(config);
    let object = AmfValue::object([
        ("app", "live".into()),
        ("fourCcList", AmfValue::StrictArray(vec!["av01".into(), "vp09".into(), "hvc1".into()])),
    ]);
    let actions = session.on_message(command(0, &["connect".into(), 1.0.into(), object]));
    let list = values(&actions[4])[3].get("fourCcList").cloned().unwrap();
    assert_eq!(list, AmfValue::StrictArray(vec!["av01".into(), "hvc1".into()]));
    // A client with no list, or none in common, is sent none.
    let mut other = ServerSession::new(SessionConfig { four_cc: vec!["hvc1".into()], ..SessionConfig::default() });
    let object = AmfValue::object([("fourCcList", AmfValue::StrictArray(vec!["vp09".into()]))]);
    let actions = other.on_message(command(0, &["connect".into(), 1.0.into(), object]));
    assert!(values(&actions[4])[3].get("fourCcList").is_none());
}

#[test]
fn an_encoder_publishes_the_way_ffmpeg_does() {
    let mut session = connected("live");
    let null = AmfValue::Null;
    assert_eq!(
        names_of(
            &session.on_message(command(0, &["releaseStream".into(), 2.0.into(), null.clone(), "cam?pass=x".into()]))
        ),
        ["_result"]
    );
    let fc = session.on_message(command(0, &["FCPublish".into(), 3.0.into(), null.clone(), "cam?pass=x".into()]));
    assert_eq!(names_of(&fc), ["onFCPublish"]);
    assert_eq!(values(&fc[0])[3].get("description").and_then(AmfValue::as_str), Some("cam"), "the query is not echoed");
    let id = create_stream(&mut session, 4.0);
    assert_eq!(id, 1);
    // Media before the claim is answered is dropped and counted.
    assert!(session.on_message(media(VIDEO, id, 0)).is_empty());
    let publish = session
        .on_message(command(id, &["publish".into(), 5.0.into(), null.clone(), "cam?pass=x".into(), "live".into()]));
    let [Event::Publish { stream_id, target, kind }] = events(&publish)[..] else {
        panic!("{publish:?}");
    };
    assert_eq!((*stream_id, *kind), (1, PublishKind::Live));
    assert_eq!(target.candidates, ["live/cam", "live", "cam"]);
    assert_eq!(target.pass.as_deref(), Some("x"));
    assert!(session.on_message(media(VIDEO, id, 0)).is_empty(), "still pending");
    let started = session.publish_started(id);
    assert_eq!(names_of(&started), ["NetStream.Publish.Start"]);
    // Now media and metadata come through.
    let video = session.on_message(media(VIDEO, id, 40));
    assert!(matches!(&events(&video)[..], [Event::Media { kind: MediaKind::Video, timestamp: 40, .. }]));
    let audio = session.on_message(media(AUDIO, id, 41));
    assert!(matches!(&events(&audio)[..], [Event::Media { kind: MediaKind::Audio, .. }]));
    let meta = AmfValue::EcmaArray(vec![("width".into(), 640.0.into())]);
    let data = Message {
        type_id: DATA_AMF0,
        payload: Bytes::from(write_items(&["@setDataFrame".into(), "onMetaData".into(), meta.clone()]).unwrap()),
        ..media(DATA_AMF0, id, 0)
    };
    let actions = session.on_message(data);
    assert_eq!(events(&actions), [&Event::Metadata { stream_id: 1, name: "onMetaData".into(), values: vec![meta] }]);
    // The end, as FFmpeg does it: FCUnpublish, then deleteStream.
    let end = session.on_message(command(0, &["FCUnpublish".into(), 6.0.into(), null.clone(), "cam".into()]));
    assert_eq!(names_of(&end), ["onFCUnpublish", "NetStream.Unpublish.Success"]);
    assert_eq!(events(&end), [&Event::Stopped { stream_id: 1, role: Role::Publisher }]);
    let delete = session.on_message(command(0, &["deleteStream".into(), 7.0.into(), null, 1.0.into()]));
    assert!(delete.is_empty(), "already stopped: nothing more to say");
    assert!(session.on_message(media(VIDEO, id, 80)).is_empty(), "the stream is gone");
    assert_eq!(session.stats().media_dropped, 3);
    assert!(session.finish().is_empty());
}

#[test]
fn a_refused_publish_is_told_by_name_and_closes() {
    let cases = [
        (Refusal::BadName, "NetStream.Publish.BadName"),
        (Refusal::Busy, "NetStream.Publish.BadName"),
        (Refusal::Unauthorized, "NetStream.Publish.Rejected"),
        (Refusal::Limit, "NetStream.Publish.Failed"),
        (Refusal::Failed("no\nroom".into()), "NetStream.Publish.Failed"),
    ];
    for (why, code) in cases {
        let mut session = connected("live");
        let id = create_stream(&mut session, 2.0);
        session.on_message(command(id, &["publish".into(), 3.0.into(), AmfValue::Null, "cam".into(), "live".into()]));
        let actions = session.publish_refused(id, &why);
        assert_eq!(names_of(&actions), [code], "{why:?}");
        assert_eq!(actions.last(), Some(&Action::Close(CloseReason::Refused)));
        assert!(session.finish().is_empty(), "the claim is not held");
        // Answering twice does nothing.
        assert!(session.publish_refused(id, &why).is_empty());
        assert!(session.publish_started(id).is_empty());
    }
    let mut session = connected("live");
    let id = create_stream(&mut session, 2.0);
    session.on_message(command(id, &["publish".into(), 3.0.into(), AmfValue::Null, "cam".into()]));
    let actions = session.publish_refused(id, &Refusal::Failed("a\nb".repeat(300)));
    let text = values(&actions[0])[3].get("description").and_then(AmfValue::as_str).unwrap().to_owned();
    assert!(!text.contains('\n') && text.chars().count() <= 200);
}

#[test]
fn a_reader_plays_the_way_ffplay_does() {
    let mut session = connected("cam");
    let id = create_stream(&mut session, 2.0);
    let actions =
        session.on_message(command(id, &["getStreamLength".into(), 3.0.into(), AmfValue::Null, "cam".into()]));
    assert_eq!(values(&actions[0])[3].as_f64(), Some(0.0));
    let play = session.on_message(command(id, &["play".into(), 4.0.into(), AmfValue::Null, "?video=h264".into()]));
    let [Event::Play { stream_id, target, start, reset, .. }] = events(&play)[..] else {
        panic!("{play:?}");
    };
    // An empty key with an application: the application is the stream.
    assert_eq!(
        (*stream_id, target.candidates.as_slice(), *start, *reset),
        (1, ["cam".to_owned()].as_slice(), PlayStart::Any, true)
    );
    assert_eq!(target.query, "video=h264");
    let started = session.play_started(id);
    assert_eq!(started.len(), 6);
    assert!(matches!(&started[0], Action::Send(m) if m.type_id == 4), "StreamBegin first");
    assert_eq!(
        names_of(&started),
        [
            "NetStream.Play.Reset",
            "NetStream.Play.Start",
            "|RtmpSampleAccess",
            "NetStream.Data.Start",
            "NetStream.Play.PublishNotify"
        ]
    );
    // pause and receiveAudio act on a playing stream only.
    let pause = session.on_message(command(id, &["pause".into(), 0.0.into(), AmfValue::Null, true.into(), 0.0.into()]));
    assert_eq!(names_of(&pause), ["NetStream.Pause.Notify"]);
    assert_eq!(events(&pause), [&Event::Pause { stream_id: 1, paused: true }]);
    let audio = session.on_message(command(id, &["receiveAudio".into(), 0.0.into(), AmfValue::Null, false.into()]));
    assert_eq!(events(&audio), [&Event::ReceiveAudio { stream_id: 1, on: false }]);
    // Media a reader sends is not accepted.
    assert!(session.on_message(media(VIDEO, id, 0)).is_empty());
    // The stream ends under it.
    let ended = session.stream_ended(id);
    assert_eq!(names_of(&ended), ["NetStream.Play.UnpublishNotify"]);
    assert!(matches!(&ended[1], Action::Send(m) if m.type_id == 4));
    assert!(session.stream_ended(id).is_empty());
}

#[test]
fn play_without_reset_and_a_refused_play() {
    let mut session = connected("live");
    let id = create_stream(&mut session, 2.0);
    session.on_message(command(
        id,
        &["play".into(), 3.0.into(), AmfValue::Null, "cam".into(), (-2.0).into(), (-1.0).into(), false.into()],
    ));
    assert_eq!(
        names_of(&session.play_started(id)),
        ["NetStream.Play.Start", "|RtmpSampleAccess", "NetStream.Data.Start", "NetStream.Play.PublishNotify"]
    );
    for (why, code) in [
        (Refusal::NotFound, "NetStream.Play.StreamNotFound"),
        (Refusal::BadName, "NetStream.Play.StreamNotFound"),
        (Refusal::Unauthorized, "NetStream.Play.Failed"),
        (Refusal::Failed("x".into()), "NetStream.Play.Failed"),
    ] {
        let mut session = connected("live");
        let id = create_stream(&mut session, 2.0);
        session.on_message(command(id, &["play".into(), 3.0.into(), AmfValue::Null, "cam".into()]));
        let actions = session.play_refused(id, &why);
        assert_eq!(names_of(&actions), [code]);
        assert_eq!(actions.last(), Some(&Action::Close(CloseReason::Refused)));
    }
}

#[test]
fn the_order_of_the_commands_is_checked() {
    // publish or play before connect: the connection ends.
    for name in ["publish", "play"] {
        let mut session = ServerSession::new(SessionConfig::default());
        let actions = session.on_message(command(1, &[name.into(), 3.0.into(), AmfValue::Null, "cam".into()]));
        assert!(matches!(&actions[..], [Action::Close(CloseReason::Protocol(_))]), "{name}");
    }
    // Another command before connect is an error, and the connection goes on.
    let mut session = ServerSession::new(SessionConfig::default());
    assert_eq!(
        names_of(&session.on_message(command(0, &["createStream".into(), 2.0.into(), AmfValue::Null]))),
        ["_error"]
    );
    // No stream was created: publish and play name it.
    let mut session = connected("live");
    for name in ["publish", "play"] {
        let actions = session.on_message(command(1, &[name.into(), 3.0.into(), AmfValue::Null, "cam".into()]));
        assert_eq!(actions.len(), 2, "{name}");
        assert_eq!(actions[1], Action::Close(CloseReason::Refused));
    }
    // One publish or play per message stream.
    let mut session = connected("live");
    let id = create_stream(&mut session, 2.0);
    session.on_message(command(id, &["publish".into(), 3.0.into(), AmfValue::Null, "cam".into()]));
    let second = session.on_message(command(id, &["play".into(), 4.0.into(), AmfValue::Null, "cam".into()]));
    assert_eq!(names_of(&second), ["NetStream.Play.Failed"]);
    assert!(events(&second).is_empty());
    // An address with no name closes.
    let mut session = ServerSession::new(SessionConfig::default());
    session.on_message(command(0, &["connect".into(), 1.0.into(), AmfValue::object([])]));
    let id = create_stream(&mut session, 2.0);
    let actions = session.on_message(command(id, &["publish".into(), 3.0.into(), AmfValue::Null, "".into()]));
    assert_eq!(names_of(&actions), ["NetStream.Publish.BadName"]);
    assert_eq!(actions[1], Action::Close(CloseReason::Refused));
}

#[test]
fn message_streams_and_commands_are_bounded() {
    let mut session = connected("live");
    for n in 1..=4 {
        assert_eq!(create_stream(&mut session, f64::from(n) + 1.0), n);
    }
    let fifth = session.on_message(command(0, &["createStream".into(), 9.0.into(), AmfValue::Null]));
    assert_eq!(names_of(&fifth), ["_error"]);
    // Deleting one frees a place.
    session.on_message(command(0, &["deleteStream".into(), 10.0.into(), AmfValue::Null, 2.0.into()]));
    assert_eq!(create_stream(&mut session, 11.0), 5);

    // 64 commands before a publish or play, then the connection ends.
    let mut session = connected("live");
    let mut closed = false;
    for n in 0..70 {
        let actions = session
            .on_message(command(0, &["releaseStream".into(), f64::from(n + 2).into(), AmfValue::Null, "x".into()]));
        closed |= actions == [Action::Close(CloseReason::TooManyCommands)];
    }
    assert!(closed);
    // After the first publish or play the count no longer applies.
    let mut session = connected("live");
    let id = create_stream(&mut session, 2.0);
    session.on_message(command(id, &["publish".into(), 3.0.into(), AmfValue::Null, "cam".into()]));
    session.publish_started(id);
    for n in 0..200 {
        let actions =
            session.on_message(command(0, &["_checkbandwidth".into(), f64::from(n + 4).into(), AmfValue::Null]));
        assert_eq!(names_of(&actions), ["_result"]);
    }
}

#[test]
fn an_unknown_command_is_answered_and_named_once() {
    let mut session = connected("live");
    let first = session.on_message(command(0, &["frobnicate".into(), 2.0.into(), AmfValue::Null, "secret-key".into()]));
    assert_eq!(names_of(&first), ["_error"]);
    assert_eq!(events(&first), [&Event::UnknownCommand { name: "frobnicate".into() }]);
    let second = session.on_message(command(0, &["frobnicate".into(), 3.0.into(), AmfValue::Null]));
    assert!(events(&second).is_empty(), "named once");
    // A command with no transaction expects no answer.
    assert!(
        session
            .on_message(command(0, &["quiet".into(), 0.0.into(), AmfValue::Null]))
            .iter()
            .all(|a| !matches!(a, Action::Send(_)))
    );
    assert_eq!(session.stats().unknown_commands, 3);
    // Past the bound the connection ends.
    let mut closed = false;
    for n in 0..100 {
        let actions = session.on_message(command(0, &[format!("x{n}").as_str().into(), 1.0.into(), AmfValue::Null]));
        closed |= actions.contains(&Action::Close(CloseReason::TooManyCommands));
    }
    assert!(closed);
}

#[test]
fn unreadable_messages_and_other_types_never_stop_the_session() {
    let mut session = connected("live");
    let junk = Message { payload: Bytes::from_static(&[2, 0, 200, 1]), ..command(0, &[]) };
    assert!(session.on_message(junk).is_empty());
    let object = Message { type_id: 19, ..command(0, &[]) };
    assert!(session.on_message(object).is_empty());
    let odd = Message { type_id: 99, ..command(0, &[]) };
    assert!(session.on_message(odd).is_empty());
    let stats = session.stats();
    assert_eq!((stats.unreadable, stats.ignored), (1, 2));
    // Command messages as AMF3 work (Flash-style connect included).
    let mut amf3 = ServerSession::new(SessionConfig::default());
    let mut payload = vec![0];
    payload.extend(write_items(&["connect".into(), 1.0.into(), connect_object("live")]).unwrap());
    let message = Message { type_id: 17, payload: Bytes::from(payload), ..command(0, &[]) };
    let actions = amf3.on_message(message);
    assert!(events(&actions).iter().any(|e| matches!(e, Event::Connected(_))));
}

#[test]
fn an_aggregate_of_a_publisher_is_split_into_its_media() {
    let mut session = connected("live");
    let id = create_stream(&mut session, 2.0);
    session.on_message(command(id, &["publish".into(), 3.0.into(), AmfValue::Null, "cam".into()]));
    session.publish_started(id);
    let mut body = Vec::new();
    for (type_id, ts) in [(VIDEO, 100u32), (AUDIO, 120), (18, 130)] {
        let payload: &[u8] = if type_id == 18 { &[2, 0, 1, b'x'] } else { &[1, 2, 3] };
        body.push(type_id);
        body.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes()[1..]);
        body.extend_from_slice(&ts.to_be_bytes()[1..]);
        body.push(0);
        body.extend_from_slice(&[0, 0, 0]);
        body.extend_from_slice(payload);
        body.extend_from_slice(&u32::try_from(payload.len() + 11).unwrap().to_be_bytes());
    }
    let aggregate = Message { type_id: 22, timestamp: 5000, payload: Bytes::from(body), ..media(VIDEO, id, 0) };
    let actions = session.on_message(aggregate);
    let times: Vec<_> = events(&actions)
        .iter()
        .filter_map(|e| if let Event::Media { timestamp, kind, .. } = e { Some((*kind, *timestamp)) } else { None })
        .collect();
    assert_eq!(times, [(MediaKind::Video, 5000), (MediaKind::Audio, 5020)]);
    assert_eq!(session.stats().aggregates, 1);
}

#[test]
fn flow_control_is_answered() {
    let mut session = connected("live");
    // The peer's window: acknowledge each time it arrives.
    let window = Message { type_id: 5, payload: Bytes::from_static(&[0, 0, 0, 100]), ..command(0, &[]) };
    session.on_message(window);
    assert!(session.received(99).is_empty());
    let ack = session.received(1);
    assert!(matches!(&ack[..], [Action::Send(m)] if m.type_id == 3));
    // A ping is answered with the same value.
    let ping = Message { type_id: 4, payload: Bytes::from_static(&[0, 6, 0, 0, 0, 9]), ..command(0, &[]) };
    let answer = session.on_message(ping);
    assert!(
        matches!(&answer[..], [Action::Send(m)] if m.type_id == 4 && m.payload[..2] == [0, 7] && m.payload[2..] == [0, 0, 0, 9])
    );
}

#[test]
fn finish_releases_every_stream_in_use() {
    let mut session = connected("live");
    let a = create_stream(&mut session, 2.0);
    let b = create_stream(&mut session, 3.0);
    let c = create_stream(&mut session, 4.0);
    session.on_message(command(a, &["publish".into(), 5.0.into(), AmfValue::Null, "cam".into()]));
    session.publish_started(a);
    session.on_message(command(b, &["play".into(), 6.0.into(), AmfValue::Null, "cam".into()]));
    let _ = c;
    let events = session.finish();
    assert_eq!(
        events,
        [Event::Stopped { stream_id: a, role: Role::Publisher }, Event::Stopped { stream_id: b, role: Role::Reader }]
    );
    assert!(session.finish().is_empty());
}
