#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::soap::{Envelope, Version};
use crate::xml::Limits;

#[test]
fn a_soap11_fault_literal_fixture_parses_with_its_subcode() {
    // Written from the ONVIF Core specification's fault shape, in our own
    // words (OVA1's PROOF note: fixtures are our own, never copied from a
    // reference's test data).
    let doc = br#"<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/">
      <SOAP-ENV:Body>
        <SOAP-ENV:Fault>
          <faultcode>SOAP-ENV:Client</faultcode>
          <faultstring>Sender not Authorized</faultstring>
          <detail>
            <SOAP-ENV:Subcode><SOAP-ENV:Value>ter:NotAuthorized</SOAP-ENV:Value></SOAP-ENV:Subcode>
          </detail>
        </SOAP-ENV:Fault>
      </SOAP-ENV:Body>
    </SOAP-ENV:Envelope>"#;
    let envelope = Envelope::parse(doc, Limits::DEFAULT).expect("parses as an envelope");
    let fault = Fault::parse(&envelope).expect("the body is a Fault");
    assert_eq!(fault.side, Side::Sender);
    assert_eq!(fault.reason, "Sender not Authorized");
    assert_eq!(fault.subcode.as_deref(), Some(subcode::NOT_AUTHORIZED));
    assert_eq!(fault.http_status(), 400);
}

#[test]
fn a_soap12_fault_literal_fixture_parses_with_its_subcode() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope">
      <env:Body>
        <env:Fault>
          <env:Code>
            <env:Value>env:Receiver</env:Value>
            <env:Subcode><env:Value>ter:ActionNotSupported</env:Value></env:Subcode>
          </env:Code>
          <env:Reason><env:Text xml:lang="en">The action is not supported</env:Text></env:Reason>
        </env:Fault>
      </env:Body>
    </env:Envelope>"#;
    let envelope = Envelope::parse(doc, Limits::DEFAULT).expect("parses as an envelope");
    let fault = Fault::parse(&envelope).expect("the body is a Fault");
    assert_eq!(fault.side, Side::Receiver);
    assert_eq!(fault.reason, "The action is not supported");
    assert_eq!(fault.subcode.as_deref(), Some(subcode::ACTION_NOT_SUPPORTED));
    assert_eq!(fault.http_status(), 500);
}

#[test]
fn a_normal_operation_is_not_read_as_a_fault() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope">
      <env:Body><a:GetCapabilities xmlns:a="http://www.onvif.org/ver10/device/wsdl"/></env:Body>
    </env:Envelope>"#;
    let envelope = Envelope::parse(doc, Limits::DEFAULT).expect("parses");
    assert!(Fault::parse(&envelope).is_none());
}

#[test]
fn every_named_subcode_round_trips_through_build_and_parse_in_both_versions() {
    let subcodes = [
        subcode::NOT_AUTHORIZED,
        subcode::ACTION_NOT_SUPPORTED,
        subcode::INVALID_ARG_VAL,
        subcode::NO_PROFILE,
        subcode::NO_CONFIG,
        subcode::SERVICE_NOT_SUPPORTED,
        subcode::ACTION,
        subcode::FAILED_AUTHENTICATION,
        subcode::INVALID_SECURITY,
    ];
    for side in [Side::Sender, Side::Receiver] {
        for &code in &subcodes {
            for version in [Version::V11, Version::V12] {
                let fault =
                    Fault { side, subcode: Some(code.to_string()), reason: "a reason".to_string(), detail: None };
                let built = fault.build(version);
                let envelope = Envelope::parse(built.as_bytes(), Limits::DEFAULT)
                    .unwrap_or_else(|e| panic!("{version:?} {code}: {built}: {e}"));
                assert_eq!(envelope.version, version);
                let read_back =
                    Fault::parse(&envelope).unwrap_or_else(|| panic!("{built} did not read back as a fault"));
                assert_eq!(read_back.side, side, "{version:?} {code}");
                assert_eq!(read_back.subcode.as_deref(), Some(code), "{version:?} {code}");
                assert_eq!(read_back.reason, "a reason", "{version:?} {code}");
                assert_eq!(read_back.http_status(), fault.http_status());
            }
        }
    }
}

#[test]
fn the_prefix_of_a_subcode_is_declared_where_a_client_resolving_it_looks() {
    // onvif-zeep-async resolves the QName in the subcode and fails the whole
    // answer with "No namespace defined for 'ter'" when nothing declares it.
    for (code, attr) in [
        (subcode::NOT_AUTHORIZED, "xmlns:ter=\"http://www.onvif.org/ver10/error\""),
        (
            subcode::FAILED_AUTHENTICATION,
            "xmlns:wsse=\"http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd\"",
        ),
    ] {
        for version in [Version::V11, Version::V12] {
            let fault =
                Fault { side: Side::Sender, subcode: Some(code.to_string()), reason: "r".to_string(), detail: None };
            let built = fault.build(version);
            assert!(built.contains(attr), "{version:?} {code}: {built}");
        }
    }
    let plain = Fault { side: Side::Sender, subcode: None, reason: "r".to_string(), detail: None };
    assert!(!plain.build(Version::V12).contains("xmlns:ter"));
}

#[test]
fn a_fault_with_detail_text_round_trips() {
    for version in [Version::V11, Version::V12] {
        let fault = Fault {
            side: Side::Receiver,
            subcode: None,
            reason: "oops".to_string(),
            detail: Some("more words".to_string()),
        };
        let built = fault.build(version);
        let envelope = Envelope::parse(built.as_bytes(), Limits::DEFAULT).unwrap_or_else(|e| panic!("{built}: {e}"));
        let read_back = Fault::parse(&envelope).expect("a fault");
        assert_eq!(read_back.detail.as_deref(), Some("more words"));
        assert_eq!(read_back.subcode, None);
    }
}

#[test]
fn the_http_status_follows_the_side_alone() {
    let sender = Fault { side: Side::Sender, subcode: None, reason: String::new(), detail: None };
    let receiver = Fault { side: Side::Receiver, subcode: None, reason: String::new(), detail: None };
    assert_eq!(sender.http_status(), 400);
    assert_eq!(receiver.http_status(), 500);
}
