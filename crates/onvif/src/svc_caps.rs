//! `GetServiceCapabilities` of the Device, Media and Media2 services (F18
//! OVA3). Every ONVIF service answers it with a `Capabilities` element whose
//! attributes are flags (`SnapshotUri="true"`) and whose children are groups
//! of flags (`StreamingCapabilities`, `Network`, `Security`...). The shape is
//! the same in every service, so it is one model; each service's operation
//! is a unit struct made by the `service_capabilities_op` macro.

use crate::tree::Node;
use crate::value::{Error, MAX_ENTRIES, is_name, limited};
use crate::writer::Writer;

/// The flags of one service.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServiceCaps {
    /// The attributes of the `Capabilities` element itself.
    pub attrs: Vec<(String, String)>,
    /// The child groups, each with its own attributes.
    pub groups: Vec<(String, Vec<(String, String)>)>,
}

impl ServiceCaps {
    /// The value of the flag `name` of the element itself.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// The value of the flag `name` of the group `group`.
    pub fn group_attr(&self, group: &str, name: &str) -> Option<&str> {
        let (_, attrs) = self.groups.iter().find(|(g, _)| g == group)?;
        attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

fn attrs_of(n: &Node) -> Vec<(String, String)> {
    limited(n.attrs.iter().map(|(q, v)| (q.local.clone(), v.clone())), MAX_ENTRIES).0
}

/// Reads the `Capabilities` element of an answer's body.
pub fn parse_service_caps(body: &Node) -> Result<ServiceCaps, Error> {
    let caps = body.children.iter().find(|c| c.name.local == "Capabilities").ok_or(Error::Missing("Capabilities"))?;
    let groups = limited(caps.children.iter().map(|g| (g.name.local.clone(), attrs_of(g))), MAX_ENTRIES).0;
    Ok(ServiceCaps { attrs: attrs_of(caps), groups })
}

/// Writes `caps` as `<prefix:Capabilities>`.
pub fn write_service_caps(w: &mut Writer, prefix: &str, caps: &ServiceCaps) {
    let attrs: Vec<(&str, &str)> =
        caps.attrs.iter().filter(|(k, _)| is_name(k)).map(|(k, v)| (k.as_str(), v.as_str())).collect();
    w.open(prefix, "Capabilities", &attrs);
    for (group, flags) in caps.groups.iter().filter(|(g, _)| is_name(g)) {
        let flags: Vec<(&str, &str)> =
            flags.iter().filter(|(k, _)| is_name(k)).map(|(k, v)| (k.as_str(), v.as_str())).collect();
        w.element(prefix, group, &flags, "");
    }
    w.close(prefix, "Capabilities");
}

/// Declares the `GetServiceCapabilities` operation of one service.
macro_rules! service_capabilities_op {
    ($(#[$doc:meta])* $name:ident, $ns:expr) => {
        $(#[$doc])*
        pub struct $name;

        impl crate::op::Operation for $name {
            const NS: &'static str = $ns;
            const NAME: &'static str = "GetServiceCapabilities";
            type Request = ();
            type Response = crate::svc_caps::ServiceCaps;
            crate::op::unit_request!();

            fn build_response(r: &crate::svc_caps::ServiceCaps) -> String {
                crate::op::body(Self::NS, "GetServiceCapabilitiesResponse", |w, p| crate::svc_caps::write_service_caps(w, p, r))
            }

            fn parse_response(b: &crate::tree::Node) -> Result<crate::svc_caps::ServiceCaps, crate::value::Error> {
                crate::op::expect_response::<Self>(b)?;
                crate::svc_caps::parse_service_caps(b)
            }
        }
    };
}
pub(crate) use service_capabilities_op;
