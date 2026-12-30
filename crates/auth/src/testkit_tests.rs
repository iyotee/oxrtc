//! The kit against the engine itself: the hand-written table is what the
//! internal method decides, over every protocol.

use std::net::{IpAddr, Ipv4Addr};

use oxrtc_core::auth::{Action, AuthRequest, Authorizer, Credentials, Protocol};

use super::{Outcome, Probe, TARGETS, Who, engine, run};
use crate::engine::Engine;

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

struct Direct<'a> {
    engine: &'a Engine,
    protocol: Protocol,
    from: IpAddr,
}

impl Probe for Direct<'_> {
    fn protocol(&self) -> Protocol {
        self.protocol
    }

    fn carries(&self, _: Action) -> bool {
        true
    }

    async fn attempt(&mut self, who: Who, action: Action, name: &str) -> Outcome {
        let credentials = who.password().map_or(Credentials::None, |(user, pass)| Credentials::Password {
            user: user.to_owned(),
            pass: pass.to_owned(),
        });
        let request = AuthRequest::new(action, name, self.protocol, self.from).with_credentials(credentials);
        Outcome::of(&self.engine.authorize(&request).await)
    }
}

#[tokio::test]
async fn the_engine_decides_as_the_table_says_on_every_protocol() {
    let engine = engine().expect("the fixture assembles");
    for protocol in Protocol::ALL {
        let report = run(&mut Direct { engine: &engine, protocol, from: LOOPBACK }).await;
        assert_eq!(report.wrong, Vec::<String>::new());
        // Eight principals the internal method can check, every target.
        assert_eq!(report.asked, 8 * TARGETS.len());
    }
}

#[tokio::test]
async fn the_address_limited_user_passes_from_its_own_network_only() {
    let engine = engine().expect("the fixture assembles");
    let from = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7));
    let mut probe = Direct { engine: &engine, protocol: Protocol::Rtsp, from };
    assert_eq!(probe.attempt(Who::Elsewhere, Action::Read, "cam1").await, Outcome::Allowed);
    probe.from = LOOPBACK;
    assert_eq!(probe.attempt(Who::Elsewhere, Action::Read, "cam1").await, Outcome::Refused);
}

#[test]
fn every_principal_of_another_method_is_named_and_every_target_of_a_row_is_tried() {
    let other: Vec<_> = Who::ALL.into_iter().filter_map(Who::method).collect();
    assert_eq!(other, ["jwt", "http"]);
    for who in Who::ALL {
        for row in who.allowed() {
            assert!(TARGETS.contains(row), "{who:?} may do {row:?}, which no probe tries");
        }
    }
    // A request without a credential is challenged only where some user could
    // pass (else it is refused outright, and HTTP shows the two alike): every
    // target has one, so `Nobody` is challenged everywhere.
    for target in TARGETS {
        let someone = Who::ALL.into_iter().any(|who| who.password().is_some() && who.allowed().contains(&target));
        assert!(someone, "nobody could pass {target:?}");
    }
}

/// MediaMTX 1.21.3 with the same users, from the same address, gives the same
/// verdict for every attempt it has a message for
/// (`scripts/auth_matrix_mtx.py`; it has no `streams` and no `talk` action).
#[test]
fn golden_mediamtx_gives_the_tables_verdicts() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../tests/golden/mediamtx_matrix.json")).expect("the golden is JSON");
    let rows = golden["rows"].as_array().expect("rows");
    let mut differ = Vec::new();
    for row in rows {
        let text = |key: &str| row[key].as_str().expect("a text");
        let who = Who::ALL.into_iter().find(|who| format!("{who:?}") == text("who")).expect("a principal");
        let action = Action::parse(text("action")).expect("an action");
        let wanted = who.expected(action, text("name"));
        if format!("{wanted:?}") != text("outcome") {
            differ.push(format!("{row}: the table says {wanted:?}"));
        }
    }
    assert_eq!(differ, Vec::<String>::new());
    // Eight principals: nine reads, four publishes, the API and the playback
    // server. A recording cut short would pass the loop above.
    assert_eq!(rows.len(), 8 * 15);
}
