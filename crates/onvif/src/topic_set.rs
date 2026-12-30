//! `GetEventProperties`: the topics a device publishes and what each message
//! holds (`wstop:TopicSet` with `tt:MessageDescription`), F18 OVA5. Exposed
//! through [`crate::events`].

use crate::notification::CONCRETE_SET_DIALECT;
use crate::op::{Operation, body, expect_response, unit_request};
use crate::tree::Node;
use crate::value::{Error, MAX_ENTRIES, NodeExt, bool_text, is_name, limited};
use crate::writer::{Writer, ns};

/// Topics read from one topic set.
pub const MAX_TOPICS: usize = 512;
/// The deepest topic path read.
const MAX_SEGMENTS: usize = 8;

/// A `SimpleItemDescription`: the name and the schema type of one value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemDescription {
    /// The item's name.
    pub name: String,
    /// Its type as written (`xs:boolean`, `tt:ReferenceToken`).
    pub kind: String,
}

/// One topic of the set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Topic {
    /// The path below the ONVIF topic namespace, segment by segment
    /// (`RuleEngine`, `CellMotionDetector`, `Motion`).
    pub path: Vec<String>,
    /// The namespace of the first segment when it is not ONVIF's (a vendor topic).
    pub namespace: Option<String>,
    /// `IsProperty`: the message reports a state.
    pub is_property: bool,
    /// The source items.
    pub source: Vec<ItemDescription>,
    /// The data items.
    pub data: Vec<ItemDescription>,
}

impl Topic {
    /// The topic as a notification writes it (`tns1:A/B`; a vendor root keeps
    /// no prefix).
    pub fn name(&self) -> String {
        let prefix = if self.namespace.is_none() { "tns1:" } else { "" };
        format!("{prefix}{}", self.path.join("/"))
    }
}

/// The answer of `GetEventProperties`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EventProperties {
    /// Where the topic namespaces are described.
    pub topic_namespace_locations: Vec<String>,
    /// Whether the topic set stays as it is.
    pub fixed_topic_set: bool,
    /// The topics.
    pub topics: Vec<Topic>,
    /// The topic expression dialects the device takes.
    pub dialects: Vec<String>,
}

impl EventProperties {
    /// ONVIF's own namespace document and concrete-set dialect around `topics`.
    pub fn of(topics: Vec<Topic>) -> EventProperties {
        EventProperties {
            topic_namespace_locations: vec!["http://www.onvif.org/onvif/ver10/topics/topicns.xml".into()],
            fixed_topic_set: true,
            topics,
            dialects: vec![CONCRETE_SET_DIALECT.into()],
        }
    }
}

fn descriptions(message: &Node, list: &str) -> Vec<ItemDescription> {
    let Some(list) = message.kid(list) else { return Vec::new() };
    let read = list.kids("SimpleItemDescription").filter_map(|i| {
        let name = i.attr_any("Name")?.to_string();
        Some(ItemDescription { name, kind: i.attr_any("Type").unwrap_or_default().to_string() })
    });
    limited(read, MAX_ENTRIES).0
}

/// Walks the children of `node`; an element marked `wstop:topic="true"` is a topic.
fn walk(node: &Node, path: &mut Vec<String>, namespace: Option<&str>, out: &mut Vec<Topic>) {
    for child in node.children.iter().filter(|c| c.name.local != "MessageDescription") {
        if out.len() >= MAX_TOPICS || path.len() >= MAX_SEGMENTS {
            return;
        }
        let namespace = match path.is_empty() {
            true => child.name.ns.as_deref().filter(|n| *n != ns::TNS1),
            false => namespace,
        };
        path.push(child.name.local.clone());
        if child.attr_any("topic").is_some_and(|v| v == "true" || v == "1") {
            let message = child.kid("MessageDescription");
            out.push(Topic {
                path: path.clone(),
                namespace: namespace.map(str::to_string),
                is_property: message.and_then(|m| m.attr_any("IsProperty")).is_some_and(|v| v == "true" || v == "1"),
                source: message.map_or_else(Vec::new, |m| descriptions(m, "Source")),
                data: message.map_or_else(Vec::new, |m| descriptions(m, "Data")),
            });
        }
        walk(child, path, namespace, out);
        path.pop();
    }
}

/// The topics of a `TopicSet` element.
pub fn parse_topic_set(node: &Node) -> Vec<Topic> {
    let mut out = Vec::new();
    walk(node, &mut Vec::new(), None, &mut out);
    out
}

/// The topics as a tree, so that siblings share their parents.
#[derive(Default)]
struct Branch<'a> {
    name: &'a str,
    namespace: Option<&'a str>,
    topic: Option<&'a Topic>,
    children: Vec<Branch<'a>>,
}

fn insert<'a>(branch: &mut Branch<'a>, topic: &'a Topic, rest: &'a [String]) {
    let Some((name, rest)) = rest.split_first() else {
        branch.topic = Some(topic);
        return;
    };
    let namespace = topic.namespace.as_deref();
    let at = branch.children.iter().position(|c| c.name == name && c.namespace == namespace);
    let at = at.unwrap_or_else(|| {
        branch.children.push(Branch { name, namespace, ..Branch::default() });
        branch.children.len() - 1
    });
    if let Some(child) = branch.children.get_mut(at) {
        insert(child, topic, rest);
    }
}

fn write_descriptions(w: &mut Writer, list: &str, items: &[ItemDescription]) {
    if items.is_empty() {
        return;
    }
    w.open("tt", list, &[]);
    for item in items {
        let attrs = [("Name", item.name.as_str()), ("Type", item.kind.as_str())];
        w.element("tt", "SimpleItemDescription", &attrs, "");
    }
    w.close("tt", list);
}

fn write_branch(w: &mut Writer, branch: &Branch<'_>, depth: usize) {
    let prefix = match (depth, branch.namespace) {
        (_, None) => "tns1",
        _ => "v",
    };
    let mut attrs: Vec<(&str, &str)> = Vec::new();
    if depth == 0
        && let Some(uri) = branch.namespace
    {
        attrs.push(("xmlns:v", uri));
    }
    if branch.topic.is_some() {
        attrs.push(("wstop:topic", "true"));
    }
    w.open(prefix, branch.name, &attrs);
    if let Some(t) = branch.topic {
        let property = [("IsProperty", bool_text(t.is_property)), ("xmlns:xs", "http://www.w3.org/2001/XMLSchema")];
        w.open("tt", "MessageDescription", &property);
        write_descriptions(w, "Source", &t.source);
        write_descriptions(w, "Data", &t.data);
        w.close("tt", "MessageDescription");
    }
    branch.children.iter().for_each(|c| write_branch(w, c, depth + 1));
    w.close(prefix, branch.name);
}

fn write_topic_set(w: &mut Writer, topics: &[Topic]) {
    let mut root = Branch::default();
    for t in
        topics.iter().take(MAX_TOPICS).filter(|t| t.path.len() <= MAX_SEGMENTS && t.path.iter().all(|s| is_name(s)))
    {
        if !t.path.is_empty() {
            insert(&mut root, t, &t.path);
        }
    }
    w.open("wstop", "TopicSet", &[("xmlns:wstop", ns::WSTOP), ("xmlns:tns1", ns::TNS1)]);
    root.children.iter().for_each(|c| write_branch(w, c, 0));
    w.close("wstop", "TopicSet");
}

/// Events `GetEventProperties`.
pub struct GetEventProperties;

impl Operation for GetEventProperties {
    const NS: &'static str = ns::TEV;
    const NAME: &'static str = "GetEventProperties";
    type Request = ();
    type Response = EventProperties;
    unit_request!();

    fn build_response(r: &EventProperties) -> String {
        body(ns::TEV, "GetEventPropertiesResponse", |w, p| {
            for location in &r.topic_namespace_locations {
                w.element(p, "TopicNamespaceLocation", &[], location);
            }
            w.element("wsnt", "FixedTopicSet", &[("xmlns:wsnt", ns::WSNT)], bool_text(r.fixed_topic_set));
            write_topic_set(w, &r.topics);
            for dialect in &r.dialects {
                w.element("wsnt", "TopicExpressionDialect", &[("xmlns:wsnt", ns::WSNT)], dialect);
            }
            let filter = "http://www.onvif.org/ver10/tev/messageContentFilter/ItemFilter";
            w.element(p, "MessageContentFilterDialect", &[], filter);
            w.element(p, "MessageContentSchemaLocation", &[], "http://www.onvif.org/ver10/schema/onvif.xsd");
        })
    }

    fn parse_response(b: &Node) -> Result<EventProperties, Error> {
        expect_response::<Self>(b)?;
        let texts = |name: &'static str| {
            limited(b.kids(name).map(|n| n.text_of().to_string()).filter(|t| !t.is_empty()), MAX_ENTRIES).0
        };
        Ok(EventProperties {
            topic_namespace_locations: texts("TopicNamespaceLocation"),
            fixed_topic_set: b.kid_bool("FixedTopicSet").unwrap_or(false),
            topics: b.kid("TopicSet").map_or_else(Vec::new, parse_topic_set),
            dialects: texts("TopicExpressionDialect"),
        })
    }
}
