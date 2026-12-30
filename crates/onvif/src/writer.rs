//! The matching writer: text and attribute escaping, and the fixed ONVIF
//! prefix set section 3 of the plan names (`s, tt, tds, trt, tr2, timg,
//! tptz, tev, wsnt, wsa, d, ter`; `wsse` and `wsu` are added here too,
//! ahead of OVA2, since they are as fixed as the rest).

/// The namespace URIs this crate writes, and the fixed prefix each gets.
pub mod ns {
    /// SOAP 1.1's envelope namespace.
    pub const SOAP11: &str = "http://schemas.xmlsoap.org/soap/envelope/";
    /// SOAP 1.2's envelope namespace.
    pub const SOAP12: &str = "http://www.w3.org/2003/05/soap-envelope";
    /// ONVIF's common schema (`tt`).
    pub const TT: &str = "http://www.onvif.org/ver10/schema";
    /// The Device service (`tds`).
    pub const TDS: &str = "http://www.onvif.org/ver10/device/wsdl";
    /// The Media (ver10) service (`trt`).
    pub const TRT: &str = "http://www.onvif.org/ver10/media/wsdl";
    /// The Media2 (ver20) service (`tr2`).
    pub const TR2: &str = "http://www.onvif.org/ver20/media/wsdl";
    /// The Imaging service (`timg`).
    pub const TIMG: &str = "http://www.onvif.org/ver20/imaging/wsdl";
    /// The PTZ service (`tptz`).
    pub const TPTZ: &str = "http://www.onvif.org/ver20/ptz/wsdl";
    /// The Events service (`tev`).
    pub const TEV: &str = "http://www.onvif.org/ver10/events/wsdl";
    /// WS-Topics (`wstop`), the namespace of a `TopicSet`.
    pub const WSTOP: &str = "http://docs.oasis-open.org/wsn/t-1";
    /// ONVIF's topic namespace (`tns1`).
    pub const TNS1: &str = "http://www.onvif.org/ver10/topics";
    /// WS-BaseNotification (`wsnt`).
    pub const WSNT: &str = "http://docs.oasis-open.org/wsn/b-2";
    /// WS-Addressing (`wsa`).
    pub const WSA: &str = "http://www.w3.org/2005/08/addressing";
    /// WS-Discovery (`d`).
    pub const WSD: &str = "http://schemas.xmlsoap.org/ws/2005/04/discovery";
    /// ONVIF's fault subcodes (`ter`).
    pub const TER: &str = "http://www.onvif.org/ver10/error";
    /// WS-Security's `UsernameToken` elements (`wsse`, for OVA2).
    pub const WSSE: &str = "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd";
    /// WS-Security's `Timestamp`/`Created` elements (`wsu`, for OVA2).
    pub const WSU: &str = "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd";
}

/// The fixed prefix for `uri`, when this crate writes it; `None` for any
/// other namespace (a typed builder of a later step writes its own).
pub fn prefix_for(uri: &str) -> Option<&'static str> {
    match uri {
        ns::SOAP11 | ns::SOAP12 => Some("s"),
        ns::TT => Some("tt"),
        ns::TDS => Some("tds"),
        ns::TRT => Some("trt"),
        ns::TR2 => Some("tr2"),
        ns::TIMG => Some("timg"),
        ns::TPTZ => Some("tptz"),
        ns::TEV => Some("tev"),
        ns::WSTOP => Some("wstop"),
        ns::TNS1 => Some("tns1"),
        ns::WSNT => Some("wsnt"),
        ns::WSA => Some("wsa"),
        ns::WSD => Some("d"),
        ns::TER => Some("ter"),
        ns::WSSE => Some("wsse"),
        ns::WSU => Some("wsu"),
        _ => None,
    }
}

/// Whether XML 1.0 lets `c` appear in a document at all (section 2.2).
pub(crate) fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

/// `text`, with `&`, `<` and `>` escaped (character data; `>` is not
/// strictly required by XML but is escaped for the same reason the ONVIF
/// examples this crate is proven against do). A carriage return is written
/// as `&#13;` (a parser turns a literal one into a line feed), and a
/// character XML 1.0 forbids (NUL, U+0001 to U+001F but tab, line feed and
/// carriage return, U+FFFE, U+FFFF) as U+FFFD: written raw it makes the whole
/// document ill-formed, and the peer's parser then reads none of it.
pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            c if is_xml_char(c) => out.push(c),
            _ => out.push('\u{FFFD}'),
        }
    }
    out
}

/// `value`, with `&`, `<` and `"` escaped (an attribute value written in
/// double quotes), a tab, line feed and carriage return as references (a
/// parser normalises a literal one to a space) and a forbidden character as
/// U+FFFD, as [`escape_text`] does.
pub fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if is_xml_char(c) => out.push(c),
            _ => out.push('\u{FFFD}'),
        }
    }
    out
}

/// A small writer building a `String` one element at a time: enough for a
/// SOAP envelope's fixed shell and, through [`Writer::raw`], for the typed
/// per-message fragments later steps compose with [`escape_text`] and
/// [`escape_attr`].
#[derive(Debug, Default)]
pub struct Writer {
    out: String,
}

impl Writer {
    /// An empty writer.
    pub fn new() -> Self {
        Writer { out: String::new() }
    }

    /// `fragment`, written as is (never escaped again): the caller already
    /// built it with [`escape_text`]/[`escape_attr`] or with this writer.
    pub fn raw(&mut self, fragment: &str) -> &mut Self {
        self.out.push_str(fragment);
        self
    }

    /// `<prefix:local attr="value" ...>text</prefix:local>`, or the
    /// self-closing form when `text` is empty. `prefix` empty writes the
    /// name with no prefix (the default namespace in scope, or none).
    pub fn element(&mut self, prefix: &str, local: &str, attrs: &[(&str, &str)], text: &str) -> &mut Self {
        self.open_tag(prefix, local, attrs);
        if text.is_empty() {
            self.out.push_str("/>");
            return self;
        }
        self.out.push('>');
        self.out.push_str(&escape_text(text));
        self.close(prefix, local);
        self
    }

    /// `<prefix:local attr="value" ...>`, left open for nested content
    /// written with further calls, closed with [`Writer::close`].
    pub fn open(&mut self, prefix: &str, local: &str, attrs: &[(&str, &str)]) -> &mut Self {
        self.open_tag(prefix, local, attrs);
        self.out.push('>');
        self
    }

    /// `</prefix:local>`.
    pub fn close(&mut self, prefix: &str, local: &str) -> &mut Self {
        self.out.push_str("</");
        self.push_name(prefix, local);
        self.out.push('>');
        self
    }

    fn open_tag(&mut self, prefix: &str, local: &str, attrs: &[(&str, &str)]) {
        self.out.push('<');
        self.push_name(prefix, local);
        for (name, value) in attrs {
            self.out.push(' ');
            self.out.push_str(name);
            self.out.push_str("=\"");
            self.out.push_str(&escape_attr(value));
            self.out.push('"');
        }
    }

    fn push_name(&mut self, prefix: &str, local: &str) {
        if !prefix.is_empty() {
            self.out.push_str(prefix);
            self.out.push(':');
        }
        self.out.push_str(local);
    }

    /// The text built so far.
    pub fn finish(self) -> String {
        self.out
    }
}

#[cfg(test)]
#[path = "writer_tests.rs"]
mod tests;
