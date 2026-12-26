use bytes::Bytes;
use oxrtc_flv::amf::write_items;

use super::*;

fn message(type_id: u8, values: &[AmfValue]) -> Message {
    let mut payload = write_items(values).unwrap();
    if type_id == COMMAND_AMF3 || type_id == DATA_AMF3 {
        payload.insert(0, 0);
    }
    Message { chunk_stream_id: 3, timestamp: 0, type_id, stream_id: 0, payload: Bytes::from(payload) }
}

fn request(values: &[AmfValue]) -> Request {
    let command = Command::parse(&message(COMMAND_AMF0, values), &Limits::default()).unwrap();
    Request::from_command(&command)
}

fn object(pairs: &[(&str, AmfValue)]) -> AmfValue {
    AmfValue::object(pairs.iter().cloned())
}

#[test]
fn connect_reads_what_ffmpeg_sends_and_bounds_it() {
    let long = "a".repeat(10_000);
    let connect = object(&[
        ("app", "live".into()),
        ("flashVer", "FMLE/3.0 (compatible; Lavf61.7.100)".into()),
        ("tcUrl", AmfValue::String(long.clone())),
        ("objectEncoding", 3.0.into()),
        (
            "fourCcList",
            AmfValue::StrictArray(vec!["hvc1".into(), "av01".into(), "far-too-long-for-a-code".into(), 4.0.into()]),
        ),
        ("capsEx", 1.0.into()),
    ]);
    let Request::Connect(info) = request(&["connect".into(), 1.0.into(), connect]) else {
        panic!("not a connect");
    };
    assert_eq!((info.app.as_str(), info.object_encoding, info.caps_ex), ("live", 3, Some(1)));
    assert_eq!(info.flash_ver, "FMLE/3.0 (compatible; Lavf61.7.100)");
    assert_eq!(info.tc_url.len(), MAX_FIELD);
    assert_eq!(info.four_cc_list, Some(vec!["hvc1".to_owned(), "av01".to_owned()]));
    // No object, a wrong one, or an encoding that is neither 0 nor 3.
    assert_eq!(request(&["connect".into(), 1.0.into()]), Request::Connect(ConnectInfo::default()));
    let Request::Connect(info) = request(&["connect".into(), 1.0.into(), object(&[("objectEncoding", 7.0.into())])])
    else {
        panic!()
    };
    assert_eq!((info.object_encoding, info.four_cc_list), (0, None));
}

#[test]
fn publish_and_play_read_their_arguments_with_the_defaults_of_the_references() {
    assert_eq!(
        request(&["publish".into(), 5.0.into(), AmfValue::Null, "cam?user=a".into(), "live".into()]),
        Request::Publish { key: "cam?user=a".into(), kind: PublishKind::Live }
    );
    assert_eq!(
        request(&["publish".into(), 5.0.into(), AmfValue::Null, "cam".into(), "append".into()]),
        Request::Publish { key: "cam".into(), kind: PublishKind::Append }
    );
    assert_eq!(
        request(&["publish".into(), 0.0.into(), AmfValue::Null]),
        Request::Publish { key: String::new(), kind: PublishKind::Live },
        "a publish with no name has an empty key"
    );
    assert_eq!(
        request(&["play".into(), 3.0.into(), AmfValue::Null, "cam".into()]),
        Request::Play { key: "cam".into(), start: PlayStart::Any, duration: -1.0, reset: true }
    );
    assert_eq!(
        request(&["play".into(), 3.0.into(), AmfValue::Null, "cam".into(), (-1.0).into(), 10.0.into(), false.into()]),
        Request::Play { key: "cam".into(), start: PlayStart::LiveOnly, duration: 10.0, reset: false }
    );
    assert_eq!(
        request(&["play".into(), 3.0.into(), AmfValue::Null, "cam".into(), f64::NAN.into()]),
        Request::Play { key: "cam".into(), start: PlayStart::Any, duration: -1.0, reset: true }
    );
}

#[test]
fn where_a_play_starts_is_read_in_seconds_and_in_ffmpegs_milliseconds() {
    let start = |n: f64| {
        let Request::Play { start, .. } = request(&["play".into(), 3.0.into(), AmfValue::Null, "cam".into(), n.into()])
        else {
            panic!()
        };
        start
    };
    // FFmpeg's `rtmp_live` is written times 1000: -2000 any, -1000 live.
    assert_eq!([start(-2.0), start(-2000.0), start(-5.0)], [PlayStart::Any; 3]);
    assert_eq!([start(-1.0), start(-1000.0)], [PlayStart::LiveOnly; 2]);
    assert_eq!([start(0.0), start(12.5)], [PlayStart::Recorded(0.0), PlayStart::Recorded(12.5)]);
}

#[test]
fn the_other_commands_are_named() {
    let null = AmfValue::Null;
    assert_eq!(
        request(&["releaseStream".into(), 2.0.into(), null.clone(), "cam".into()]),
        Request::ReleaseStream("cam".into())
    );
    assert_eq!(
        request(&["FCPublish".into(), 3.0.into(), null.clone(), "cam".into()]),
        Request::FcPublish("cam".into())
    );
    assert_eq!(
        request(&["FCUnpublish".into(), 6.0.into(), null.clone(), "cam".into()]),
        Request::FcUnpublish("cam".into())
    );
    assert_eq!(request(&["createStream".into(), 4.0.into(), null.clone()]), Request::CreateStream);
    assert_eq!(request(&["deleteStream".into(), 7.0.into(), null.clone(), 1.0.into()]), Request::DeleteStream(1));
    assert_eq!(request(&["deleteStream".into(), 7.0.into(), null.clone(), (-1.0).into()]), Request::DeleteStream(0));
    assert_eq!(request(&["closeStream".into(), 0.0.into(), null.clone()]), Request::CloseStream);
    assert_eq!(request(&["pause".into(), 0.0.into(), null.clone(), true.into(), 0.0.into()]), Request::Pause(true));
    assert_eq!(request(&["receiveAudio".into(), 0.0.into(), null.clone(), false.into()]), Request::ReceiveAudio(false));
    assert_eq!(request(&["receiveVideo".into(), 0.0.into(), null.clone()]), Request::ReceiveVideo(true));
    assert_eq!(request(&["getStreamLength".into(), 5.0.into(), null.clone(), "cam".into()]), Request::GetStreamLength);
    assert_eq!(request(&["_checkbandwidth".into(), 5.0.into(), null.clone()]), Request::CheckBandwidth);
    assert_eq!(request(&["checkBandwidth".into(), 5.0.into(), null.clone()]), Request::CheckBandwidth);
    assert_eq!(request(&["play2".into(), 0.0.into(), null.clone(), object(&[])]), Request::Play2);
    assert_eq!(request(&["seek".into(), 0.0.into(), null.clone(), 5.0.into()]), Request::Seek);
    for answer in ["_result", "_error", "onStatus", "onBWDone"] {
        assert_eq!(request(&[answer.into(), 1.0.into(), null.clone()]), Request::Reply, "{answer}");
    }
}

#[test]
fn an_unknown_command_keeps_a_short_clean_name() {
    let name = format!("do\nit{}", "x".repeat(200));
    let Request::Other(kept) = request(&[AmfValue::String(name), 1.0.into(), AmfValue::Null]) else { panic!() };
    assert_eq!(kept.chars().count(), MAX_NAME);
    assert!(!kept.contains('\n'));
}

#[test]
fn amf3_commands_are_read_like_amf0_ones() {
    let values: Vec<AmfValue> = vec!["createStream".into(), 2.0.into(), AmfValue::Null];
    let command = Command::parse(&message(COMMAND_AMF3, &values), &Limits::default()).unwrap();
    assert_eq!(Request::from_command(&command), Request::CreateStream);
    assert_eq!(command.transaction, 2.0);
}

#[test]
fn what_is_not_a_command_is_an_error_never_a_panic() {
    let limits = Limits::default();
    let nameless = message(COMMAND_AMF0, &[1.0.into(), "x".into()]);
    assert_eq!(Command::parse(&nameless, &limits), Err(CommandError::NoName));
    assert_eq!(Command::parse(&message(COMMAND_AMF0, &[]), &limits), Err(CommandError::NoName));
    let junk = Message { payload: Bytes::from_static(&[2, 0, 200, b'x']), ..message(COMMAND_AMF0, &[]) };
    assert!(matches!(Command::parse(&junk, &limits), Err(CommandError::Amf(_))));
    let audio = Message { type_id: 8, ..message(COMMAND_AMF0, &["x".into()]) };
    assert_eq!(Command::parse(&audio, &limits), Err(CommandError::NoName));
    // A transaction that is not finite reads as none.
    let odd = Command::from_values(vec!["x".into(), f64::INFINITY.into()]).unwrap();
    assert_eq!(odd.transaction, 0.0);
}
