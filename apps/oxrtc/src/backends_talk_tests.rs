use std::time::Duration;

use oxrtc_core::Codec;

use super::*;

#[test]
fn every_state_of_the_line_is_told_in_its_own_words() {
    assert_eq!(talk_state(&MicState::Waiting), TalkState::Idle);
    assert_eq!(talk_state(&MicState::Opening), TalkState::Opening);
    assert_eq!(
        talk_state(&MicState::Active { speaker: "pcma/8000".into() }),
        TalkState::Active { speaker: "pcma/8000".into() }
    );
    assert_eq!(
        talk_state(&MicState::Ended { reason: "taken over".into() }),
        TalkState::Ended { reason: "taken over".into() }
    );
    assert_eq!(
        talk_state(&MicState::Unavailable { reason: "no speaker".into() }),
        TalkState::Unavailable { reason: "no speaker".into() }
    );
}

#[tokio::test]
async fn a_refused_line_keeps_its_reason() {
    let MicAnswer::Refused(reason) = mic_answer(MicOutcome::Refused("no speaker".into())) else { panic!("accepted") };
    assert_eq!(reason, "no speaker");
}

#[tokio::test(start_paused = true)]
async fn an_accepted_line_is_followed_to_its_end_and_the_task_goes_with_the_session() {
    let (tx, rx) = watch::channel(MicState::Waiting);
    let MicAnswer::Accepted(mut told) = mic_answer(MicOutcome::Accepted { codec: Codec::Pcma, state: rx }) else {
        panic!("refused")
    };
    assert_eq!(*told.borrow_and_update(), TalkState::Idle);
    tx.send_replace(MicState::Active { speaker: "pcma/8000".into() });
    told.changed().await.unwrap();
    assert_eq!(*told.borrow_and_update(), TalkState::Active { speaker: "pcma/8000".into() });
    tx.send_replace(MicState::Ended { reason: "the page hung up".into() });
    drop(tx);
    // The last state is still delivered, then the channel closes.
    told.changed().await.unwrap();
    assert_eq!(*told.borrow_and_update(), TalkState::Ended { reason: "the page hung up".into() });
    assert!(tokio::time::timeout(Duration::from_secs(5), told.changed()).await.unwrap().is_err());
}
