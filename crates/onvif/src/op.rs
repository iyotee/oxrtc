//! One typed ONVIF operation, in the four directions a gateway needs (F18
//! OVA3): build the request (what a client sends), parse the request (what a
//! device reads), build the response (what a device answers) and parse the
//! response (what a client reads). Every typed message of this crate is a
//! unit struct implementing [`Operation`]; the `parse_*` functions take the
//! envelope's body element ([`crate::soap::Envelope::body`]) and the
//! `build_*` functions return the body element's text, to put in an
//! [`crate::soap::EnvelopeBuilder`] (which supplies the envelope, and the
//! header blocks of [`crate::wsse`]).

use crate::soap::{EnvelopeBuilder, Version};
use crate::tree::Node;
use crate::value::Error;
use crate::writer::{Writer, ns, prefix_for};
use crate::xml::QName;

/// A typed ONVIF operation.
pub trait Operation {
    /// The namespace of the operation (`tds`, `trt`, `tr2`...).
    const NS: &'static str;
    /// The operation's local name (`GetProfiles`); its answer is this plus
    /// `Response`.
    const NAME: &'static str;
    /// What the request carries.
    type Request;
    /// What the answer carries.
    type Response;
    /// The request's body element.
    fn build_request(req: &Self::Request) -> String;
    /// Reads the request from the body element; the caller has not checked
    /// its name (see [`expect_request`], which every implementation calls).
    fn parse_request(body: &Node) -> Result<Self::Request, Error>;
    /// The answer's body element.
    fn build_response(resp: &Self::Response) -> String;
    /// Reads the answer from the body element.
    fn parse_response(body: &Node) -> Result<Self::Response, Error>;
}

/// Whether `name` is the request of operation `O`.
pub fn is_request<O: Operation>(name: &QName) -> bool {
    name.is(O::NS, O::NAME)
}

/// Whether `name` is the answer of operation `O` (read by local name: an
/// answer's namespace is the camera's to get right, not ours to refuse).
pub fn is_response<O: Operation>(name: &QName) -> bool {
    name.local.len() == O::NAME.len() + "Response".len()
        && name.local.starts_with(O::NAME)
        && name.local.ends_with("Response")
}

fn got(body: &Node) -> String {
    format!("{{{}}}{}", body.name.ns.as_deref().unwrap_or(""), body.name.local)
}

/// `Ok` when `body` is the request of `O`.
pub fn expect_request<O: Operation>(body: &Node) -> Result<(), Error> {
    if is_request::<O>(&body.name) { Ok(()) } else { Err(Error::WrongOperation { expected: O::NAME, got: got(body) }) }
}

/// `Ok` when `body` is the answer of `O`.
pub fn expect_response<O: Operation>(body: &Node) -> Result<(), Error> {
    if is_response::<O>(&body.name) {
        Ok(())
    } else {
        Err(Error::WrongOperation { expected: "the Response of the operation", got: got(body) })
    }
}

/// A whole request envelope for `O` in `version`, with no header.
pub fn request_envelope<O: Operation>(version: Version, req: &O::Request) -> String {
    EnvelopeBuilder::new(version).body_fragment(O::build_request(req)).build()
}

/// A whole answer envelope for `O` in `version`.
pub fn response_envelope<O: Operation>(version: Version, resp: &O::Response) -> String {
    EnvelopeBuilder::new(version).body_fragment(O::build_response(resp)).build()
}

/// Opens the root element `local` of namespace `ns` with its fixed prefix,
/// declaring that prefix and `tt` (every typed body uses both), and returns
/// the prefix. Close the element with `Writer::close(prefix, local)`.
pub fn open_root(w: &mut Writer, ns_uri: &str, local: &str) -> &'static str {
    let prefix = prefix_for(ns_uri).unwrap_or("");
    let decl = format!("xmlns:{prefix}");
    if ns_uri == ns::TT {
        w.open(prefix, local, &[(&decl, ns_uri)]);
    } else {
        w.open(prefix, local, &[(&decl, ns_uri), ("xmlns:tt", ns::TT)]);
    }
    prefix
}

/// The whole body element `local` of namespace `ns_uri`: opens it with
/// [`open_root`], lets `f` write the children (given the element's prefix)
/// and closes it.
pub fn body(ns_uri: &str, local: &str, f: impl FnOnce(&mut Writer, &'static str)) -> String {
    let mut w = Writer::new();
    let prefix = open_root(&mut w, ns_uri, local);
    f(&mut w, prefix);
    w.close(prefix, local);
    w.finish()
}

/// The body of a request with no parameters.
pub fn empty_request(ns_uri: &str, name: &str) -> String {
    body(ns_uri, name, |_, _| {})
}

/// The answer of an operation that carries nothing back.
pub fn empty_response(ns_uri: &str, name: &str) -> String {
    body(ns_uri, &format!("{name}Response"), |_, _| {})
}

/// The trimmed, non-empty text of the child `local` of `node`.
pub fn required_text(node: &Node, local: &'static str) -> Result<String, Error> {
    crate::value::NodeExt::kid_text(node, local).map(str::to_string).ok_or(Error::Missing(local))
}

/// In an `Operation` impl whose answer is `()`: `build_response` and
/// `parse_response`.
macro_rules! unit_response {
    () => {
        fn build_response(_: &()) -> String {
            crate::op::empty_response(Self::NS, Self::NAME)
        }

        fn parse_response(b: &crate::tree::Node) -> Result<(), crate::value::Error> {
            crate::op::expect_response::<Self>(b)
        }
    };
}
pub(crate) use unit_response;

/// In an `Operation` impl whose request is one element of text (a token):
/// `build_request` and `parse_request`.
macro_rules! text_request {
    ($element:literal) => {
        fn build_request(req: &String) -> String {
            crate::op::body(Self::NS, Self::NAME, |w, p| {
                w.element(p, $element, &[], req);
            })
        }

        fn parse_request(b: &crate::tree::Node) -> Result<String, crate::value::Error> {
            crate::op::expect_request::<Self>(b)?;
            crate::op::required_text(b, $element)
        }
    };
}
pub(crate) use text_request;

/// In an `Operation` impl whose request is `()`: `build_request` and
/// `parse_request`.
macro_rules! unit_request {
    () => {
        fn build_request(_: &()) -> String {
            crate::op::empty_request(Self::NS, Self::NAME)
        }

        fn parse_request(b: &crate::tree::Node) -> Result<(), crate::value::Error> {
            crate::op::expect_request::<Self>(b)
        }
    };
}
pub(crate) use unit_request;
