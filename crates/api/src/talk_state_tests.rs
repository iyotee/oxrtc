use proptest::prelude::*;

use super::*;

#[test]
fn each_state_is_an_object_with_its_name_and_its_text() {
    assert_eq!(TalkState::Idle.value(), json!({ "state": "idle" }));
    assert_eq!(TalkState::Opening.value(), json!({ "state": "opening" }));
    assert_eq!(
        TalkState::Active { speaker: "pcma/8000".into() }.value(),
        json!({ "state": "active", "speaker": "pcma/8000" })
    );
    assert_eq!(
        TalkState::Ended { reason: "taken over".into() }.value(),
        json!({ "state": "ended", "reason": "taken over" })
    );
    assert_eq!(
        TalkState::Unavailable { reason: "no speaker".into() }.value(),
        json!({ "state": "unavailable", "reason": "no speaker" })
    );
}

#[test]
fn a_reason_is_redacted_cut_and_free_of_control_characters() {
    let long = "x".repeat(5000);
    let Value::Object(object) = (TalkState::Ended { reason: long }).value() else { panic!("not an object") };
    assert_eq!(object["reason"].as_str().map(|r| r.chars().count()), Some(MAX_TEXT_CHARS));
    let said = TalkState::Unavailable { reason: "rtsp://admin:hunter2@10.0.0.9/live refused\r\n\u{7}".into() }.value();
    let text = said["reason"].as_str().unwrap();
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!text.chars().any(char::is_control), "{text:?}");
}

#[test]
fn a_refused_answer_is_told_as_unavailable_and_an_accepted_one_by_its_current_state() {
    let mut refused = MicAnswer::Refused("no speaker: no source of cam has one".into());
    assert_eq!(refused.first(), TalkState::Unavailable { reason: "no speaker: no source of cam has one".into() });
    let (tx, rx) = watch::channel(TalkState::Idle);
    let mut accepted = MicAnswer::Accepted(rx);
    assert_eq!(accepted.first(), TalkState::Idle);
    tx.send_replace(TalkState::Opening);
    let MicAnswer::Accepted(rx) = &mut accepted else { panic!("not accepted") };
    assert!(rx.has_changed().unwrap());
}

proptest! {
    /// Whatever text a state carries, the message is a JSON object of a known
    /// state whose texts are bounded and carry no control character.
    #[test]
    fn any_text_gives_a_bounded_clean_object(text in ".{0,600}", which in 0usize..5) {
        let state = match which {
            0 => TalkState::Idle,
            1 => TalkState::Opening,
            2 => TalkState::Active { speaker: text.clone() },
            3 => TalkState::Ended { reason: text.clone() },
            _ => TalkState::Unavailable { reason: text },
        };
        let value = state.value();
        let object = value.as_object().unwrap();
        prop_assert!(["idle", "opening", "active", "ended", "unavailable"].contains(&object["state"].as_str().unwrap()));
        for key in ["speaker", "reason"] {
            if let Some(said) = object.get(key) {
                let said = said.as_str().unwrap();
                prop_assert!(said.chars().count() <= MAX_TEXT_CHARS);
                prop_assert!(!said.chars().any(char::is_control));
            }
        }
        prop_assert!(serde_json::from_str::<Value>(&value.to_string()).is_ok());
    }
}
