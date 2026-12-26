#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use proptest::prelude::*;

use crate::fuzzing::{onvif_auth_header, soap_request};

fn cases() -> u32 {
    std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(256)
}

/// Requests whose head bytes pick a method and headers and whose body is a
/// SOAP envelope for one of the operations (or a made-up one).
fn near_real() -> impl Strategy<Value = Vec<u8>> {
    let ops = prop::sample::select(vec![
        ("http://www.onvif.org/ver10/device/wsdl", "GetDeviceInformation"),
        ("http://www.onvif.org/ver10/device/wsdl", "GetServices"),
        ("http://www.onvif.org/ver10/device/wsdl", "GetCapabilities"),
        ("http://www.onvif.org/ver10/device/wsdl", "SetDiscoveryMode"),
        ("http://www.onvif.org/ver10/device/wsdl", "GetSystemDateAndTime"),
        ("http://www.onvif.org/ver10/media/wsdl", "GetProfiles"),
        ("urn:made-up", "Anything"),
    ]);
    (prop::collection::vec(any::<u8>(), 8), ops, "[ -~]{0,200}").prop_map(|(head, (ns, local), inner)| {
        let mut out = head;
        out.extend(
            format!(
                "<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\"><s:Body><x:{local} xmlns:x=\"{ns}\">{}</x:{local}></s:Body></s:Envelope>",
                inner.replace('<', "&lt;").replace('&', "&amp;")
            )
            .into_bytes(),
        );
        out
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_through_the_device_keep_it_bounded(data in prop::collection::vec(any::<u8>(), 0..3000)) {
        prop_assert_eq!(soap_request(&data), Ok(()));
    }

    #[test]
    fn requests_close_to_real_ones_keep_it_bounded(data in near_real()) {
        prop_assert_eq!(soap_request(&data), Ok(()));
    }

    #[test]
    fn any_authorization_header_is_refused_or_read_within_its_bounds(data in prop::collection::vec(any::<u8>(), 0..1300)) {
        prop_assert_eq!(onvif_auth_header(&data), Ok(()));
    }

    #[test]
    fn digest_headers_with_hostile_parameters_are_refused(
        names in prop::collection::vec("[a-z]{1,10}", 0..20),
        values in prop::collection::vec("[ -~]{0,300}", 0..20),
    ) {
        let parts: Vec<String> = names.iter().zip(values.iter()).map(|(n, v)| format!("{n}=\"{}\"", v.replace('"', ""))).collect();
        let header = format!("Digest {}", parts.join(", "));
        prop_assert_eq!(onvif_auth_header(header.as_bytes()), Ok(()));
    }
}
