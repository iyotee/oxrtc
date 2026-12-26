#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use crate::tree::Node;
use crate::xml::Limits;

/// Whether `c` may appear in an XML 1.0 document at all.
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

fn read(xml: &str) -> Node {
    crate::tree::tree(xml.as_bytes(), Limits::DEFAULT, 1000).unwrap()
}

#[test]
fn text_with_a_character_xml_forbids_is_written_with_a_replacement_character() {
    // A model name from a stream name or a user's text: U+0001 or NUL in it made
    // the whole answer an ill-formed document that a camera client's parser
    // (lxml, expat, gSOAP) refuses, and the client then read nothing at all.
    for c in ['\u{0}', '\u{1}', '\u{8}', '\u{B}', '\u{C}', '\u{1F}', '\u{FFFE}', '\u{FFFF}'] {
        let written = escape_text(&format!("a{c}b"));
        assert!(written.chars().all(is_xml_char), "{c:?} -> {written:?}");
        assert_eq!(written, "a\u{FFFD}b");
    }
    assert_eq!(escape_text("tab\there\nand \u{1F600}"), "tab\there\nand \u{1F600}");
}

#[test]
fn a_carriage_return_survives_a_conforming_parser() {
    // XML 1.0 section 2.11: a parser turns a literal CR (and CRLF) into LF.
    // Written as a character reference it reads back as the CR that was sent.
    assert_eq!(escape_text("a\r\nb"), "a&#13;\nb");
    let mut w = Writer::new();
    w.element("tt", "Name", &[], "a\r\nb");
    let xml = format!("<tt:Name xmlns:tt=\"{}\">a&#13;\nb</tt:Name>", ns::TT);
    assert_eq!(read(&xml).text_of(), "a\r\nb");
    assert!(w.finish().contains("&#13;"));
}

#[test]
fn an_attribute_keeps_its_tabs_and_line_breaks() {
    // XML 1.0 section 3.3.3: a parser normalises a literal tab or line break in an
    // attribute value to a space, so they are written as references.
    assert_eq!(escape_attr("a\tb\nc\rd"), "a&#9;b&#10;c&#13;d");
    assert_eq!(escape_attr("q\"<&\u{1}"), "q&quot;&lt;&amp;\u{FFFD}");
    let xml = format!("<a xmlns=\"{}\" v=\"x&#10;y\"/>", ns::TT);
    assert_eq!(crate::value::NodeExt::attr_any(&read(&xml), "v"), Some("x\ny"));
}
