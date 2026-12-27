//! The host rule for the addresses a camera announces (`OVB1`).
//!
//! `GetServices` and `GetCapabilities` hand back the `XAddr` of each service.
//! A camera behind NAT or a Docker port mapping announces its own LAN
//! address, a buggy one announces `0.0.0.0` or `127.0.0.1`, and a hostile one
//! announces a host it wants oxrtc to call (an internal service, another
//! camera: the same SSRF class as any URL oxrtc connects to). The rule that
//! covers all three: an `XAddr` is used as announced only when it names the
//! host the user wrote; for any other host the user's scheme, host and port
//! replace it and only the path and query are kept (go2rtc's `NewClient`
//! keeps only the path of the `XAddr` for the same reason, `client.go`). A
//! credential or a fragment inside an `XAddr` is dropped.

use oxrtc_core::SourceError;
use url::Url;

/// The URL to call for the service announced at `xaddr` by the device the
/// user addressed at `device`.
///
/// # Errors
/// [`SourceError::Protocol`] when `xaddr` is not an `http` or `https` URL.
pub fn rebase(xaddr: &str, device: &Url) -> Result<Url, SourceError> {
    let announced =
        Url::parse(xaddr.trim()).map_err(|_| SourceError::Protocol("a service address that is not a URL".into()))?;
    if !matches!(announced.scheme(), "http" | "https") {
        return Err(SourceError::Protocol("a service address that is not http or https".into()));
    }
    let mut out = if announced.host() == device.host() {
        announced
    } else {
        let mut own = device.clone();
        own.set_path(announced.path());
        own.set_query(announced.query());
        own
    };
    out.set_fragment(None);
    // `set_username("")` fails only on a URL that cannot carry credentials,
    // which an `http` URL with a host never is.
    let _ = out.set_username("");
    let _ = out.set_password(None);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> Url {
        Url::parse("http://cam.example:8000/onvif/device_service").unwrap()
    }

    fn rebased(xaddr: &str) -> String {
        rebase(xaddr, &device()).unwrap().to_string()
    }

    #[test]
    fn an_address_on_the_host_the_user_wrote_is_kept_as_announced() {
        assert_eq!(
            rebased("http://cam.example:8000/onvif/media_service"),
            "http://cam.example:8000/onvif/media_service"
        );
        assert_eq!(rebased("https://CAM.example/onvif/media_service"), "https://cam.example/onvif/media_service");
    }

    #[test]
    fn a_wildcard_loopback_private_or_foreign_host_is_replaced_by_the_users() {
        for host in
            ["0.0.0.0", "127.0.0.1", "[::1]", "192.168.99.9", "10.1.2.3:8080", "attacker.example", "169.254.169.254"]
        {
            assert_eq!(
                rebased(&format!("http://{host}/onvif/media_service?x=1")),
                "http://cam.example:8000/onvif/media_service?x=1",
                "{host}"
            );
        }
    }

    #[test]
    fn the_users_scheme_and_port_come_with_the_users_host() {
        let secure = Url::parse("https://cam.example:8443/onvif/device_service").unwrap();
        let url = rebase("http://192.168.0.9:80/onvif/imaging_service", &secure).unwrap();
        assert_eq!(url.as_str(), "https://cam.example:8443/onvif/imaging_service");
    }

    #[test]
    fn a_credential_or_a_fragment_inside_an_address_is_dropped() {
        assert_eq!(rebased("http://root:pw@cam.example:8000/onvif/ptz#frag"), "http://cam.example:8000/onvif/ptz");
        assert_eq!(rebased("http://root:pw@10.0.0.9/onvif/ptz#frag"), "http://cam.example:8000/onvif/ptz");
    }

    #[test]
    fn a_literal_ipv6_device_keeps_its_brackets() {
        let device = Url::parse("http://[fe80::1]:80/onvif/device_service").unwrap();
        assert_eq!(
            rebase("http://0.0.0.0/onvif/media_service", &device).unwrap().as_str(),
            "http://[fe80::1]/onvif/media_service"
        );
    }

    #[test]
    fn what_is_not_an_http_url_is_refused() {
        for bad in [
            "",
            "ftp://cam.example/x",
            "file:///etc/passwd",
            "rtsp://cam.example/x",
            "/onvif/media_service",
            "javascript:alert(1)",
        ] {
            assert!(rebase(bad, &device()).is_err(), "{bad}");
        }
    }

    proptest::proptest! {
        /// Whatever a camera announces, the host that comes out is the user's
        /// own, or the announced host when that is the same one.
        #[test]
        fn the_host_that_comes_out_is_always_the_users(text in ".{0,80}", host in "[a-z0-9.\\[\\]:@-]{0,24}") {
            let announced = format!("http://{host}/{text}");
            if let Ok(url) = rebase(&announced, &device()) {
                let own = device();
                proptest::prop_assert_eq!(url.host(), own.host());
                proptest::prop_assert_eq!(url.username(), "");
                proptest::prop_assert!(url.password().is_none());
                proptest::prop_assert!(url.fragment().is_none());
            }
        }
    }
}
