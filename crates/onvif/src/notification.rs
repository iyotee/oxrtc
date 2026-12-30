//! A WS-BaseNotification message carrying an ONVIF event (F18 OVA5):
//! `wsnt:NotificationMessage` with its topic and `tt:Message` (source, key and
//! data `SimpleItem` lists). `ElementItem`s are not read: the standard event
//! topics carry their values in `SimpleItem`s.

use crate::clock::{format_utc, parse_xs_datetime};
use crate::tree::{Node, resolve_qname};
use crate::value::{NodeExt, limited};
use crate::writer::{Writer, ns};

/// Messages read from one `PullMessages` or `Notify`.
pub const MAX_MESSAGES: usize = 1024;
/// `SimpleItem`s read from one list of a message.
pub const MAX_ITEMS: usize = 64;
/// The longest topic kept.
const MAX_TOPIC: usize = 256;

/// The dialect of the topic expressions ONVIF uses.
pub const CONCRETE_SET_DIALECT: &str = "http://www.onvif.org/ver10/tev/topicExpression/ConcreteSet";

/// `tt:PropertyOperation`: what happened to the property the event reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyOperation {
    /// The state as it was when the subscription was made.
    Initialized,
    /// The state changed.
    Changed,
    /// The property went away.
    Deleted,
}

impl PropertyOperation {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            PropertyOperation::Initialized => "Initialized",
            PropertyOperation::Changed => "Changed",
            PropertyOperation::Deleted => "Deleted",
        }
    }

    /// Reads a name, in any case.
    pub fn parse(text: &str) -> Option<PropertyOperation> {
        [PropertyOperation::Initialized, PropertyOperation::Changed, PropertyOperation::Deleted]
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(text.trim()))
    }
}

/// `Name`/`Value` pairs.
pub type Items = Vec<(String, String)>;

/// One event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Notification {
    /// The topic, with the ONVIF topic namespace written `tns1:` whatever
    /// prefix the camera chose (`tns1:RuleEngine/CellMotionDetector/Motion`).
    pub topic: String,
    /// What the event is about (`VideoSourceConfigurationToken`...).
    pub source: Items,
    /// The key of the property, when there is one.
    pub key: Items,
    /// The values (`IsMotion`, `State`...).
    pub data: Items,
    /// When it happened, in Unix seconds.
    pub utc: Option<i64>,
    /// Initialized, changed or deleted.
    pub operation: Option<PropertyOperation>,
}

/// The value of the item `name` of `items`.
pub fn item<'a>(items: &'a Items, name: &str) -> Option<&'a str> {
    items.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// The topic `text` in the canonical spelling: trimmed, with no trailing `/.`,
/// and the prefix of its first segment replaced by `tns1` when `chain` binds it
/// to ONVIF's topic namespace. Other prefixes stay as the camera wrote them.
pub fn canonical_topic(chain: &[&Node], text: &str) -> String {
    // Cut first, then trim: trimming first would leave a `/` the cut uncovers,
    // and reading the written topic again would give another one.
    let text: String = text.trim().chars().take(MAX_TOPIC).collect();
    let text = text.trim_end_matches(|c: char| c == '/' || c == '.' || c.is_whitespace()).to_string();
    let end = text.find('/').unwrap_or(text.len());
    let (head, tail) = text.split_at(end);
    let is_onvif = head.contains(':') && resolve_qname(chain, head).is_some_and(|q| q.ns.as_deref() == Some(ns::TNS1));
    match head.split_once(':') {
        Some((_, local)) if is_onvif => format!("tns1:{local}{tail}"),
        _ => text,
    }
}

fn items(message: &Node, list: &str) -> Items {
    let Some(list) = message.kid(list) else { return Vec::new() };
    let read = list
        .kids("SimpleItem")
        .filter_map(|i| Some((i.attr_any("Name")?.to_string(), i.attr_any("Value").unwrap_or_default().to_string())));
    limited(read, MAX_ITEMS).0
}

/// Reads one `NotificationMessage`; `outer` holds the elements around it,
/// outermost first, whose namespace declarations the topic may use.
pub fn parse_notification(outer: &[&Node], node: &Node) -> Notification {
    let topic = node.kid("Topic").map_or_else(String::new, |t| {
        let chain: Vec<&Node> = outer.iter().copied().chain([node, t]).collect();
        canonical_topic(&chain, t.text_of())
    });
    // `wsnt:Message` wraps `tt:Message`; a camera that leaves the wrapper out is read too.
    let outer_message = node.kid("Message");
    let message = outer_message.and_then(|m| m.kid("Message")).or(outer_message);
    let Some(message) = message else { return Notification { topic, ..Notification::default() } };
    Notification {
        topic,
        source: items(message, "Source"),
        key: items(message, "Key"),
        data: items(message, "Data"),
        utc: message.attr_any("UtcTime").and_then(parse_xs_datetime),
        operation: message.attr_any("PropertyOperation").and_then(PropertyOperation::parse),
    }
}

/// The messages under `node`, at most [`MAX_MESSAGES`], and whether there were more.
pub fn parse_notifications(node: &Node) -> (Vec<Notification>, bool) {
    limited(node.kids("NotificationMessage").map(|n| parse_notification(&[node], n)), MAX_MESSAGES)
}

fn write_items(w: &mut Writer, name: &str, list: &Items) {
    if list.is_empty() {
        return;
    }
    w.open("tt", name, &[]);
    for (n, v) in list {
        w.element("tt", "SimpleItem", &[("Name", n), ("Value", v)], "");
    }
    w.close("tt", name);
}

/// Writes `n` as a `wsnt:NotificationMessage`.
pub fn write_notification(w: &mut Writer, n: &Notification) {
    w.open("wsnt", "NotificationMessage", &[("xmlns:wsnt", ns::WSNT)]);
    let topic_attrs = [("Dialect", CONCRETE_SET_DIALECT), ("xmlns:tns1", ns::TNS1)];
    w.element("wsnt", "Topic", &topic_attrs, &n.topic);
    w.open("wsnt", "Message", &[]);
    let utc = n.utc.map(format_utc);
    let mut attrs = vec![("xmlns:tt", ns::TT)];
    if let Some(t) = &utc {
        attrs.push(("UtcTime", t));
    }
    if let Some(op) = n.operation {
        attrs.push(("PropertyOperation", op.as_str()));
    }
    w.open("tt", "Message", &attrs);
    write_items(w, "Source", &n.source);
    write_items(w, "Key", &n.key);
    write_items(w, "Data", &n.data);
    w.close("tt", "Message");
    w.close("wsnt", "Message");
    w.close("wsnt", "NotificationMessage");
}
