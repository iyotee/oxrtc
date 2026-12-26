//! The Device service's operations (F18 OVC1): what this server really runs,
//! answered from the typed messages of `oxrtc-onvif`.
//!
//! The device runs only the Device service in this step; the Media, Imaging,
//! Events and PTZ services join `GetServices` and `GetCapabilities` as the
//! steps that build them land, so nothing is advertised that does not answer.

use std::fmt::Write;
use std::sync::PoisonError;

use oxrtc_onvif::clock::{DateTime, SystemDateTime, posix_tz};
use oxrtc_onvif::device::{
    Capabilities, DeviceInfo, GetCapabilities, GetDeviceInformation, GetServices, Service, ServiceList,
};
use oxrtc_onvif::device_net::{
    Dns, GetDns, GetHostname, GetNetworkDefaultGateway, GetNetworkProtocols, GetNtp, Hostname, NetworkProtocol, Ntp,
};
use oxrtc_onvif::device_sys::{
    GetDiscoveryMode, GetEndpointReference, GetScopes, GetServiceCapabilities, GetUsers, GetWsdlUrl, Scope, ScopeList,
    SetDiscoveryMode, User,
};
use oxrtc_onvif::device_time::{GetSystemDateAndTime, SetSystemDateAndTime};
use oxrtc_onvif::fault::{Fault, Side, subcode};
use oxrtc_onvif::op::Operation;
use oxrtc_onvif::soap::Envelope;
use oxrtc_onvif::svc_caps::ServiceCaps;
use oxrtc_onvif::value::Error;
use oxrtc_onvif::writer::ns;
use sha2::{Digest, Sha256};

use crate::service::{DeviceService, Request, fault};

/// The version of the Device service the answers claim, `(major, minor)`.
const DEVICE_VERSION: (u32, u32) = (2, 60);
/// The path the Device service is advertised at.
pub const DEVICE_PATH: &str = "/onvif/device_service";
/// What `GetWsdlUrl` answers: where the specification publishes it.
const WSDL_URL: &str = "https://www.onvif.org/ver10/device/wsdl/devicemgmt.wsdl";

fn invalid(error: Error) -> Fault {
    fault(Side::Sender, subcode::INVALID_ARG_VAL, &format!("The request could not be read: {error}"))
}

fn unsupported(operation: &str) -> Fault {
    let shown: String = operation.chars().filter(|c| c.is_ascii_alphanumeric()).take(64).collect();
    fault(Side::Sender, subcode::ACTION_NOT_SUPPORTED, &format!("Optional action not implemented: {shown}"))
}

/// `name` and `port` of a `Host` value: `name`, `name:port`, `1.2.3.4:port`
/// or `[::1]:port`, ASCII, short; `None` for anything else.
fn split_host(host: &str) -> Option<(&str, Option<&str>)> {
    if host.is_empty() || host.len() > 255 {
        return None;
    }
    let (name, port, name_ok) = if let Some(rest) = host.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']')?;
        let port = if tail.is_empty() { None } else { Some(tail.strip_prefix(':')?) };
        let ok = addr.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'%' | b'-' | b'_'));
        (addr, port, ok)
    } else {
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        };
        let ok = name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        (name, port, ok)
    };
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    (!name.is_empty() && name_ok && port_ok).then_some((name, port))
}

/// Whether `host` may be written into an answer: what a `Host` header
/// carries, and nothing else (go2rtc writes `r.Host` into its XML as it came).
pub fn valid_host(host: &str) -> bool {
    split_host(host).is_some()
}

/// A scope's text with everything outside `A-Za-z0-9._-` percent-encoded.
fn scope_text(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A stable `urn:uuid:` from `seed` (the serial): the first 128 bits of its
/// SHA-256 with the version and variant bits of a name-based UUID.
pub fn uuid_urn(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let mut b = [0u8; 16];
    for (dst, src) in b.iter_mut().zip(digest.iter()) {
        *dst = *src;
    }
    if let Some(x) = b.get_mut(6) {
        *x = (*x & 0x0f) | 0x50;
    }
    if let Some(x) = b.get_mut(8) {
        *x = (*x & 0x3f) | 0x80;
    }
    let hex = b.iter().fold(String::new(), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    });
    let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default().to_string();
    format!("urn:uuid:{}-{}-{}-{}-{}", part(0, 8), part(8, 12), part(12, 16), part(16, 20), part(20, 32))
}

/// A serial that follows its seed (the host's name and the configuration's
/// path), not the address the device is reached at: twelve hexadecimal digits
/// of its SHA-256.
pub fn derived_serial(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    digest.iter().take(6).fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02X}");
        s
    })
}

impl DeviceService {
    /// `scheme://host[:port]` the services are advertised under: `onvif.host`,
    /// else the `Host` the caller used when it is valid, else the address it
    /// arrived on.
    pub fn base_url(&self, request: &Request) -> String {
        let scheme = if request.secure { "https" } else { "http" };
        let local_port = request.local.map(|a| a.port());
        let host = if let Some(configured) = self.settings.host.as_deref().filter(|h| valid_host(h)) {
            match (split_host(configured), local_port) {
                (Some((_, None)), Some(port)) => format!("{configured}:{port}"),
                _ => configured.to_string(),
            }
        } else if let Some(h) = request.header("host").filter(|h| valid_host(h)) {
            h.to_string()
        } else if let Some(a) = request.local {
            a.to_string()
        } else {
            "127.0.0.1".to_string()
        };
        format!("{scheme}://{host}")
    }

    fn scopes(&self) -> ScopeList {
        let id = &self.settings.identity;
        let mut items = vec![
            "onvif://www.onvif.org/type/NetworkVideoTransmitter".to_string(),
            format!("onvif://www.onvif.org/name/{}", scope_text(&id.name)),
            format!("onvif://www.onvif.org/hardware/{}", scope_text(&id.hardware_id)),
        ];
        if let Some(location) = &id.location {
            items.push(format!("onvif://www.onvif.org/location/{}", scope_text(location)));
        }
        let fixed = items.len();
        items.extend(self.settings.scopes.iter().filter(|s| s.len() <= 256 && s.is_ascii()).cloned());
        let scopes = items.into_iter().enumerate().map(|(i, item)| Scope { fixed: i < fixed, item }).collect();
        ScopeList { scopes, truncated: false }
    }

    fn system_time(&self) -> SystemDateTime {
        let now = DateTime::from_unix(self.clock.now());
        SystemDateTime {
            date_time_type: Some("Manual".to_string()),
            daylight_savings: false,
            tz: Some(posix_tz(0)),
            utc: Some(now),
            local: Some(now),
        }
    }

    fn device_caps() -> ServiceCaps {
        let flags = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
        ServiceCaps {
            attrs: Vec::new(),
            groups: vec![
                (
                    "Network".to_string(),
                    flags(&[("IPFilter", "false"), ("ZeroConfiguration", "false"), ("DynDNS", "false")]),
                ),
                (
                    "Security".to_string(),
                    flags(&[("UsernameToken", "true"), ("HttpDigest", "true"), ("TLS1.2", "false")]),
                ),
                (
                    "System".to_string(),
                    flags(&[
                        ("DiscoveryResolve", "false"),
                        ("DiscoveryBye", "false"),
                        ("RemoteDiscovery", "false"),
                        ("SystemBackup", "false"),
                        ("SystemLogging", "false"),
                        ("FirmwareUpgrade", "false"),
                    ]),
                ),
            ],
        }
    }

    /// The body element answering `envelope`'s operation.
    pub(crate) fn dispatch(&self, request: &Request, envelope: &Envelope) -> Result<String, Fault> {
        let name = &envelope.operation;
        if name.ns.as_deref() != Some(ns::TDS) {
            return Err(unsupported(&name.local));
        }
        let body = &envelope.body;
        let id = &self.settings.identity;
        let device_xaddr = format!("{}{DEVICE_PATH}", self.base_url(request));
        match name.local.as_str() {
            "GetDeviceInformation" => {
                GetDeviceInformation::parse_request(body).map_err(invalid)?;
                Ok(GetDeviceInformation::build_response(&DeviceInfo {
                    manufacturer: id.manufacturer.clone(),
                    model: id.model.clone(),
                    firmware_version: id.firmware.clone(),
                    serial_number: id.serial.clone(),
                    hardware_id: id.hardware_id.clone(),
                }))
            }
            "GetServices" => {
                let _include_capability = GetServices::parse_request(body).map_err(invalid)?;
                Ok(GetServices::build_response(&ServiceList {
                    services: vec![Service {
                        namespace: ns::TDS.to_string(),
                        xaddr: device_xaddr,
                        version: Some(DEVICE_VERSION),
                        capabilities: Vec::new(),
                    }],
                    truncated: false,
                }))
            }
            "GetServiceCapabilities" => {
                GetServiceCapabilities::parse_request(body).map_err(invalid)?;
                Ok(GetServiceCapabilities::build_response(&Self::device_caps()))
            }
            "GetCapabilities" => {
                GetCapabilities::parse_request(body).map_err(invalid)?;
                Ok(GetCapabilities::build_response(&Capabilities {
                    device: Some(device_xaddr),
                    ..Capabilities::default()
                }))
            }
            "GetSystemDateAndTime" => {
                GetSystemDateAndTime::parse_request(body).map_err(invalid)?;
                Ok(GetSystemDateAndTime::build_response(&self.system_time()))
            }
            // Answered and never applied: oxrtc does not set the host's clock,
            // and Home Assistant calls this when it finds a skew.
            "SetSystemDateAndTime" => {
                SetSystemDateAndTime::parse_request(body).map_err(invalid)?;
                Ok(SetSystemDateAndTime::build_response(&()))
            }
            "GetHostname" => {
                GetHostname::parse_request(body).map_err(invalid)?;
                Ok(GetHostname::build_response(&Hostname { from_dhcp: false, name: Some(id.name.clone()) }))
            }
            "GetDNS" => {
                GetDns::parse_request(body).map_err(invalid)?;
                Ok(GetDns::build_response(&Dns::default()))
            }
            "GetNTP" => {
                GetNtp::parse_request(body).map_err(invalid)?;
                Ok(GetNtp::build_response(&Ntp::default()))
            }
            "GetNetworkDefaultGateway" => {
                GetNetworkDefaultGateway::parse_request(body).map_err(invalid)?;
                Ok(GetNetworkDefaultGateway::build_response(&Vec::new()))
            }
            "GetNetworkProtocols" => {
                GetNetworkProtocols::parse_request(body).map_err(invalid)?;
                let ports = request.local.map(|a| vec![u32::from(a.port())]).unwrap_or_default();
                Ok(GetNetworkProtocols::build_response(&vec![NetworkProtocol {
                    name: if request.secure { "HTTPS" } else { "HTTP" }.to_string(),
                    enabled: true,
                    ports,
                }]))
            }
            "GetScopes" => {
                GetScopes::parse_request(body).map_err(invalid)?;
                Ok(GetScopes::build_response(&self.scopes()))
            }
            "GetDiscoveryMode" => {
                GetDiscoveryMode::parse_request(body).map_err(invalid)?;
                let mode = *self.discovery.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(GetDiscoveryMode::build_response(&mode))
            }
            "SetDiscoveryMode" => {
                let mode = SetDiscoveryMode::parse_request(body).map_err(invalid)?;
                *self.discovery.lock().unwrap_or_else(PoisonError::into_inner) = mode;
                Ok(SetDiscoveryMode::build_response(&()))
            }
            "GetEndpointReference" => {
                GetEndpointReference::parse_request(body).map_err(invalid)?;
                Ok(GetEndpointReference::build_response(&uuid_urn(&id.serial)))
            }
            "GetWsdlUrl" => {
                GetWsdlUrl::parse_request(body).map_err(invalid)?;
                Ok(GetWsdlUrl::build_response(&WSDL_URL.to_string()))
            }
            "GetUsers" => {
                GetUsers::parse_request(body).map_err(invalid)?;
                let users = self
                    .settings
                    .auth
                    .credential
                    .iter()
                    .map(|c| User { username: c.username.clone(), level: "Administrator".to_string() })
                    .collect();
                Ok(GetUsers::build_response(&users))
            }
            other => Err(unsupported(other)),
        }
    }
}

#[cfg(test)]
#[path = "device_ops_tests.rs"]
mod tests;
