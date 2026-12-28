//! One YAML document, read into a small tree with a budget.
//!
//! The reader is `serde_norway` (the configuration's own); what it builds is
//! this crate's [`Node`], not its `Value`, for two reasons. The tags Home
//! Assistant defines (`!secret`, `!include`...) are kept as [`Node::Tag`] to
//! be resolved by [`super::yaml_load`] and nothing else; and every node, every
//! byte of text and every level of nesting is charged to a [`Budget`] *as it
//! is built*, so a document that expands through aliases (the billion laughs)
//! is refused when it crosses the line, with the expansion only just begun.
//! The `serde_norway` limit counts alias jumps, not what they expand to.

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;

use serde::de::{self, DeserializeSeed, EnumAccess, IgnoredAny, MapAccess, SeqAccess, VariantAccess, Visitor};
use serde_json::Value;

/// Nodes built, over every file of one read.
pub const MAX_NODES: usize = 400_000;
/// Bytes of text built, over every file of one read.
pub const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
/// Nesting of one document.
pub const MAX_DEPTH: usize = 48;
/// The marker the budget's error carries, so that it is told apart from a
/// syntax error without reading the error's text for anything else.
const BUDGET_MARK: &str = "oxrtc-yaml-budget";
/// YAML's merge key.
const MERGE_KEY: &str = "<<";

/// What one read of a configuration directory may build.
#[derive(Debug, Default)]
pub struct Budget {
    nodes: Cell<usize>,
    text: Cell<usize>,
}

impl Budget {
    /// A fresh budget.
    pub fn new() -> Self {
        Self::default()
    }

    /// Charges `n` nodes and `bytes` of text; false when the limit is crossed.
    pub fn charge(&self, nodes: usize, bytes: usize) -> bool {
        let (n, t) = (self.nodes.get().saturating_add(nodes), self.text.get().saturating_add(bytes));
        self.nodes.set(n);
        self.text.set(t);
        n <= MAX_NODES && t <= MAX_TEXT_BYTES
    }
}

/// A YAML value. Scalars are JSON values (the adapters read them as the
/// config entries' own are); a mapping keeps its keys in file order and may
/// repeat one, as Home Assistant's `camera name:` keys do.
#[derive(Clone, PartialEq)]
pub enum Node {
    /// `null`, `~`, an empty value.
    Null,
    /// A boolean, a number or a text.
    Scalar(Value),
    /// A sequence.
    Seq(Vec<Node>),
    /// A mapping, keys in file order.
    Map(Vec<(String, Node)>),
    /// A tagged value: the tag without its `!`, and what it is applied to.
    Tag(String, Box<Node>),
}

impl fmt::Debug for Node {
    /// Never the text of a scalar: it may be a password.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("Null"),
            Self::Scalar(_) => f.write_str("Scalar(..)"),
            Self::Seq(items) => write!(f, "Seq({})", items.len()),
            Self::Map(items) => write!(f, "Map({})", items.len()),
            Self::Tag(tag, _) => write!(f, "Tag({tag})"),
        }
    }
}

impl Node {
    /// The text of a scalar that is one (a number or a boolean is rendered).
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Scalar(Value::String(text)) => Some(text.clone()),
            Self::Scalar(Value::Number(n)) => Some(n.to_string()),
            Self::Scalar(Value::Bool(b)) => Some(b.to_string()),
            _ => None,
        }
    }

    /// The value under `key` of a mapping (the first one).
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Self::Map(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// Why a document was not read. Never holds a byte of it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// Past the budget (an alias expansion, a huge or too deep document).
    #[error("too large once its aliases are expanded, or nested too deep")]
    Budget,
    /// Not valid YAML, or more than one document.
    #[error("not valid YAML (line {line}, column {column})")]
    Syntax {
        /// Line of the error, 0 when unknown.
        line: usize,
        /// Column of the error, 0 when unknown.
        column: usize,
    },
}

/// Which keys of the top mapping are kept: the root file of a configuration
/// holds everything Home Assistant does, and only the cameras are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Everything.
    All,
    /// `camera` and `camera <anything>` (Home Assistant's way of repeating a key).
    Cameras,
}

/// Reads `bytes` as one document.
pub fn parse(bytes: &[u8], budget: &Budget, keep: Keep) -> Result<Node, ParseError> {
    let seed = Seed { budget, depth: 0, keep };
    seed.deserialize(serde_norway::Deserializer::from_slice(bytes)).map_err(|error| {
        if error.to_string().contains(BUDGET_MARK) {
            ParseError::Budget
        } else {
            let (line, column) = error.location().map_or((0, 0), |at| (at.line(), at.column()));
            ParseError::Syntax { line, column }
        }
    })
}

#[derive(Clone, Copy)]
struct Seed<'a> {
    budget: &'a Budget,
    depth: usize,
    keep: Keep,
}

impl Seed<'_> {
    fn child(self) -> Self {
        Self { depth: self.depth + 1, keep: Keep::All, ..self }
    }

    fn spend<E: de::Error>(self, nodes: usize, bytes: usize) -> Result<(), E> {
        if self.depth > MAX_DEPTH || !self.budget.charge(nodes, bytes) { Err(E::custom(BUDGET_MARK)) } else { Ok(()) }
    }
}

impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Node;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Node, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a YAML value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Node, E> {
        self.spend(1, 0)?;
        Ok(Node::Scalar(Value::Bool(v)))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Node, E> {
        self.spend(1, 0)?;
        Ok(Node::Scalar(Value::from(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Node, E> {
        self.spend(1, 0)?;
        Ok(Node::Scalar(Value::from(v)))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Node, E> {
        self.spend(1, 0)?;
        Ok(serde_json::Number::from_f64(v).map_or(Node::Null, |n| Node::Scalar(Value::Number(n))))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Node, E> {
        self.spend(1, v.len())?;
        Ok(Node::Scalar(Value::String(v.to_owned())))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Node, E> {
        self.spend(1, 0)?;
        Ok(Node::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Node, E> {
        self.visit_unit()
    }

    fn visit_some<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Node, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        self.spend::<A::Error>(1, 0)?;
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(self.child())? {
            items.push(item);
        }
        Ok(Node::Seq(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        self.spend::<A::Error>(1, 0)?;
        let mut items = Vec::new();
        let mut merged: Vec<Vec<(String, Node)>> = Vec::new();
        while let Some(key) = map.next_key_seed(KeySeed(self))? {
            if self.keep == Keep::Cameras && !is_camera_key(&key) {
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            let value = map.next_value_seed(self.child())?;
            if key == MERGE_KEY {
                // YAML's merge key: what the mapping says itself wins, then the
                // first mapping of a list. The reader leaves it as a plain key.
                match value {
                    Node::Map(entries) => merged.push(entries),
                    Node::Seq(list) => merged.extend(list.into_iter().filter_map(|n| match n {
                        Node::Map(entries) => Some(entries),
                        _ => None,
                    })),
                    _ => {}
                }
                continue;
            }
            items.push((key, value));
        }
        if !merged.is_empty() {
            let mut seen: HashSet<String> = items.iter().map(|(k, _)| k.clone()).collect();
            for (key, value) in merged.into_iter().flatten() {
                if seen.insert(key.clone()) {
                    items.push((key, value));
                }
            }
        }
        Ok(Node::Map(items))
    }

    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Node, A::Error> {
        self.spend::<A::Error>(1, 0)?;
        let (tag, variant): (String, _) = data.variant()?;
        self.spend::<A::Error>(0, tag.len())?;
        let inner = variant.newtype_variant_seed(self.child())?;
        Ok(Node::Tag(tag.trim_start_matches('!').to_owned(), Box::new(inner)))
    }
}

/// `camera`, or `camera` and a space and anything.
fn is_camera_key(key: &str) -> bool {
    key == "camera" || key.strip_prefix("camera").is_some_and(|rest| rest.starts_with(' '))
}

/// A mapping key: any scalar, as text.
struct KeySeed<'a>(Seed<'a>);

impl<'de> DeserializeSeed<'de> for KeySeed<'_> {
    type Value = String;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for KeySeed<'_> {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a scalar key")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
        self.0.spend(1, v.len())?;
        Ok(v.to_owned())
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<String, E> {
        self.visit_str(&v.to_string())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
        self.visit_str(&v.to_string())
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
        self.visit_str(&v.to_string())
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<String, E> {
        self.visit_str(&v.to_string())
    }

    fn visit_unit<E: de::Error>(self) -> Result<String, E> {
        self.visit_str("null")
    }
}

#[cfg(test)]
#[path = "yaml_node_tests.rs"]
mod tests;
