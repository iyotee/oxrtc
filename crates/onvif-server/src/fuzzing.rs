//! The harnesses of the fuzz targets `soap_request` and `onvif_auth_header`
//! (`fuzz/fuzz_targets`) and their proptest twins: any bytes through the
//! device, any `Authorization` header through the verifiers. Neither may
//! panic, and what comes out is bounded.

use std::net::IpAddr;
use std::sync::Arc;

use crate::auth::{AuthConfig, Credential};
use crate::digest;
use crate::service::{Clock, DeviceService, Request, Settings};

#[derive(Debug)]
struct Fixed(i64);

impl Clock for Fixed {
    fn now(&self) -> i64 {
        self.0
    }
}

/// The most a response body may be, whatever the request: the answers are
/// small by construction, so a grown one is a defect.
pub const MAX_RESPONSE: usize = 1024 * 1024;

fn device(credential: bool) -> DeviceService {
    let auth = AuthConfig {
        credential: credential.then(|| Credential { username: "admin".to_string(), password: "secret".to_string() }),
        ..AuthConfig::default()
    };
    DeviceService::new(Settings { auth, ..Settings::default() }, Arc::new(Fixed(1_796_120_130)))
}

/// `data` as the body of a request, with the method and headers chosen by
/// the first bytes, through an open device and one that wants a credential.
pub fn soap_request(data: &[u8]) -> Result<(), String> {
    let (head, body) = data.split_at(data.len().min(8));
    let flag = |i: usize| head.get(i).copied().unwrap_or(0);
    let method = ["POST", "GET", "HEAD", "PUT", "DELETE"].get(usize::from(flag(0)) % 5).copied().unwrap_or("POST");
    let content_type = ["application/soap+xml", "text/xml", "application/octet-stream", ""];
    let mut headers = vec![(
        "Content-Type".to_string(),
        content_type.get(usize::from(flag(1)) % 4).copied().unwrap_or("").to_string(),
    )];
    if flag(2) & 1 == 1 {
        headers.push((
            "Authorization".to_string(),
            String::from_utf8_lossy(body.get(..body.len().min(64)).unwrap_or(&[])).into_owned(),
        ));
    }
    if flag(2) & 2 == 2 {
        headers.push((
            "Host".to_string(),
            String::from_utf8_lossy(body.get(..body.len().min(40)).unwrap_or(&[])).into_owned(),
        ));
    }
    let request = Request {
        method: method.to_string(),
        target: "/onvif/device_service".to_string(),
        prefix: String::new(),
        headers,
        body: body.to_vec(),
        peer: Some(IpAddr::from([192, 168, 1, flag(3)])),
        local: Some(std::net::SocketAddr::from(([192, 168, 1, 2], 1984))),
        secure: flag(4) & 1 == 1,
    };
    for open in [true, false] {
        let response = device(!open).handle(&request);
        if response.body.len() > MAX_RESPONSE {
            return Err(format!("a {}-byte answer to a {}-byte request", response.body.len(), request.body.len()));
        }
        if !(200..600).contains(&response.status) {
            return Err(format!("status {}", response.status));
        }
    }
    Ok(())
}

/// `data` as an `Authorization` header value: through the Digest parser and
/// verifier, and through Basic via the device.
pub fn onvif_auth_header(data: &[u8]) -> Result<(), String> {
    let header = String::from_utf8_lossy(data);
    if let Some(params) = digest::parse_params(&header)
        && params.len() > 16
    {
        return Err("more parameters than the bound".to_string());
    }
    let service = device(true);
    let request = Request {
        method: "POST".to_string(),
        target: "/onvif/device_service".to_string(),
        prefix: String::new(),
        headers: vec![("Authorization".to_string(), header.into_owned())],
        body: br#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/></s:Body></s:Envelope>"#.to_vec(),
        peer: Some(IpAddr::from([10, 0, 0, 1])),
        ..Request::default()
    };
    let response = service.handle(&request);
    // `YWRtaW46c2VjcmV0` is the right Basic credential: the one header that
    // may be granted.
    let granted = response.status == 200;
    let right = data.eq_ignore_ascii_case(b"Basic YWRtaW46c2VjcmV0");
    if granted && !right {
        return Err("an arbitrary header was granted".to_string());
    }
    Ok(())
}
