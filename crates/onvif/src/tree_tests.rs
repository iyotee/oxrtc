#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::xml::Limits;

#[test]
fn first_child_find_path_text_of_and_attr_read_a_profile() {
    let doc = br#"
        <trt:GetProfilesResponse xmlns:trt="http://www.onvif.org/ver10/media/wsdl" xmlns:tt="http://www.onvif.org/ver10/schema">
          <trt:Profiles tt:token="prof1" fixed="true">
            <tt:Name>MainStream</tt:Name>
          </trt:Profiles>
        </trt:GetProfilesResponse>
    "#;
    let root = tree(doc, Limits::DEFAULT, 64).expect("parses");
    assert_eq!(root.name.local, "GetProfilesResponse");
    let profile = root.first_child("http://www.onvif.org/ver10/media/wsdl", "Profiles").expect("a Profiles child");
    assert_eq!(profile.attr(Some("http://www.onvif.org/ver10/schema"), "token"), Some("prof1"));
    assert_eq!(profile.attr(None, "fixed"), Some("true"));
    let name = root
        .find_path(&[
            ("http://www.onvif.org/ver10/media/wsdl", "Profiles"),
            ("http://www.onvif.org/ver10/schema", "Name"),
        ])
        .expect("a Name grandchild");
    assert_eq!(name.text_of(), "MainStream");
}

#[test]
fn text_of_trims_the_pretty_printed_indentation() {
    let doc = b"<a>\n   value   \n</a>";
    let root = tree(doc, Limits::DEFAULT, 64).expect("parses");
    assert_eq!(root.text_of(), "value");
}

#[test]
fn children_named_gives_every_match_in_order() {
    let doc = br#"<a xmlns="urn:t"><b>1</b><c/><b>2</b></a>"#;
    let root = tree(doc, Limits::DEFAULT, 64).expect("parses");
    let texts: Vec<&str> = root.children_named("urn:t", "b").map(Node::text_of).collect();
    assert_eq!(texts, vec!["1", "2"]);
}

#[test]
fn more_elements_than_max_nodes_is_refused() {
    let doc = b"<a><b/><b/><b/></a>";
    assert_eq!(tree(doc, Limits::DEFAULT, 2).err(), Some(Error::TooManyNodes(2)));
}

#[test]
fn a_document_with_no_root_element_is_refused() {
    assert!(matches!(tree(b"   ", Limits::DEFAULT, 64), Err(Error::Malformed(_))));
}

#[test]
fn a_document_with_two_root_elements_is_refused() {
    assert!(matches!(tree(b"<a/><b/>", Limits::DEFAULT, 64), Err(Error::Malformed(_))));
}

#[test]
fn an_element_with_no_matching_child_gives_none() {
    let root = tree(b"<a><b/></a>", Limits::DEFAULT, 64).expect("parses");
    assert!(root.first_child("", "c").is_none());
    assert!(root.find_path(&[("", "c"), ("", "d")]).is_none());
}
