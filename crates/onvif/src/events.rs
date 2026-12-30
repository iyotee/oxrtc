//! The Events service (F18 OVA5): its properties (the topic set) and the
//! pull point. The notification message is in [`crate::notification`], the
//! WS-BaseNotification operations (renew, unsubscribe, push subscription) in
//! [`crate::wsn`] and the meaning of the standard topics in [`crate::topics`].

use std::time::Duration;

use crate::clock::{format_utc, parse_xs_datetime};
use crate::duration;
use crate::notification::{CONCRETE_SET_DIALECT, Notification, parse_notifications, write_notification};
use crate::op::{Operation, body, expect_request, expect_response, unit_request, unit_response};
use crate::svc_caps::service_capabilities_op;
pub use crate::topic_set::{EventProperties, GetEventProperties, ItemDescription, Topic};
use crate::tree::Node;
use crate::value::{Error, NodeExt};
use crate::writer::{Writer, ns};

service_capabilities_op!(
    /// Events `GetServiceCapabilities`.
    GetServiceCapabilities,
    ns::TEV
);

/// When a subscription ends: after a duration, or at a time (Unix seconds),
/// which is what a client sends to a device with broken relative times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Termination {
    /// `PT600S`.
    After(Duration),
    /// `2026-12-01T10:15:30Z`.
    At(i64),
}

impl Termination {
    /// Reads either form.
    pub fn parse(field: &'static str, text: &str) -> Result<Termination, Error> {
        let t = text.trim();
        let parsed = if t.starts_with('P') {
            duration::parse(t).map(Termination::After)
        } else {
            parse_xs_datetime(t).map(Termination::At)
        };
        parsed.ok_or_else(|| Error::invalid(field, t))
    }

    /// The wire text.
    pub fn to_text(self) -> String {
        match self {
            Termination::After(d) => duration::format(d),
            Termination::At(t) => format_utc(t),
        }
    }
}

/// A topic filter (`wsnt:TopicExpression`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TopicFilter {
    /// The expression, such as `tns1:RuleEngine//.|tns1:Device/Trigger/DigitalInput`.
    pub expression: String,
    /// The dialect; ONVIF's concrete set when the request names none.
    pub dialect: Option<String>,
}

/// Reads the filter held by the child `Filter` of `node`.
pub(crate) fn parse_filter(node: &Node) -> Option<TopicFilter> {
    let t = node.path(&["Filter", "TopicExpression"])?;
    Some(TopicFilter { expression: t.text_of().trim().to_string(), dialect: t.attr_any("Dialect").map(str::to_string) })
}

pub(crate) fn write_filter(w: &mut Writer, prefix: &str, filter: &TopicFilter) {
    w.open(prefix, "Filter", &[]);
    let dialect = filter.dialect.as_deref().unwrap_or(CONCRETE_SET_DIALECT);
    let attrs = [("xmlns:wsnt", ns::WSNT), ("Dialect", dialect), ("xmlns:tns1", ns::TNS1)];
    w.element("wsnt", "TopicExpression", &attrs, &filter.expression);
    w.close(prefix, "Filter");
}

/// The request of `CreatePullPointSubscription`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullPointRequest {
    /// The topics wanted; all of them when absent.
    pub filter: Option<TopicFilter>,
    /// When the subscription ends if it is not renewed.
    pub initial_termination: Option<Termination>,
}

/// A subscription as the device answers it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subscription {
    /// The address the pulls, renewals and the unsubscription go to.
    pub address: String,
    /// The device's time, in Unix seconds.
    pub current_time: Option<i64>,
    /// When the subscription ends.
    pub termination_time: Option<i64>,
}

/// Reads a subscription from an answer whose reference is the child `SubscriptionReference`.
pub(crate) fn parse_subscription(b: &Node) -> Result<Subscription, Error> {
    let address = b
        .path(&["SubscriptionReference", "Address"])
        .map(|a| a.text_of().trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or(Error::Missing("SubscriptionReference"))?;
    Ok(Subscription {
        address,
        current_time: b.kid_text("CurrentTime").and_then(parse_xs_datetime),
        termination_time: b.kid_text("TerminationTime").and_then(parse_xs_datetime),
    })
}

/// Writes the reference and the two times; the reference is in `prefix`'s
/// namespace, the times are `wsnt`'s.
pub(crate) fn write_subscription(w: &mut Writer, prefix: &str, s: &Subscription) {
    w.open(prefix, "SubscriptionReference", &[]);
    w.element("wsa", "Address", &[("xmlns:wsa", ns::WSA)], s.address.trim());
    w.close(prefix, "SubscriptionReference");
    write_times(w, "wsnt", s.current_time, s.termination_time);
}

/// `CurrentTime` and `TerminationTime` in the namespace of `prefix`
/// (`wsnt` or `tev`).
pub(crate) fn write_times(w: &mut Writer, prefix: &str, current: Option<i64>, termination: Option<i64>) {
    let decl: &[(&str, &str)] = if prefix == "wsnt" { &[("xmlns:wsnt", ns::WSNT)] } else { &[] };
    for (name, time) in [("CurrentTime", current), ("TerminationTime", termination)] {
        if let Some(t) = time {
            w.element(prefix, name, decl, &format_utc(t));
        }
    }
}

/// Events `CreatePullPointSubscription`.
pub struct CreatePullPointSubscription;

impl Operation for CreatePullPointSubscription {
    const NS: &'static str = ns::TEV;
    const NAME: &'static str = "CreatePullPointSubscription";
    type Request = PullPointRequest;
    type Response = Subscription;

    fn build_request(req: &PullPointRequest) -> String {
        body(ns::TEV, Self::NAME, |w, p| {
            if let Some(f) = &req.filter {
                write_filter(w, p, f);
            }
            if let Some(t) = req.initial_termination {
                w.element(p, "InitialTerminationTime", &[], &t.to_text());
            }
        })
    }

    fn parse_request(b: &Node) -> Result<PullPointRequest, Error> {
        expect_request::<Self>(b)?;
        let initial_termination = b
            .kid_text("InitialTerminationTime")
            .map(|t| Termination::parse("InitialTerminationTime", t))
            .transpose()?;
        Ok(PullPointRequest { filter: parse_filter(b), initial_termination })
    }

    fn build_response(r: &Subscription) -> String {
        body(ns::TEV, "CreatePullPointSubscriptionResponse", |w, p| write_subscription(w, p, r))
    }

    fn parse_response(b: &Node) -> Result<Subscription, Error> {
        expect_response::<Self>(b)?;
        parse_subscription(b)
    }
}

/// The request of `PullMessages`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PullRequest {
    /// How long the device may hold the request open with nothing to say.
    pub timeout: Duration,
    /// The most messages wanted.
    pub message_limit: u32,
}

/// The answer of `PullMessages`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullAnswer {
    /// The device's time.
    pub current_time: Option<i64>,
    /// When the subscription ends.
    pub termination_time: Option<i64>,
    /// The events, at most [`crate::notification::MAX_MESSAGES`].
    pub messages: Vec<Notification>,
    /// Whether the device sent more.
    pub truncated: bool,
}

/// Events `PullMessages`.
pub struct PullMessages;

impl Operation for PullMessages {
    const NS: &'static str = ns::TEV;
    const NAME: &'static str = "PullMessages";
    type Request = PullRequest;
    type Response = PullAnswer;

    fn build_request(req: &PullRequest) -> String {
        body(ns::TEV, Self::NAME, |w, p| {
            w.element(p, "Timeout", &[], &duration::format(req.timeout));
            w.element(p, "MessageLimit", &[], &req.message_limit.to_string());
        })
    }

    fn parse_request(b: &Node) -> Result<PullRequest, Error> {
        expect_request::<Self>(b)?;
        let timeout = b.kid_text("Timeout").ok_or(Error::Missing("Timeout"))?;
        Ok(PullRequest {
            timeout: duration::parse(timeout).ok_or_else(|| Error::invalid("Timeout", timeout))?,
            message_limit: b.kid_u32("MessageLimit").ok_or(Error::Missing("MessageLimit"))?,
        })
    }

    fn build_response(r: &PullAnswer) -> String {
        body(ns::TEV, "PullMessagesResponse", |w, p| {
            write_times(w, p, r.current_time, r.termination_time);
            r.messages.iter().for_each(|m| write_notification(w, m));
        })
    }

    fn parse_response(b: &Node) -> Result<PullAnswer, Error> {
        expect_response::<Self>(b)?;
        let (messages, truncated) = parse_notifications(b);
        Ok(PullAnswer {
            current_time: b.kid_text("CurrentTime").and_then(parse_xs_datetime),
            termination_time: b.kid_text("TerminationTime").and_then(parse_xs_datetime),
            messages,
            truncated,
        })
    }
}

/// Events `SetSynchronizationPoint`: republish the current state of every property.
pub struct SetSynchronizationPoint;

impl Operation for SetSynchronizationPoint {
    const NS: &'static str = ns::TEV;
    const NAME: &'static str = "SetSynchronizationPoint";
    type Request = ();
    type Response = ();
    unit_request!();
    unit_response!();
}
