//! The web interface knows every state a source can be in: one the core adds
//! and the pages do not know would be listed as offline, in no colour.
#![allow(clippy::unwrap_used)]

use oxrtc_core::SourceState;

const COMMON: &str = include_str!("../src/web/common.js");
const STREAMS: &str = include_str!("../src/web/streams.js");
const NET: &str = include_str!("../src/web/net.js");
const STYLE: &str = include_str!("../src/web/style.css");

fn states() -> [SourceState; 7] {
    let all = [
        SourceState::Idle,
        SourceState::Connecting { attempt: 1 },
        SourceState::Waking { attempt: 1 },
        SourceState::Running,
        SourceState::Publishing,
        SourceState::Retrying { attempt: 1, error: String::new() },
        SourceState::Failed { error: String::new() },
    ];
    // A state added to the core does not compile here until it is listed.
    for state in &all {
        match state {
            SourceState::Idle
            | SourceState::Connecting { .. }
            | SourceState::Waking { .. }
            | SourceState::Running
            | SourceState::Publishing
            | SourceState::Retrying { .. }
            | SourceState::Failed { .. } => {}
        }
    }
    all
}

#[test]
fn every_state_has_its_colour_in_the_listing() {
    for state in states() {
        let class = format!(".state-{}", state.as_str());
        assert!(STYLE.contains(&class), "style.css has no {class}");
    }
}

#[test]
fn a_source_a_client_publishes_into_is_live_as_a_running_one_is() {
    for state in [SourceState::Running, SourceState::Publishing] {
        assert!(COMMON.contains(&format!("state === '{}'", state.as_str())), "OX.live does not take {state:?}");
        let node = format!(".node.{} rect", state.as_str());
        assert!(STYLE.contains(&node), "style.css does not draw {node}");
    }
    // One definition: the pages ask it.
    assert!(STREAMS.contains("OX.live(s.state)"));
    assert!(NET.contains("OX.live(state)"));
    assert!(!STREAMS.contains("=== 'running'") && !NET.contains("=== 'running'"));
}

#[test]
fn every_cause_of_a_slate_has_its_colour_and_the_page_asks_the_server_for_the_maintenance_slate() {
    for cause in oxrtc_core::GapCause::ALL {
        let class = format!(".slate-{}", cause.name());
        assert!(STYLE.contains(&class), "style.css has no {class}");
    }
    // The page's slate button is the API's two routes, nothing of its own.
    assert!(STREAMS.contains("'api/slate?'") && STREAMS.contains("api/slate?src="));
    assert!(STREAMS.contains("method: 'POST'") && STREAMS.contains("method: 'DELETE'"));
}
