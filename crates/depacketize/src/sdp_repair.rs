//! What real SDPs get wrong, put right before a strict parser reads them.
//!
//! `sdp-types` (like most readers of RFC 4566) refuses a description that has
//! two `s=` lines, a `c=` it cannot read, no `o=` or no `t=`, a stray line that
//! is no `x=value`, or a `b=` with a text where a number goes - and every one
//! of those comes from a real publisher or camera: GStreamer's
//! `rtspclientsink` and FFmpeg's muxer write clean ones, but the encoders of
//! cheap cameras, of phone apps and of hand-written scripts do not. go2rtc
//! reads the lines it needs by hand and ignores the rest; MediaMTX's reader
//! (gortsplib) refuses what the RFC refuses, which is why a publisher that
//! works against go2rtc may not against MediaMTX. oxrtc reads them all: this
//! module rewrites a description into the one the strict parser accepts,
//! dropping what nothing here uses (`i= u= e= p= b= z= k= r=`), keeping the
//! first of what must be single, and defaulting what is required and absent.
//! It never invents a media or an attribute, and it says what it did.
//!
//! Shared by the publishing side (`ANNOUNCE`, `rtsp-server`) and the reading
//! side (`DESCRIBE` answers of cameras, `rtsp-client`): neither depends on the
//! other, both depend on this crate.

/// Longest line kept, in bytes. A longer one is dropped (an H.265 parameter
/// set list is a few hundred bytes; the request is bounded anyway).
pub const MAX_LINE: usize = 8192;

/// Most `a=` lines kept per scope (the session, or one media).
pub const MAX_ATTRIBUTES: usize = 256;

/// Most medias kept; a later one is dropped.
pub const MAX_MEDIAS: usize = 32;

/// A description made readable, and what was done to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repaired {
    /// The description, CRLF-terminated lines: `v o s [c] t` then the session's
    /// `a=` lines, then each media's `m [c] a...`.
    pub text: String,
    /// What was changed, each kind once, in the order met (for one log line).
    pub notes: Vec<&'static str>,
    /// How many `m=` lines the output holds.
    pub medias: usize,
}

#[derive(Default)]
struct Session {
    origin: Option<String>,
    name: Option<String>,
    connection: Option<String>,
    times: Vec<String>,
    attributes: Vec<String>,
}

#[derive(Default)]
struct Media {
    line: String,
    connection: Option<String>,
    attributes: Vec<String>,
}

struct Notes(Vec<&'static str>);

impl Notes {
    fn say(&mut self, note: &'static str) {
        if !self.0.contains(&note) {
            self.0.push(note);
        }
    }
}

/// Rewrites `body` into a description `sdp-types` reads. Never fails: a body
/// with no media comes out with none (the caller decides what that means).
pub fn repair(body: &[u8]) -> Repaired {
    let text = String::from_utf8_lossy(body);
    let mut notes = Notes(Vec::new());
    let mut session = Session::default();
    let mut medias: Vec<Media> = Vec::new();
    // Inside a media that is kept (Some), dropped (None after a bad `m=`), or
    // before any (the session scope).
    let mut current: Option<Option<usize>> = None;
    let mut ignored_medias = 0usize;

    for raw in text.split(['\n', '\r']) {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.len() > MAX_LINE {
            notes.say("a line longer than the bound was dropped");
            continue;
        }
        let mut chars = line.chars();
        let (Some(kind), Some('=')) = (chars.next(), chars.next()) else {
            notes.say("a line that is no `x=value` was dropped");
            continue;
        };
        let value = line.get(2..).unwrap_or_default().trim();
        if kind == 'm' {
            current = Some(match media_line(value, &mut notes) {
                Some(_) if medias.len() >= MAX_MEDIAS => {
                    ignored_medias += 1;
                    None
                }
                Some(line) => {
                    medias.push(Media { line, ..Media::default() });
                    Some(medias.len() - 1)
                }
                None => None,
            });
            continue;
        }
        match current {
            // A media that was dropped: its lines go with it.
            Some(None) => {}
            Some(Some(index)) => {
                if let Some(media) = medias.get_mut(index) {
                    media_scope(media, kind, value, &mut notes);
                }
            }
            None => session_scope(&mut session, kind, value, &mut notes),
        }
    }
    if ignored_medias > 0 {
        notes.say("medias past the bound were dropped");
    }
    render(session, medias, notes)
}

fn session_scope(session: &mut Session, kind: char, value: &str, notes: &mut Notes) {
    match kind {
        'v' | 'i' | 'u' | 'e' | 'p' | 'b' | 'z' | 'k' | 'r' => {}
        'o' => {
            if session.origin.is_none() {
                match origin(value) {
                    Some(origin) => session.origin = Some(origin),
                    None => notes.say("an unreadable `o=` was replaced"),
                }
            } else {
                notes.say("a repeated `o=` was dropped");
            }
        }
        's' => {
            if session.name.is_none() {
                session.name = Some(if value.is_empty() { "-".to_owned() } else { value.to_owned() });
            } else {
                notes.say("a repeated `s=` was dropped");
            }
        }
        'c' => {
            if session.connection.is_some() {
                notes.say("a repeated `c=` was dropped");
            } else if let Some(connection) = connection(value) {
                session.connection = Some(connection);
            } else {
                notes.say("an unreadable `c=` was dropped");
            }
        }
        't' => match time(value) {
            Some(time) => session.times.push(time),
            None => notes.say("an unreadable `t=` was dropped"),
        },
        'a' => keep_attribute(&mut session.attributes, value, notes),
        _ => notes.say("a line of an unknown kind was dropped"),
    }
}

fn media_scope(media: &mut Media, kind: char, value: &str, notes: &mut Notes) {
    match kind {
        'c' => {
            if media.connection.is_some() {
                notes.say("a repeated `c=` was dropped");
            } else if let Some(connection) = connection(value) {
                media.connection = Some(connection);
            } else {
                notes.say("an unreadable `c=` was dropped");
            }
        }
        'a' => keep_attribute(&mut media.attributes, value, notes),
        // `b=AS:n` and the rest: nothing here reads them, and a bad one stops
        // the strict parser.
        'b' | 'i' | 'k' => {}
        _ => notes.say("a line of an unknown kind was dropped"),
    }
}

fn keep_attribute(attributes: &mut Vec<String>, value: &str, notes: &mut Notes) {
    if value.is_empty() {
        notes.say("an empty `a=` was dropped");
    } else if attributes.len() >= MAX_ATTRIBUTES {
        notes.say("attributes past the bound were dropped");
    } else {
        attributes.push(format!("a={value}"));
    }
}

/// `o=<user> <id> <version> IN IP4|IP6 <address>`, or `None`.
fn origin(value: &str) -> Option<String> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    let [user, id, version, net, addr, address] = parts.as_slice() else { return None };
    let (true, true) = (id.parse::<u64>().is_ok(), version.parse::<u64>().is_ok()) else { return None };
    net.eq_ignore_ascii_case("IN").then_some(())?;
    (addr.eq_ignore_ascii_case("IP4") || addr.eq_ignore_ascii_case("IP6")).then_some(())?;
    Some(format!("{user} {id} {version} IN {} {address}", addr.to_ascii_uppercase()))
}

/// `c=IN IP4|IP6 <address>`, or `None`.
fn connection(value: &str) -> Option<String> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    let [net, addr, address] = parts.as_slice() else { return None };
    net.eq_ignore_ascii_case("IN").then_some(())?;
    (addr.eq_ignore_ascii_case("IP4") || addr.eq_ignore_ascii_case("IP6")).then_some(())?;
    Some(format!("IN {} {address}", addr.to_ascii_uppercase()))
}

/// `t=<start> <stop>`, or `None`.
fn time(value: &str) -> Option<String> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    let [start, stop] = parts.as_slice() else { return None };
    let (Ok(start), Ok(stop)) = (start.parse::<u64>(), stop.parse::<u64>()) else { return None };
    Some(format!("{start} {stop}"))
}

/// `m=<media> <port>[/<n>] <proto> <fmt>...`, with a port that is no number
/// made 0; `None` when too short to be one.
fn media_line(value: &str, notes: &mut Notes) -> Option<String> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    let [media, port, proto, formats @ ..] = parts.as_slice() else {
        notes.say("a media line with too few fields was dropped with its media");
        return None;
    };
    if formats.is_empty() || !media.chars().all(|c| c.is_ascii_alphanumeric()) {
        notes.say("a media line with too few fields was dropped with its media");
        return None;
    }
    let port_ok = port.split('/').all(|p| p.parse::<u16>().is_ok()) && !port.is_empty();
    let port = if port_ok {
        (*port).to_owned()
    } else {
        notes.say("a media port that is no number was made 0");
        "0".to_owned()
    };
    Some(format!("m={media} {port} {proto} {}", formats.join(" ")))
}

fn render(session: Session, medias: Vec<Media>, notes: Notes) -> Repaired {
    let mut notes = notes.0;
    let mut text = String::with_capacity(512);
    let mut line = |s: &str| {
        text.push_str(s);
        text.push_str("\r\n");
    };
    line("v=0");
    match &session.origin {
        Some(origin) => line(&format!("o={origin}")),
        None => {
            notes.push("a missing `o=` was added");
            line("o=- 0 0 IN IP4 0.0.0.0");
        }
    }
    match &session.name {
        Some(name) => line(&format!("s={name}")),
        None => {
            notes.push("a missing `s=` was added");
            line("s=-");
        }
    }
    if let Some(connection) = &session.connection {
        line(&format!("c={connection}"));
    }
    if session.times.is_empty() {
        notes.push("a missing `t=` was added");
        line("t=0 0");
    }
    for time in &session.times {
        line(&format!("t={time}"));
    }
    for attribute in &session.attributes {
        line(attribute);
    }
    for media in &medias {
        line(&media.line);
        if let Some(connection) = &media.connection {
            line(&format!("c={connection}"));
        }
        for attribute in &media.attributes {
            line(attribute);
        }
    }
    notes.dedup();
    Repaired { text, notes, medias: medias.len() }
}

#[cfg(test)]
#[path = "sdp_repair_tests.rs"]
mod tests;
