//! Device service messages (F18 OVA3), part one: `GetDeviceInformation`,
//! `GetServices` and `GetCapabilities`, the three a client reads to learn
//! what a camera is and where its other services are. The rest of the
//! Device service is in `device_net` and `device_sys` (next step).

use crate::op::{Operation, expect_request, expect_response, open_root};
use crate::tree::Node;
use crate::value::{Error, MAX_SERVICES, NodeExt, bool_text, clean_uri, is_name, limited, parse_bool, parse_u32};
use crate::writer::{Writer, ns, prefix_for};

/// What `GetDeviceInformation` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceInfo {
    /// The maker.
    pub manufacturer: String,
    /// The model.
    pub model: String,
    /// The firmware version.
    pub firmware_version: String,
    /// The serial number.
    pub serial_number: String,
    /// The hardware id.
    pub hardware_id: String,
}

/// One service of a `GetServices` answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Service {
    /// The service's namespace (`http://www.onvif.org/ver10/media/wsdl`).
    pub namespace: String,
    /// Where to call it, cleaned ([`clean_uri`]).
    pub xaddr: String,
    /// The version it implements, `(major, minor)`.
    pub version: Option<(u32, u32)>,
    /// The attributes of its `Capabilities` element, when the answer asked
    /// for them (`IncludeCapability`).
    pub capabilities: Vec<(String, String)>,
}

/// The services of one answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServiceList {
    /// At most [`MAX_SERVICES`] of them.
    pub services: Vec<Service>,
    /// Whether the answer held more.
    pub truncated: bool,
}

impl ServiceList {
    /// The address of the service in `namespace`.
    pub fn xaddr(&self, namespace: &str) -> Option<&str> {
        self.services.iter().find(|s| s.namespace == namespace).map(|s| s.xaddr.as_str())
    }
}

/// What `GetCapabilities` answers: the address of each category, as ver10
/// of the Device service names them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Capabilities {
    /// Analytics service.
    pub analytics: Option<String>,
    /// Device service.
    pub device: Option<String>,
    /// Events service.
    pub events: Option<String>,
    /// Imaging service.
    pub imaging: Option<String>,
    /// Media service.
    pub media: Option<String>,
    /// PTZ service.
    pub ptz: Option<String>,
    /// The services under `Extension` (`DeviceIO`, `Recording`, `Search`,
    /// `Replay`, `Receiver`...), as `(name, xaddr)`, at any nesting.
    pub extensions: Vec<(String, String)>,
    /// `RTPMulticast` of the Media streaming capabilities.
    pub rtp_multicast: Option<bool>,
    /// `RTP_TCP`.
    pub rtp_tcp: Option<bool>,
    /// `RTP_RTSP_TCP`.
    pub rtp_rtsp_tcp: Option<bool>,
    /// `WSPullPointSupport` of the Events capabilities.
    pub pull_point: Option<bool>,
}

fn text_child(w: &mut Writer, local: &str, text: &str) {
    w.element("tds", local, &[], text);
}

/// `GetDeviceInformation`.
pub struct GetDeviceInformation;

impl Operation for GetDeviceInformation {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetDeviceInformation";
    type Request = ();
    type Response = DeviceInfo;

    fn build_request(_: &()) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        w.close("tds", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<(), Error> {
        expect_request::<Self>(body)
    }

    fn build_response(r: &DeviceInfo) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetDeviceInformationResponse");
        text_child(&mut w, "Manufacturer", &r.manufacturer);
        text_child(&mut w, "Model", &r.model);
        text_child(&mut w, "FirmwareVersion", &r.firmware_version);
        text_child(&mut w, "SerialNumber", &r.serial_number);
        text_child(&mut w, "HardwareId", &r.hardware_id);
        w.close("tds", "GetDeviceInformationResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<DeviceInfo, Error> {
        expect_response::<Self>(body)?;
        let get = |k: &str| body.kid_text(k).unwrap_or_default().to_string();
        Ok(DeviceInfo {
            manufacturer: get("Manufacturer"),
            model: get("Model"),
            firmware_version: get("FirmwareVersion"),
            serial_number: get("SerialNumber"),
            hardware_id: get("HardwareId"),
        })
    }
}

fn parse_service(node: &Node) -> Service {
    let caps_el = node.kid("Capabilities");
    let attrs_of = |n: &Node| n.attrs.iter().map(|(q, v)| (q.local.clone(), v.clone())).collect::<Vec<_>>();
    let capabilities = caps_el.map(|c| c.children.first().map_or_else(|| attrs_of(c), attrs_of)).unwrap_or_default();
    Service {
        namespace: node.kid_text("Namespace").unwrap_or_default().to_string(),
        xaddr: node.kid_text("XAddr").map(clean_uri).unwrap_or_default(),
        version: node.kid("Version").and_then(parse_version),
        capabilities,
    }
}

fn write_service(w: &mut Writer, s: &Service) {
    w.open("tds", "Service", &[]);
    text_child(w, "Namespace", &s.namespace);
    text_child(w, "XAddr", &s.xaddr);
    if !s.capabilities.is_empty() {
        w.open("tds", "Capabilities", &[]);
        let known = prefix_for(&s.namespace);
        let prefix = known.unwrap_or("svc");
        let decl = format!("xmlns:{prefix}");
        let mut attrs: Vec<(&str, &str)> = Vec::new();
        attrs.push((&decl, &s.namespace));
        attrs.extend(s.capabilities.iter().filter(|(k, _)| is_name(k)).map(|(k, v)| (k.as_str(), v.as_str())));
        w.element(prefix, "Capabilities", &attrs, "");
        w.close("tds", "Capabilities");
    }
    if let Some((major, minor)) = s.version {
        w.open("tds", "Version", &[]);
        w.element("tt", "Major", &[], &major.to_string());
        w.element("tt", "Minor", &[], &minor.to_string());
        w.close("tds", "Version");
    }
    w.close("tds", "Service");
}

/// `GetServices`: the request is `IncludeCapability`.
pub struct GetServices;

impl Operation for GetServices {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetServices";
    type Request = bool;
    type Response = ServiceList;

    fn build_request(include_capability: &bool) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        text_child(&mut w, "IncludeCapability", bool_text(*include_capability));
        w.close("tds", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<bool, Error> {
        expect_request::<Self>(body)?;
        Ok(body.kid_bool("IncludeCapability").unwrap_or(false))
    }

    fn build_response(r: &ServiceList) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetServicesResponse");
        for s in &r.services {
            write_service(&mut w, s);
        }
        w.close("tds", "GetServicesResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<ServiceList, Error> {
        expect_response::<Self>(body)?;
        let (services, truncated) = limited(body.kids("Service").map(parse_service), MAX_SERVICES);
        Ok(ServiceList { services, truncated })
    }
}

fn xaddr_of(node: &Node, name: &str) -> Option<String> {
    node.kid(name).and_then(|n| n.kid_text("XAddr")).map(clean_uri).filter(|x| !x.is_empty())
}

/// Every `(name, xaddr)` found in `ext`'s children, and in the `Extension`
/// elements nested inside it (up to a few levels: cameras nest them).
fn collect_extensions(ext: &Node, depth: usize, out: &mut Vec<(String, String)>) {
    for child in &ext.children {
        if child.name.local == "Extension" {
            if depth < 4 {
                collect_extensions(child, depth + 1, out);
            }
        } else if let Some(x) = child.kid_text("XAddr")
            && out.len() < MAX_SERVICES
        {
            out.push((child.name.local.clone(), clean_uri(x)));
        }
    }
}

fn parse_capabilities(body: &Node) -> Result<Capabilities, Error> {
    let caps = body.kid("Capabilities").ok_or(Error::Missing("Capabilities"))?;
    let streaming = caps.path(&["Media", "StreamingCapabilities"]);
    let mut extensions = Vec::new();
    if let Some(ext) = caps.kid("Extension") {
        collect_extensions(ext, 0, &mut extensions);
    }
    Ok(Capabilities {
        analytics: xaddr_of(caps, "Analytics"),
        device: xaddr_of(caps, "Device"),
        events: xaddr_of(caps, "Events"),
        imaging: xaddr_of(caps, "Imaging"),
        media: xaddr_of(caps, "Media"),
        ptz: xaddr_of(caps, "PTZ"),
        extensions,
        rtp_multicast: streaming.and_then(|s| s.kid_bool("RTPMulticast")),
        rtp_tcp: streaming.and_then(|s| s.kid_bool("RTP_TCP")),
        rtp_rtsp_tcp: streaming.and_then(|s| s.kid_bool("RTP_RTSP_TCP")),
        pull_point: caps.kid("Events").and_then(|e| e.kid_text("WSPullPointSupport")).and_then(parse_bool),
    })
}

/// `GetCapabilities`: the request is the categories wanted (`All`,
/// `Analytics`, `Device`, `Events`, `Imaging`, `Media`, `PTZ`); empty means all.
pub struct GetCapabilities;

impl Operation for GetCapabilities {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetCapabilities";
    type Request = Vec<String>;
    type Response = Capabilities;

    fn build_request(categories: &Vec<String>) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        for c in categories {
            text_child(&mut w, "Category", c);
        }
        w.close("tds", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<Vec<String>, Error> {
        expect_request::<Self>(body)?;
        Ok(body.kids("Category").map(|c| c.text_of().to_string()).filter(|c| !c.is_empty()).take(16).collect())
    }

    fn build_response(c: &Capabilities) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetCapabilitiesResponse");
        w.open("tds", "Capabilities", &[]);
        let simple = |w: &mut Writer, name: &str, x: &Option<String>, extra: &dyn Fn(&mut Writer)| {
            if let Some(x) = x {
                w.open("tt", name, &[]);
                w.element("tt", "XAddr", &[], x);
                extra(w);
                w.close("tt", name);
            }
        };
        simple(&mut w, "Analytics", &c.analytics, &|w| {
            w.element("tt", "RuleSupport", &[], "false");
            w.element("tt", "AnalyticsModuleSupport", &[], "false");
        });
        simple(&mut w, "Device", &c.device, &|_| {});
        simple(&mut w, "Events", &c.events, &|w| {
            w.element("tt", "WSSubscriptionPolicySupport", &[], "false");
            w.element("tt", "WSPullPointSupport", &[], bool_text(c.pull_point.unwrap_or(false)));
            w.element("tt", "WSPausableSubscriptionManagerInterfaceSupport", &[], "false");
        });
        simple(&mut w, "Imaging", &c.imaging, &|_| {});
        simple(&mut w, "Media", &c.media, &|w| {
            w.open("tt", "StreamingCapabilities", &[]);
            w.element("tt", "RTPMulticast", &[], bool_text(c.rtp_multicast.unwrap_or(false)));
            w.element("tt", "RTP_TCP", &[], bool_text(c.rtp_tcp.unwrap_or(false)));
            w.element("tt", "RTP_RTSP_TCP", &[], bool_text(c.rtp_rtsp_tcp.unwrap_or(true)));
            w.close("tt", "StreamingCapabilities");
        });
        simple(&mut w, "PTZ", &c.ptz, &|_| {});
        if !c.extensions.is_empty() {
            w.open("tt", "Extension", &[]);
            for (name, xaddr) in c.extensions.iter().filter(|(n, _)| is_name(n)) {
                w.open("tt", name, &[]);
                w.element("tt", "XAddr", &[], xaddr);
                w.close("tt", name);
            }
            w.close("tt", "Extension");
        }
        w.close("tds", "Capabilities");
        w.close("tds", "GetCapabilitiesResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<Capabilities, Error> {
        expect_response::<Self>(body)?;
        parse_capabilities(body)
    }
}

/// The version number of a `Version` element: `(major, minor)`.
pub fn parse_version(node: &Node) -> Option<(u32, u32)> {
    Some((node.kid_text("Major").and_then(parse_u32)?, node.kid_text("Minor").and_then(parse_u32)?))
}
