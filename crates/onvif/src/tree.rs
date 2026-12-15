//! A small bounded tree built on [`crate::xml::Reader`]: the shape the typed
//! parsers of later steps (starting with OVA3) read from, with the
//! namespace-aware helpers this step promises: [`Node::first_child`],
//! [`Node::find_path`], [`Node::text_of`], [`Node::attr`].

use crate::xml::{Error, Event, Limits, QName, Reader};

/// One element: its resolved name, its non-`xmlns` attributes and its
/// concatenated text (trimmed by [`Node::text_of`]: pretty-printed
/// indentation between a parent and its child elements is whitespace a
/// camera's answer carries, not a value).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Node {
    /// The element's resolved name.
    pub name: QName,
    /// Its attributes, resolved the same way, `xmlns` declarations left out.
    pub attrs: Vec<(QName, String)>,
    text: String,
    /// Its child elements, in document order.
    pub children: Vec<Node>,
}

impl Node {
    /// The element's own text, concatenated and trimmed. An element that
    /// holds only child elements (no text of its own, pretty-printed
    /// indentation aside) reads as `""`.
    pub fn text_of(&self) -> &str {
        self.text.trim()
    }

    /// The value of the attribute named `local` in `ns` (`None` for one
    /// with no namespace), if the element has one.
    pub fn attr(&self, ns: Option<&str>, local: &str) -> Option<&str> {
        self.attrs.iter().find(|(q, _)| q.local == local && q.ns.as_deref() == ns).map(|(_, v)| v.as_str())
    }

    /// The first child element named `local` in `ns`, by document order.
    pub fn first_child(&self, ns: &str, local: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name.is(ns, local))
    }

    /// Every child element named `local` in `ns`, in document order.
    pub fn children_named<'a>(&'a self, ns: &'a str, local: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name.is(ns, local))
    }

    /// Walks `path` (a list of `(ns, local)` pairs), each a [`first_child`]
    /// of the one before it, starting at `self`.
    ///
    /// [`first_child`]: Node::first_child
    pub fn find_path(&self, path: &[(&str, &str)]) -> Option<&Node> {
        let mut cur = self;
        for (ns, local) in path {
            cur = cur.first_child(ns, local)?;
        }
        Some(cur)
    }
}

/// Reads the whole of `data` into one [`Node`] tree: its single root
/// element and everything below it, bounded by `limits` (bytes, depth,
/// attributes, name and text length, event count) and by `max_nodes`
/// elements in all. A document with no root element, more than one, or
/// whose elements do not balance is [`Error::Malformed`] or
/// [`Error::Unbalanced`].
pub fn tree(data: &[u8], limits: Limits, max_nodes: usize) -> Result<Node, Error> {
    let mut reader = Reader::new(data, limits)?;
    let mut node_count = 0usize;
    let mut root: Option<Node> = None;
    let mut stack: Vec<Node> = Vec::new();
    while let Some(event) = reader.next()? {
        match event {
            Event::Start { name, attrs } => {
                node_count += 1;
                if node_count > max_nodes {
                    return Err(Error::TooManyNodes(max_nodes));
                }
                stack.push(Node { name, attrs, text: String::new(), children: Vec::new() });
            }
            Event::End { .. } => {
                let node = stack.pop().ok_or(Error::Unbalanced)?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => {
                        if root.is_some() {
                            return Err(Error::Malformed("more than one root element"));
                        }
                        root = Some(node);
                    }
                }
            }
            Event::Text(text) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
                // Text outside every element (XML allows only whitespace
                // there, and the reader already reads to the end of the
                // document) has nowhere to be held, and is dropped.
            }
        }
    }
    root.ok_or(Error::Malformed("no root element"))
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
