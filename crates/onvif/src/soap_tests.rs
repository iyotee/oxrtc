#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::xml::Limits;

#[test]
fn version_is_read_from_the_envelope_namespace() {
    assert_eq!(Version::from_ns("http://schemas.xmlsoap.org/soap/envelope/"), Some(Version::V11));
    assert_eq!(Version::from_ns("http://www.w3.org/2003/05/soap-envelope"), Some(Version::V12));
    assert_eq!(Version::from_ns("urn:something:else"), None);
}

#[test]
fn version_is_read_from_the_content_type() {
    assert_eq!(Version::from_content_type("text/xml; charset=utf-8"), Some(Version::V11));
    assert_eq!(
        Version::from_content_type(r#"application/soap+xml;charset=utf-8;action="GetCapabilities""#),
        Some(Version::V12)
    );
    assert_eq!(Version::from_content_type("application/json"), None);
}

#[test]
fn a_soap11_envelope_gives_its_operation_and_body() {
    let doc = br#"<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/">
        <SOAP-ENV:Body>
            <tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/>
        </SOAP-ENV:Body>
    </SOAP-ENV:Envelope>"#;
    let envelope = Envelope::parse(doc, Limits::DEFAULT).expect("parses");
    assert_eq!(envelope.version, Version::V11);
    assert!(envelope.header.is_empty());
    assert_eq!(envelope.operation.local, "GetDeviceInformation");
    assert_eq!(envelope.operation.ns.as_deref(), Some("http://www.onvif.org/ver10/device/wsdl"));
}

#[test]
fn a_soap12_envelope_with_a_header_block_gives_it_too() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope" xmlns:wsse="urn:wsse">
        <env:Header><wsse:Security><wsse:UsernameToken/></wsse:Security></env:Header>
        <env:Body><a:GetCapabilities xmlns:a="http://www.onvif.org/ver10/device/wsdl"/></env:Body>
    </env:Envelope>"#;
    let envelope = Envelope::parse(doc, Limits::DEFAULT).expect("parses");
    assert_eq!(envelope.version, Version::V12);
    assert_eq!(envelope.header.len(), 1);
    assert_eq!(envelope.header[0].name.local, "Security");
    assert_eq!(envelope.operation.local, "GetCapabilities");
}

#[test]
fn an_envelope_with_no_body_element_is_refused() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope"/>"#;
    assert_eq!(Envelope::parse(doc, Limits::DEFAULT), Err(Error::NoBody));
}

#[test]
fn an_empty_body_is_refused_too() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope"><env:Body/></env:Envelope>"#;
    assert_eq!(Envelope::parse(doc, Limits::DEFAULT), Err(Error::NoBody));
}

#[test]
fn a_root_that_is_not_an_envelope_is_refused() {
    let doc = b"<a/>";
    assert_eq!(Envelope::parse(doc, Limits::DEFAULT), Err(Error::NotAnEnvelope));
}

#[test]
fn the_envelope_builder_round_trips_through_the_parser_for_both_versions() {
    for version in [Version::V11, Version::V12] {
        let built = EnvelopeBuilder::new(version)
            .header_fragment(r#"<wsse:Security xmlns:wsse="urn:wsse"><wsse:UsernameToken/></wsse:Security>"#)
            .body_fragment(r#"<tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/>"#)
            .build();
        let envelope =
            Envelope::parse(built.as_bytes(), Limits::DEFAULT).unwrap_or_else(|e| panic!("{version:?}: {built}: {e}"));
        assert_eq!(envelope.version, version);
        assert_eq!(envelope.header.len(), 1);
        assert_eq!(envelope.header[0].name.local, "Security");
        assert_eq!(envelope.operation.local, "GetDeviceInformation");
    }
}

#[test]
fn a_builder_with_no_header_writes_none() {
    let built = EnvelopeBuilder::new(Version::V12).body_fragment("<a/>").build();
    assert!(!built.contains("Header"));
}
