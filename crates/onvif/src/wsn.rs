//! WS-BaseNotification as ONVIF uses it (F18 OVA5): `Renew` and `Unsubscribe`
//! of a subscription, and the push form, `Subscribe` and `Notify`. A device
//! that pushes connects to an address its caller chose, so the server side
//! decides whether to honour `Subscribe` at all.

use crate::clock::parse_xs_datetime;
use crate::events::{
    Subscription, Termination, TopicFilter, parse_filter, parse_subscription, write_filter, write_subscription,
    write_times,
};
use crate::notification::{Notification, parse_notifications, write_notification};
use crate::op::{Operation, body, expect_request, expect_response, unit_request, unit_response};
use crate::tree::Node;
use crate::value::{Error, NodeExt};
use crate::writer::ns;

/// The answer of `Renew`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Renewed {
    /// The device's time.
    pub current_time: Option<i64>,
    /// When the subscription now ends.
    pub termination_time: Option<i64>,
}

/// `wsnt:Renew`: the request is the new end.
pub struct Renew;

impl Operation for Renew {
    const NS: &'static str = ns::WSNT;
    const NAME: &'static str = "Renew";
    type Request = Termination;
    type Response = Renewed;

    fn build_request(req: &Termination) -> String {
        body(ns::WSNT, Self::NAME, |w, p| {
            w.element(p, "TerminationTime", &[], &req.to_text());
        })
    }

    fn parse_request(b: &Node) -> Result<Termination, Error> {
        expect_request::<Self>(b)?;
        let text = b.kid_text("TerminationTime").ok_or(Error::Missing("TerminationTime"))?;
        Termination::parse("TerminationTime", text)
    }

    fn build_response(r: &Renewed) -> String {
        body(ns::WSNT, "RenewResponse", |w, p| {
            write_times_in_order(w, p, r);
        })
    }

    fn parse_response(b: &Node) -> Result<Renewed, Error> {
        expect_response::<Self>(b)?;
        Ok(Renewed {
            current_time: b.kid_text("CurrentTime").and_then(parse_xs_datetime),
            termination_time: b.kid_text("TerminationTime").and_then(parse_xs_datetime),
        })
    }
}

/// `RenewResponse` puts `TerminationTime` first.
fn write_times_in_order(w: &mut crate::writer::Writer, prefix: &str, r: &Renewed) {
    write_times(w, prefix, None, r.termination_time);
    write_times(w, prefix, r.current_time, None);
}

/// `wsnt:Unsubscribe`.
pub struct Unsubscribe;

impl Operation for Unsubscribe {
    const NS: &'static str = ns::WSNT;
    const NAME: &'static str = "Unsubscribe";
    type Request = ();
    type Response = ();
    unit_request!();
    unit_response!();
}

/// The request of `Subscribe` (push).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PushRequest {
    /// Where the device is to send its `Notify`.
    pub consumer: String,
    /// The topics wanted.
    pub filter: Option<TopicFilter>,
    /// When the subscription ends.
    pub initial_termination: Option<Termination>,
}

/// `wsnt:Subscribe`.
pub struct Subscribe;

impl Operation for Subscribe {
    const NS: &'static str = ns::WSNT;
    const NAME: &'static str = "Subscribe";
    type Request = PushRequest;
    type Response = Subscription;

    fn build_request(req: &PushRequest) -> String {
        body(ns::WSNT, Self::NAME, |w, p| {
            w.open(p, "ConsumerReference", &[]);
            w.element("wsa", "Address", &[("xmlns:wsa", ns::WSA)], req.consumer.trim());
            w.close(p, "ConsumerReference");
            if let Some(f) = &req.filter {
                write_filter(w, p, f);
            }
            if let Some(t) = req.initial_termination {
                w.element(p, "InitialTerminationTime", &[], &t.to_text());
            }
        })
    }

    fn parse_request(b: &Node) -> Result<PushRequest, Error> {
        expect_request::<Self>(b)?;
        let consumer = b
            .path(&["ConsumerReference", "Address"])
            .map(|a| a.text_of().trim().to_string())
            .filter(|a| !a.is_empty())
            .ok_or(Error::Missing("ConsumerReference"))?;
        let initial_termination = b
            .kid_text("InitialTerminationTime")
            .map(|t| Termination::parse("InitialTerminationTime", t))
            .transpose()?;
        Ok(PushRequest { consumer, filter: parse_filter(b), initial_termination })
    }

    fn build_response(r: &Subscription) -> String {
        body(ns::WSNT, "SubscribeResponse", |w, p| write_subscription(w, p, r))
    }

    fn parse_response(b: &Node) -> Result<Subscription, Error> {
        expect_response::<Self>(b)?;
        parse_subscription(b)
    }
}

/// `wsnt:Notify`: one-way, so only its request half carries anything.
pub struct Notify;

impl Operation for Notify {
    const NS: &'static str = ns::WSNT;
    const NAME: &'static str = "Notify";
    type Request = Vec<Notification>;
    type Response = ();
    unit_response!();

    fn build_request(req: &Vec<Notification>) -> String {
        body(ns::WSNT, Self::NAME, |w, _| req.iter().for_each(|n| write_notification(w, n)))
    }

    fn parse_request(b: &Node) -> Result<Vec<Notification>, Error> {
        expect_request::<Self>(b)?;
        Ok(parse_notifications(b).0)
    }
}
