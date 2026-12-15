//! What a stream is when it is not one oxrtc reads: a name for the error, never the bytes.
//!
//! go2rtc's "magic" prints the first four bytes of what it could not read in
//! hex, so whoever adds a `tcp://` source learns the banner of whatever
//! answered. Here the answer is a fixed phrase picked by a signature, or none.

/// A signature that was recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// What the bytes are, as a noun phrase ("an MP4 file").
    pub what: &'static str,
    /// Whether it is media in a container or codec oxrtc does not read (it
    /// will not help to ask again), against a text a server answers with (an
    /// error page, a banner), which a later attempt may not repeat.
    pub media: bool,
}

const fn media(what: &'static str) -> Option<Known> {
    Some(Known { what, media: true })
}

const fn other(what: &'static str) -> Option<Known> {
    Some(Known { what, media: false })
}

/// Names the stream by its signature, when it has one this crate knows. Only a
/// whole signature counts: a prefix of one is not a match.
pub fn identify(data: &[u8]) -> Option<Known> {
    let starts = |lit: &[u8]| data.starts_with(lit);
    let at = |offset: usize, lit: &[u8]| data.get(offset..).is_some_and(|rest| rest.starts_with(lit));
    // Text first: what a server writes where a camera should be.
    for (lit, what) in [
        (&b"HTTP/"[..], "an HTTP response"),
        (b"GET ", "an HTTP request"),
        (b"POST ", "an HTTP request"),
        (b"HEAD ", "an HTTP request"),
        (b"PUT ", "an HTTP request"),
        (b"OPTIONS ", "a request"),
        (b"RTSP/", "an RTSP message"),
        (b"SSH-", "an SSH banner"),
        (b"SIP/", "a SIP message"),
    ] {
        if starts(lit) {
            return other(what);
        }
    }
    let text = data.iter().position(|b| !b.is_ascii_whitespace()).and_then(|i| data.get(i..)).unwrap_or_default();
    for (lit, what) in [(&b"<!doctype"[..], "a web page"), (b"<html", "a web page"), (b"<?xml", "an XML document")] {
        if text.len() >= lit.len() && text.get(..lit.len()).is_some_and(|h| h.eq_ignore_ascii_case(lit)) {
            return other(what);
        }
    }
    match text.first() {
        Some(b'<') if text.len() >= 2 => return other("markup"),
        Some(b'{' | b'[') if text.len() >= 2 => return other("JSON text"),
        _ => {}
    }
    if starts(b"\x89PNG\r\n\x1a\n") {
        return media("a PNG picture");
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return media("a GIF picture");
    }
    if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") {
        return media("a ZIP archive");
    }
    if starts(b"\x1f\x8b") {
        return media("gzip data");
    }
    if starts(b"%PDF") {
        return media("a PDF document");
    }
    if starts(b"OggS") {
        return media("an Ogg stream");
    }
    if starts(b"fLaC") {
        return media("FLAC audio");
    }
    if starts(b"ID3") {
        return media("MP3 audio");
    }
    if starts(b"\x1a\x45\xdf\xa3") {
        return media("a Matroska or WebM file");
    }
    if starts(b"#!AMR") {
        return media("AMR audio");
    }
    if starts(b"\x30\x26\xb2\x75") {
        return media("an ASF or WMV file");
    }
    if starts(b"\x00\x00\x01\xba") {
        return media("an MPEG program stream");
    }
    if starts(b"\x00\x00\x01\xb3") {
        return media("an MPEG-1 or MPEG-2 video stream");
    }
    if starts(b"\x7fELF") {
        return other("a program");
    }
    // Until its form type is there a RIFF is nothing yet: its bytes 4 to 7 are
    // a size, which may spell a box type, and a verdict given on them would be
    // taken back once the 12 bytes say WAVE.
    if starts(b"RIFF") {
        return match data.get(8..12) {
            Some(b"AVI ") => media("an AVI file"),
            Some(b"WEBP") => media("a WebP picture"),
            Some(b"WAVE") | None => None,
            Some(_) => media("a RIFF file that is not a WAVE"),
        };
    }
    // An MP4 or MOV box: a size, then its type. The size is a 32-bit number
    // of a first box that is under 1 GiB, so its first byte is under 0x40:
    // what starts with 0xFF (a JPEG, ADTS) or the letter G (a transport
    // stream) is not one, and a sniffer that has already told such a stream
    // must not be contradicted by four bytes that happen to spell a type.
    if data.first().is_some_and(|b| *b < 0x40)
        && ["ftyp", "moov", "mdat", "free", "wide", "skip"].iter().any(|tag| at(4, tag.as_bytes()))
    {
        return media("an MP4 or MOV file");
    }
    // MPEG audio (MP3, MP2): 11 bits of sync, a layer other than 0 (layer 0 is
    // ADTS, which the sniffer reads), a version other than the reserved one.
    if let Some((&0xff, rest)) = data.split_first()
        && let Some(&b) = rest.first()
        && b & 0xe0 == 0xe0
        && b & 0x06 != 0
        && b & 0x18 != 0x08
    {
        return media("MPEG audio (MP3)");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_name_what_they_are() {
        for (bytes, what) in [
            (&b"HTTP/1.1 404 Not Found\r\n"[..], "an HTTP response"),
            (b"GET / HTTP/1.1\r\n\r\n", "an HTTP request"),
            (b"  \r\n<!DOCTYPE html>", "a web page"),
            (b"{\"error\":1}", "JSON text"),
            (b"\x89PNG\r\n\x1a\n\0\0", "a PNG picture"),
            (b"PK\x03\x04rest", "a ZIP archive"),
            (b"\0\0\0\x18ftypisom", "an MP4 or MOV file"),
            (b"RIFF\x10\0\0\0AVI LIST", "an AVI file"),
            (b"\xff\xfb\x90\x00", "MPEG audio (MP3)"),
            (b"SSH-2.0-OpenSSH_9.6\r\n", "an SSH banner"),
        ] {
            assert_eq!(identify(bytes).map(|k| k.what), Some(what), "{what}");
        }
    }

    #[test]
    fn media_the_build_cannot_read_is_told_from_a_text_a_server_answers_with() {
        assert!(identify(b"OggS\0\x02").unwrap().media);
        assert!(!identify(b"HTTP/1.0 503 busy").unwrap().media);
    }

    #[test]
    fn what_the_sniffer_reads_is_not_named() {
        for bytes in [
            &b"RIFF\x24\0\0\0WAVEfmt "[..],
            b"\xff\xf1\x50\x80\x02\x1f\xfc",
            b"\xff\xd8\xff\xe0\0\x10JFIF",
            b"\0\0\0\x01\x67\x42",
            b"GGGGGGGG",
        ] {
            assert_eq!(identify(bytes), None);
        }
    }

    #[test]
    fn a_prefix_of_a_signature_is_no_match() {
        assert_eq!(identify(b"HTT"), None);
        assert_eq!(identify(b"PK\x03"), None);
        assert_eq!(identify(b""), None);
    }

    #[test]
    fn a_riff_is_nothing_until_its_form_type_and_a_box_size_never_starts_with_ff() {
        // Bytes 4 to 7 of a RIFF are a size: 0x65657266 spells "free".
        for cut in 0..=12 {
            let wav = b"RIFFfreeWAVE";
            assert_eq!(identify(&wav[..cut]), None, "a WAVE cut at {cut}");
        }
        // A JPEG, ADTS or transport stream is no MP4 box, whatever bytes 4 to 7 spell.
        for head in [&b"\xff\xd8\xff\xc0ftyp"[..], b"\xff\xf1\x50\x80mdat", b"G\x40\x00\x10free"] {
            assert_eq!(identify(head), None, "{head:02x?}");
        }
        // The first box of a real file still is one: a 20-byte `ftyp`, an 8-byte `free`, a 300 MB `mdat`.
        for head in [&b"\0\0\0\x14ftypisom"[..], b"\0\0\0\x08free", b"\x12\x34\x56\x78mdat"] {
            assert_eq!(identify(head).map(|k| k.what), Some("an MP4 or MOV file"), "{head:02x?}");
        }
    }
}
