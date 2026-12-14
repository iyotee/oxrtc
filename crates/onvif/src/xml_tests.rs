#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

fn events(data: &[u8]) -> Result<Vec<Event>, Error> {
    events_with(data, Limits::DEFAULT)
}

fn events_with(data: &[u8], limits: Limits) -> Result<Vec<Event>, Error> {
    let mut reader = Reader::new(data, limits)?;
    let mut out = Vec::new();
    while let Some(ev) = reader.next()? {
        out.push(ev);
    }
    Ok(out)
}

/// The one text event of a document that holds exactly one.
fn only_text(evs: &[Event]) -> &str {
    let texts: Vec<&str> = evs
        .iter()
        .filter_map(|e| match e {
            Event::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 1, "{evs:?}");
    texts[0]
}

fn starts(evs: &[Event]) -> Vec<&QName> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Start { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

#[test]
fn soap_env_s_env_soap_env_mc1_ns0_and_a_default_namespace_all_read_the_same() {
    const NS: &str = "http://www.onvif.org/ver10/device/wsdl";
    let prefixed = [
        (
            "SOAP-ENV",
            br#"<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/"><SOAP-ENV:Body><tds:GetCapabilities xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/></SOAP-ENV:Body></SOAP-ENV:Envelope>"#.to_vec(),
        ),
        (
            "s",
            br#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><a:GetCapabilities xmlns:a="http://www.onvif.org/ver10/device/wsdl"/></s:Body></s:Envelope>"#.to_vec(),
        ),
        (
            "default",
            br#"<Envelope xmlns="http://schemas.xmlsoap.org/soap/envelope/"><Body><GetCapabilities xmlns="http://www.onvif.org/ver10/device/wsdl"/></Body></Envelope>"#.to_vec(),
        ),
        (
            "ns0",
            br#"<ns0:Envelope xmlns:ns0="http://schemas.xmlsoap.org/soap/envelope/"><ns0:Body><ns1:GetCapabilities xmlns:ns1="http://www.onvif.org/ver10/device/wsdl"/></ns0:Body></ns0:Envelope>"#.to_vec(),
        ),
    ];
    for (label, doc) in prefixed {
        let evs = events(&doc).unwrap_or_else(|e| panic!("{label}: {e}"));
        let names = starts(&evs);
        let op = names.last().unwrap_or_else(|| panic!("{label}: no start event"));
        assert_eq!(op.ns.as_deref(), Some(NS), "{label}");
        assert_eq!(op.local, "GetCapabilities", "{label}");
    }
}

#[test]
fn an_attribute_with_a_prefix_is_resolved_the_same_way() {
    let doc = br#"<a:Root xmlns:a="urn:x" xmlns:b="urn:y" b:token="t1"/>"#;
    let evs = events(doc).expect("reads");
    let Event::Start { attrs, .. } = evs.first().expect("one event") else { panic!("not a start") };
    assert_eq!(attrs.len(), 1);
    let (name, value) = &attrs[0];
    assert_eq!(name.ns.as_deref(), Some("urn:y"));
    assert_eq!(name.local, "token");
    assert_eq!(value, "t1");
}

#[test]
fn latin1_declared_text_is_decoded() {
    let mut doc = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>".to_vec();
    doc.push(0xE9); // 'e' with an acute accent in Latin-1
    doc.extend_from_slice(b"</a>");
    let evs = events(&doc).expect("reads");
    let text = only_text(&evs);
    assert_eq!(text, "\u{e9}");
}

#[test]
fn a_utf16_byte_order_mark_is_refused() {
    let doc = [0xFF, 0xFE, b'<', 0, b'a', 0, b'/', 0, b'>', 0];
    assert_eq!(Reader::new(&doc, Limits::DEFAULT).err(), Some(Error::Utf16NotSupported));
}

#[test]
fn a_declared_utf16_encoding_is_refused() {
    let doc = b"<?xml version=\"1.0\" encoding=\"UTF-16\"?><a/>";
    assert_eq!(Reader::new(doc, Limits::DEFAULT).err(), Some(Error::Utf16NotSupported));
}

#[test]
fn a_doctype_is_refused_whatever_it_declares() {
    let billion_laughs =
        br#"<?xml version="1.0"?><!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;">]><a>&lol2;</a>"#;
    assert_eq!(Reader::new(billion_laughs, Limits::DEFAULT).err(), Some(Error::DoctypeRefused));
    let xxe = br#"<?xml version="1.0"?><!DOCTYPE a [<!ENTITY x SYSTEM "file:///etc/passwd">]><a>&x;</a>"#;
    assert_eq!(Reader::new(xxe, Limits::DEFAULT).err(), Some(Error::DoctypeRefused));
}

#[test]
fn a_document_over_max_bytes_is_refused() {
    let doc = vec![b'a'; 10];
    let limits = Limits { max_bytes: 9, ..Limits::DEFAULT };
    assert_eq!(Reader::new(&doc, limits).err(), Some(Error::TooLarge(10, 9)));
}

#[test]
fn nesting_over_max_depth_is_refused() {
    let doc = b"<a><b><c><d/></c></b></a>";
    let limits = Limits { max_depth: 2, ..Limits::DEFAULT };
    let err = events_with(doc, limits).err();
    assert_eq!(err, Some(Error::TooDeep(3, 2)));
}

#[test]
fn too_many_attributes_on_one_tag_is_refused() {
    let doc = br#"<a x="1" y="2" z="3"/>"#;
    let limits = Limits { max_attrs: 2, ..Limits::DEFAULT };
    assert_eq!(events_with(doc, limits).err(), Some(Error::TooManyAttrs(3, 2)));
}

#[test]
fn a_name_over_the_bound_is_refused() {
    let doc = b"<abcdef/>";
    let limits = Limits { max_name: 3, ..Limits::DEFAULT };
    assert_eq!(events_with(doc, limits).err(), Some(Error::NameTooLong(6, 3)));
}

#[test]
fn a_text_run_over_the_bound_is_refused() {
    let doc = b"<a>abcdef</a>";
    let limits = Limits { max_text: 3, ..Limits::DEFAULT };
    assert_eq!(events_with(doc, limits).err(), Some(Error::TextTooLong(6, 3)));
}

#[test]
fn more_than_max_events_is_refused() {
    let doc = b"<a><b/><b/><b/></a>";
    // Start a, Start b, End b (x3), End a = 8 events.
    let limits = Limits { max_events: 4, ..Limits::DEFAULT };
    assert_eq!(events_with(doc, limits).err(), Some(Error::TooManyEvents(4)));
}

#[test]
fn cdata_is_read_literally_with_no_entity_decoding() {
    let doc = b"<a><![CDATA[1 < 2 & that is fine]]></a>";
    let evs = events(doc).expect("reads");
    let text = only_text(&evs);
    assert_eq!(text, "1 < 2 & that is fine");
}

#[test]
fn comments_and_processing_instructions_are_skipped() {
    let doc = b"<a><!-- a comment with -- inside is still a problem but this one is plain --><?pi data?>text</a>";
    let evs = events(doc).expect("reads");
    assert_eq!(only_text(&evs), "text");
}

#[test]
fn predefined_and_numeric_entities_decode() {
    let doc = b"<a>&amp;&lt;&gt;&quot;&apos;&#65;&#x42;</a>";
    let evs = events(doc).expect("reads");
    let text = only_text(&evs);
    assert_eq!(text, "&<>\"'AB");
}

#[test]
fn a_mismatched_end_tag_is_refused() {
    let doc = b"<a><b></c></a>";
    assert_eq!(events(doc).err(), Some(Error::Mismatched));
}

#[test]
fn an_unbalanced_document_is_refused() {
    assert_eq!(events(b"<a><b></b>").err(), Some(Error::Unbalanced));
    assert_eq!(events(b"</a>").err(), Some(Error::Unbalanced));
}

#[test]
fn an_attribute_value_may_hold_a_literal_greater_than() {
    let doc = br#"<a x="1>2"/>"#;
    let evs = events(doc).expect("reads");
    let Event::Start { attrs, .. } = &evs[0] else { panic!("not a start") };
    assert_eq!(attrs[0].1, "1>2");
}

#[test]
fn a_self_closing_tag_opens_a_namespace_scope_only_for_itself() {
    let doc = br#"<a:Root xmlns:a="urn:x"><a:Child/></a:Root>"#;
    let evs = events(doc).expect("reads");
    let names = starts(&evs);
    assert_eq!(names.len(), 2);
    assert_eq!(names[1].ns.as_deref(), Some("urn:x"));
}

#[test]
fn an_unbound_prefix_is_refused() {
    let doc = b"<a:Root/>";
    assert!(matches!(events(doc), Err(Error::Malformed(_))));
}

#[test]
fn the_xml_prefix_needs_no_declaration() {
    let doc = br#"<a xml:lang="en">hi</a>"#;
    let evs = events(doc).expect("reads");
    let Event::Start { attrs, .. } = &evs[0] else { panic!("not a start") };
    assert_eq!(attrs[0].0.ns.as_deref(), Some("http://www.w3.org/XML/1998/namespace"));
}
