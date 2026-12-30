//! Notifications in the shapes real cameras send them (the topics Home
//! Assistant's `onvif_parsers` 2.5.0 handles), decoded into typed events
//! (F18 OVA5). The documents are written for this test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::body_of;
use oxrtc_onvif::events::{GetEventProperties, PullMessages};
use oxrtc_onvif::notification::PropertyOperation;
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::topics::{EventKind, decode, kind_of};

/// A `PullMessagesResponse` whose namespaces are all declared on the envelope,
/// as cameras write it, around `messages`.
fn pulled(messages: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope"
 xmlns:wsnt="http://docs.oasis-open.org/wsn/b-2" xmlns:tt="http://www.onvif.org/ver10/schema"
 xmlns:tev="http://www.onvif.org/ver10/events/wsdl" xmlns:topics="http://www.onvif.org/ver10/topics">
 <env:Body><tev:PullMessagesResponse><tev:CurrentTime>2026-12-01T10:00:00Z</tev:CurrentTime>
 <tev:TerminationTime>2026-12-01T10:10:00+00:00</tev:TerminationTime>{messages}
 </tev:PullMessagesResponse></env:Body></env:Envelope>"#
    )
}

fn message(topic: &str, source: (&str, &str), data: (&str, &str), operation: &str) -> String {
    format!(
        r#"<wsnt:NotificationMessage><wsnt:Topic Dialect="x">{topic}</wsnt:Topic><wsnt:Message>
 <tt:Message UtcTime="2026-12-01T10:00:01.250Z" PropertyOperation="{operation}">
 <tt:Source><tt:SimpleItem Name="{}" Value="{}"/></tt:Source>
 <tt:Data><tt:SimpleItem Name="{}" Value="{}"/></tt:Data></tt:Message></wsnt:Message></wsnt:NotificationMessage>"#,
        source.0, source.1, data.0, data.1
    )
}

#[test]
fn a_camera_that_declares_the_topic_namespace_on_the_envelope_under_its_own_prefix_is_read() {
    let body = body_of(&pulled(&message(
        "topics:RuleEngine/CellMotionDetector/Motion/.",
        ("VideoSourceConfigurationToken", "000"),
        ("IsMotion", "true"),
        "Changed",
    )));
    let answer = PullMessages::parse_response(&body).unwrap();
    assert_eq!(answer.current_time.unwrap() + 600, answer.termination_time.unwrap());
    let event = decode(&answer.messages[0]);
    assert_eq!(event.topic, "tns1:RuleEngine/CellMotionDetector/Motion");
    assert_eq!((event.kind, event.state, event.name.as_str()), (EventKind::Motion, Some(true), "IsMotion"));
    assert_eq!((event.source.as_deref(), event.operation), (Some("000"), Some(PropertyOperation::Changed)));
}

#[test]
fn the_standard_and_vendor_topics_are_told_apart() {
    let cases = [
        ("tns1:VideoSource/MotionAlarm", ("Source", "vs"), ("State", "1"), EventKind::Motion, Some(true)),
        (
            "tns1:Device/Trigger/DigitalInput",
            ("InputToken", "in"),
            ("LogicalState", "false"),
            EventKind::DigitalInput,
            Some(false),
        ),
        ("tns1:Device/Trigger/Relay", ("RelayToken", "r"), ("LogicalState", "inactive"), EventKind::Relay, Some(false)),
        (
            "tns1:RuleEngine/TamperDetector/Tamper",
            ("Source", "vs"),
            ("IsTamper", "true"),
            EventKind::Tamper,
            Some(true),
        ),
        (
            "tns1:VideoSource/GlobalSceneChange/ImagingService",
            ("Source", "vs"),
            ("State", "true"),
            EventKind::SceneChange,
            Some(true),
        ),
        (
            "tns1:RuleEngine/MyRuleDetector/PeopleDetect",
            ("Source", "000"),
            ("State", "true"),
            EventKind::Person,
            Some(true),
        ),
        (
            "tns1:RuleEngine/MyRuleDetector/VehicleDetect",
            ("Source", "000"),
            ("State", "false"),
            EventKind::Vehicle,
            Some(false),
        ),
        ("tns1:RuleEngine/ObjectDetection/Object", ("Source", "vs"), ("ClassType", "Human"), EventKind::Object, None),
        ("tns1:RuleEngine/Vendor/Unheard", ("Source", "vs"), ("State", "true"), EventKind::Other, Some(true)),
        ("tnsaxis:CameraApplicationPlatform/VMD", ("Source", "vs"), ("active", "1"), EventKind::Other, Some(true)),
    ];
    let messages: String = cases.iter().map(|c| message(c.0, c.1, c.2, "Initialized")).collect();
    let answer = PullMessages::parse_response(&body_of(&pulled(&messages))).unwrap();
    assert_eq!(answer.messages.len(), cases.len());
    for (read, case) in answer.messages.iter().zip(cases) {
        let event = decode(read);
        assert_eq!((event.topic.as_str(), event.kind, event.state), (case.0, case.3, case.4));
        assert_eq!(event.source.as_deref(), Some(case.1.1), "{}", case.0);
        assert_eq!((event.name.as_str(), event.value.as_str()), case.2);
    }
    assert_eq!(kind_of("RuleEngine/CellMotionDetector/Motion"), EventKind::Other, "no namespace, no meaning");
}

#[test]
fn a_topic_set_in_a_cameras_spelling_is_read() {
    let body = body_of(
        r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:t="http://docs.oasis-open.org/wsn/t-1"
 xmlns:tns1="http://www.onvif.org/ver10/topics" xmlns:acme="urn:acme" xmlns:tt="http://www.onvif.org/ver10/schema">
 <s:Body><GetEventPropertiesResponse><TopicSet><tns1:Device t:topic="false"><Trigger><DigitalInput t:topic="true">
 <tt:MessageDescription IsProperty="true"><tt:Data><tt:SimpleItemDescription Name="LogicalState" Type="xs:boolean"/>
 </tt:Data></tt:MessageDescription></DigitalInput></Trigger></tns1:Device>
 <acme:Alarm t:topic="true"/></TopicSet></GetEventPropertiesResponse></s:Body></s:Envelope>"#,
    );
    let props = GetEventProperties::parse_response(&body).unwrap();
    let names: Vec<String> = props.topics.iter().map(|t| t.name()).collect();
    assert_eq!(names, ["tns1:Device/Trigger/DigitalInput", "Alarm"]);
    assert_eq!(props.topics[0].data[0].name, "LogicalState");
    assert_eq!(props.topics[1].namespace.as_deref(), Some("urn:acme"));
    // What is written from it is read back the same.
    let text = GetEventProperties::build_response(&props);
    let again = oxrtc_onvif::tree::tree(text.as_bytes(), oxrtc_onvif::xml::Limits::DEFAULT, 10_000).unwrap();
    assert_eq!(GetEventProperties::parse_response(&again).unwrap().topics, props.topics);
}
