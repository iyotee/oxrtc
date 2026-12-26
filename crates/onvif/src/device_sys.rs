//! Device service messages (F18 OVA3), part three: the system. Scopes and
//! the discovery mode (what WS-Discovery announces), the users, the clock,
//! the endpoint reference, the WSDL address, the capabilities flags and the
//! reboot. The clock is in [`crate::device_time`].

use crate::op::{Operation, body, expect_request, expect_response, unit_request};
use crate::svc_caps::service_capabilities_op;
use crate::tree::Node;
use crate::value::{Error, MAX_ENTRIES, MAX_SCOPES, NodeExt, clean_uri, limited};
use crate::writer::{Writer, ns};

service_capabilities_op!(
    /// `GetServiceCapabilities` of the Device service.
    GetServiceCapabilities,
    ns::TDS
);

/// One scope of the device.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scope {
    /// `Fixed` (the device's own) rather than `Configurable`.
    pub fixed: bool,
    /// The scope's URI (`onvif://www.onvif.org/name/cam`).
    pub item: String,
}

/// The scopes of one answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopeList {
    /// At most [`MAX_SCOPES`] of them.
    pub scopes: Vec<Scope>,
    /// Whether the answer held more.
    pub truncated: bool,
}

/// Whether the device answers WS-Discovery probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscoveryMode {
    /// `Discoverable`.
    #[default]
    Discoverable,
    /// `NonDiscoverable`.
    NonDiscoverable,
}

impl DiscoveryMode {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            DiscoveryMode::Discoverable => "Discoverable",
            DiscoveryMode::NonDiscoverable => "NonDiscoverable",
        }
    }

    fn parse(text: &str) -> Option<DiscoveryMode> {
        [DiscoveryMode::Discoverable, DiscoveryMode::NonDiscoverable]
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(text.trim()))
    }
}

/// One user of `GetUsers`; the password is never part of an answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct User {
    /// The user name.
    pub username: String,
    /// `Administrator`, `Operator`, `User`, `Anonymous` or `Extended`.
    pub level: String,
}

fn parse_scopes(b: &Node) -> ScopeList {
    let parse = |n: &Node| Scope {
        fixed: n.kid_text("ScopeDef").is_some_and(|d| d.eq_ignore_ascii_case("Fixed")),
        item: n.kid_text("ScopeItem").unwrap_or_default().to_string(),
    };
    let (scopes, truncated) = limited(b.kids("Scopes").map(parse).filter(|s| !s.item.is_empty()), MAX_SCOPES);
    ScopeList { scopes, truncated }
}

fn items(b: &Node, local: &str) -> Vec<String> {
    limited(b.kids(local).map(|n| n.text_of().to_string()).filter(|s| !s.is_empty()), MAX_SCOPES).0
}

fn write_items<'a>(local: &'a str, items: &'a [String]) -> impl FnOnce(&mut Writer, &'static str) + 'a {
    move |w, p| {
        for i in items {
            w.element(p, local, &[], i);
        }
    }
}

/// `GetScopes`.
pub struct GetScopes;

impl Operation for GetScopes {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetScopes";
    type Request = ();
    type Response = ScopeList;
    unit_request!();

    fn build_response(r: &ScopeList) -> String {
        body(Self::NS, "GetScopesResponse", |w, p| {
            for s in &r.scopes {
                w.open(p, "Scopes", &[]);
                w.element("tt", "ScopeDef", &[], if s.fixed { "Fixed" } else { "Configurable" });
                w.element("tt", "ScopeItem", &[], &s.item);
                w.close(p, "Scopes");
            }
        })
    }

    fn parse_response(b: &Node) -> Result<ScopeList, Error> {
        expect_response::<Self>(b)?;
        Ok(parse_scopes(b))
    }
}

macro_rules! scope_items_op {
    ($name:ident, $doc:literal, $resp:literal, $item:literal) => {
        #[doc = $doc]
        pub struct $name;

        impl Operation for $name {
            const NS: &'static str = ns::TDS;
            const NAME: &'static str = stringify!($name);
            type Request = Vec<String>;
            type Response = ();

            fn build_request(r: &Vec<String>) -> String {
                body(Self::NS, Self::NAME, |w, p| write_items($item, r)(w, p))
            }

            fn parse_request(b: &Node) -> Result<Vec<String>, Error> {
                expect_request::<Self>(b)?;
                Ok(items(b, $item))
            }

            fn build_response(_: &()) -> String {
                body(Self::NS, $resp, |_, _| {})
            }

            fn parse_response(b: &Node) -> Result<(), Error> {
                expect_response::<Self>(b)
            }
        }
    };
}

scope_items_op!(AddScopes, "`AddScopes`: adds configurable scopes (`ScopeItem`s).", "AddScopesResponse", "ScopeItem");
scope_items_op!(SetScopes, "`SetScopes`: replaces the configurable scopes (`Scopes`).", "SetScopesResponse", "Scopes");

/// `RemoveScopes`: the request is the scopes to remove, the answer those removed.
pub struct RemoveScopes;

impl Operation for RemoveScopes {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "RemoveScopes";
    type Request = Vec<String>;
    type Response = Vec<String>;

    fn build_request(r: &Vec<String>) -> String {
        body(Self::NS, Self::NAME, |w, p| write_items("ScopeItem", r)(w, p))
    }

    fn parse_request(b: &Node) -> Result<Vec<String>, Error> {
        expect_request::<Self>(b)?;
        Ok(items(b, "ScopeItem"))
    }

    fn build_response(r: &Vec<String>) -> String {
        body(Self::NS, "RemoveScopesResponse", |w, p| write_items("ScopeItem", r)(w, p))
    }

    fn parse_response(b: &Node) -> Result<Vec<String>, Error> {
        expect_response::<Self>(b)?;
        Ok(items(b, "ScopeItem"))
    }
}

/// `GetDiscoveryMode`.
pub struct GetDiscoveryMode;

impl Operation for GetDiscoveryMode {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetDiscoveryMode";
    type Request = ();
    type Response = DiscoveryMode;
    unit_request!();

    fn build_response(r: &DiscoveryMode) -> String {
        body(Self::NS, "GetDiscoveryModeResponse", |w, p| {
            w.element(p, "DiscoveryMode", &[], r.as_str());
        })
    }

    fn parse_response(b: &Node) -> Result<DiscoveryMode, Error> {
        expect_response::<Self>(b)?;
        let t = b.kid_text("DiscoveryMode").ok_or(Error::Missing("DiscoveryMode"))?;
        DiscoveryMode::parse(t).ok_or_else(|| Error::invalid("DiscoveryMode", t))
    }
}

/// `SetDiscoveryMode`.
pub struct SetDiscoveryMode;

impl Operation for SetDiscoveryMode {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "SetDiscoveryMode";
    type Request = DiscoveryMode;
    type Response = ();

    fn build_request(r: &DiscoveryMode) -> String {
        body(Self::NS, Self::NAME, |w, p| {
            w.element(p, "DiscoveryMode", &[], r.as_str());
        })
    }

    fn parse_request(b: &Node) -> Result<DiscoveryMode, Error> {
        expect_request::<Self>(b)?;
        let t = b.kid_text("DiscoveryMode").ok_or(Error::Missing("DiscoveryMode"))?;
        DiscoveryMode::parse(t).ok_or_else(|| Error::invalid("DiscoveryMode", t))
    }

    fn build_response(_: &()) -> String {
        body(Self::NS, "SetDiscoveryModeResponse", |_, _| {})
    }

    fn parse_response(b: &Node) -> Result<(), Error> {
        expect_response::<Self>(b)
    }
}

/// `GetEndpointReference`: the device's GUID (the WS-Addressing address it
/// announces itself with).
pub struct GetEndpointReference;

impl Operation for GetEndpointReference {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetEndpointReference";
    type Request = ();
    type Response = String;
    unit_request!();

    fn build_response(r: &String) -> String {
        body(Self::NS, "GetEndpointReferenceResponse", |w, p| {
            w.element(p, "GUID", &[], r);
        })
    }

    fn parse_response(b: &Node) -> Result<String, Error> {
        expect_response::<Self>(b)?;
        b.kid_text("GUID").map(str::to_string).ok_or(Error::Missing("GUID"))
    }
}

/// `GetWsdlUrl`.
pub struct GetWsdlUrl;

impl Operation for GetWsdlUrl {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetWsdlUrl";
    type Request = ();
    type Response = String;
    unit_request!();

    fn build_response(r: &String) -> String {
        body(Self::NS, "GetWsdlUrlResponse", |w, p| {
            w.element(p, "WsdlUrl", &[], r);
        })
    }

    fn parse_response(b: &Node) -> Result<String, Error> {
        expect_response::<Self>(b)?;
        b.kid_text("WsdlUrl").map(clean_uri).ok_or(Error::Missing("WsdlUrl"))
    }
}

/// `GetUsers`.
pub struct GetUsers;

impl Operation for GetUsers {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetUsers";
    type Request = ();
    type Response = Vec<User>;
    unit_request!();

    fn build_response(r: &Vec<User>) -> String {
        body(Self::NS, "GetUsersResponse", |w, p| {
            for u in r {
                w.open(p, "User", &[]);
                w.element("tt", "Username", &[], &u.username);
                w.element("tt", "UserLevel", &[], &u.level);
                w.close(p, "User");
            }
        })
    }

    fn parse_response(b: &Node) -> Result<Vec<User>, Error> {
        expect_response::<Self>(b)?;
        let user = |n: &Node| User {
            username: n.kid_text("Username").unwrap_or_default().to_string(),
            level: n.kid_text("UserLevel").unwrap_or_default().to_string(),
        };
        Ok(limited(b.kids("User").map(user), MAX_ENTRIES).0)
    }
}

/// `SystemReboot`: the answer is the message the device gives.
pub struct SystemReboot;

impl Operation for SystemReboot {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "SystemReboot";
    type Request = ();
    type Response = String;
    unit_request!();

    fn build_response(r: &String) -> String {
        body(Self::NS, "SystemRebootResponse", |w, p| {
            w.element(p, "Message", &[], r);
        })
    }

    fn parse_response(b: &Node) -> Result<String, Error> {
        expect_response::<Self>(b)?;
        Ok(b.kid_text("Message").unwrap_or_default().to_string())
    }
}
