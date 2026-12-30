//! The harness of the Imaging, PTZ and Events messages (F18 OVA5), for the
//! fuzz target `onvif_events` and its proptest twin. A child of
//! [`crate::fuzzing`], whose `rebuilt!` check it uses.

use crate::events::{self, Termination};
use crate::notification::{MAX_ITEMS, MAX_MESSAGES, parse_notification, parse_notifications};
use crate::op::Operation;
use crate::soap::Envelope;
use crate::tree::{self, Node};
use crate::xml::Limits;
use crate::{duration, imaging, ptz, ptz_nodes, ptz_presets, topic_set, topics, wsn};

fn typed(node: &Node) -> Result<(), String> {
    rebuilt!(
        node,
        ptz::GetServiceCapabilities,
        ptz::ContinuousMove,
        ptz::RelativeMove,
        ptz::AbsoluteMove,
        ptz::Stop,
        ptz::GetStatus,
        ptz::SendAuxiliaryCommand,
        ptz_presets::GetPresets,
        ptz_presets::SetPreset,
        ptz_presets::GotoPreset,
        ptz_presets::RemovePreset,
        ptz_presets::GotoHomePosition,
        ptz_presets::SetHomePosition,
        ptz_nodes::GetNodes,
        ptz_nodes::GetNode,
        ptz_nodes::GetConfigurations,
        ptz_nodes::GetConfiguration,
        ptz_nodes::GetCompatibleConfigurations,
        imaging::GetServiceCapabilities,
        imaging::GetImagingSettings,
        imaging::SetImagingSettings,
        imaging::GetOptions,
        imaging::GetMoveOptions,
        imaging::GetStatus,
        imaging::Move,
        imaging::Stop,
        events::GetServiceCapabilities,
        events::GetEventProperties,
        events::CreatePullPointSubscription,
        events::PullMessages,
        events::SetSynchronizationPoint,
        wsn::Renew,
        wsn::Unsubscribe,
        wsn::Subscribe,
        wsn::Notify,
    );
    let one = parse_notification(&[], node);
    let (many, _) = parse_notifications(node);
    if many.len() > MAX_MESSAGES {
        return Err(format!("{} messages kept", many.len()));
    }
    for n in std::iter::once(&one).chain(&many) {
        if [&n.source, &n.key, &n.data].iter().any(|l| l.len() > MAX_ITEMS) {
            return Err("an unbounded item list".into());
        }
        let event = topics::decode(n);
        if event.kind != topics::kind_of(&n.topic) {
            return Err(format!("{:?} decodes to two kinds", n.topic));
        }
    }
    if topic_set::parse_topic_set(node).len() > topic_set::MAX_TOPICS {
        return Err("an unbounded topic set".into());
    }
    Ok(())
}

fn walk(node: &Node, budget: &mut usize) -> Result<(), String> {
    if *budget == 0 {
        return Ok(());
    }
    *budget -= 1;
    typed(node)?;
    node.children.iter().try_for_each(|c| walk(c, budget))
}

/// `data` as a duration and a termination time: what is read is written back
/// to the same value.
fn times(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    if let Some(d) = duration::parse(&text) {
        let written = duration::format(d);
        let back = duration::parse(&written).ok_or_else(|| format!("{written:?} does not read back"))?;
        if back > d || (d - back).as_millis() > 0 {
            return Err(format!("{text:?} became {written:?}"));
        }
    }
    if let Ok(t) = Termination::parse("t", &text) {
        let again = Termination::parse("t", &t.to_text()).map_err(|e| format!("{t:?}: {e}"))?;
        let settled = Termination::parse("t", &again.to_text()).map_err(|e| format!("{again:?}: {e}"))?;
        if settled != again {
            return Err(format!("{text:?} does not settle: {again:?} then {settled:?}"));
        }
    }
    Ok(())
}

/// The fuzz target's entry point: `data` as a time, then as an envelope or any
/// element tree, every element of it as every Imaging, PTZ and Events message;
/// no parser panics, the bounded lists stay bounded, and what is read is
/// written back to something that reads the same.
pub fn onvif_events(data: &[u8]) -> Result<(), String> {
    let Some((&pick, rest)) = data.split_first() else { return Ok(()) };
    times(rest)?;
    let mut limits = Limits::DEFAULT;
    limits.max_depth = 4 + usize::from(pick % 60);
    let Ok(root) = tree::tree(rest, limits, 4000) else { return Ok(()) };
    if let Ok(envelope) = Envelope::parse(rest, limits) {
        typed(&envelope.body)?;
    }
    walk(&root, &mut 200)
}

#[cfg(test)]
#[path = "fuzzing_events_tests.rs"]
mod tests;
