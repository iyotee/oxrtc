//! The canonical text of a parsed playlist: LF line ends, every value in force
//! written where it changes, durations in whole microseconds. Parsing it again
//! gives the same playlist (the fuzz harness holds that), which is also how
//! the tests write playlists of a shape no encoder produces.

use std::fmt::Write as _;

use crate::master::{Master, RenditionType};
use crate::media::{ByteRange, DateRange, Key, KeyMethod, Map, MarkerKind, Media, PlaylistType};
use crate::text::hex_text;
use crate::time;
use crate::write_ll::{hint_line, part_line, report_line, server_control_line, skip_line};

pub(crate) fn quote(value: &str) -> String {
    format!("\"{value}\"")
}

/// A value of an attribute whose quoting the model does not keep.
fn loose(value: &str) -> String {
    if value.contains([',', ' ']) { quote(value) } else { value.to_owned() }
}

pub(crate) fn seconds(micros: u64) -> String {
    format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

pub(crate) fn range(r: &ByteRange) -> String {
    format!("{}@{}", r.length, r.offset)
}

fn key_line(tag: &str, key: &Key) -> String {
    let method = match &key.method {
        KeyMethod::None => "NONE".to_owned(),
        KeyMethod::Aes128 => "AES-128".to_owned(),
        KeyMethod::SampleAes => "SAMPLE-AES".to_owned(),
        KeyMethod::SampleAesCtr => "SAMPLE-AES-CTR".to_owned(),
        KeyMethod::Other(other) => quote(other),
    };
    let mut line = format!("#{tag}:METHOD={method}");
    if let Some(uri) = &key.uri {
        let _ = write!(line, ",URI={}", quote(uri));
    }
    if let Some(iv) = &key.iv {
        let _ = write!(line, ",IV={}", hex_text(iv));
    }
    if let Some(format) = &key.key_format {
        let _ = write!(line, ",KEYFORMAT={}", quote(format));
    }
    if let Some(versions) = &key.key_format_versions {
        let _ = write!(line, ",KEYFORMATVERSIONS={}", quote(versions));
    }
    line
}

fn daterange_line(d: &DateRange) -> String {
    let mut line = format!("#EXT-X-DATERANGE:ID={}", quote(&d.id));
    let mut put = |name: &str, value: String| {
        let _ = write!(line, ",{name}={value}");
    };
    if let Some(class) = &d.class {
        put("CLASS", quote(class));
    }
    put("START-DATE", quote(&d.start_date));
    if let Some(end) = &d.end_date {
        put("END-DATE", quote(end));
    }
    if let Some(us) = d.duration_us {
        put("DURATION", seconds(us));
    }
    if let Some(us) = d.planned_duration_us {
        put("PLANNED-DURATION", seconds(us));
    }
    if let Some(cue) = &d.cue {
        put("CUE", quote(cue));
    }
    for (name, value) in [("SCTE35-CMD", &d.scte35_cmd), ("SCTE35-OUT", &d.scte35_out), ("SCTE35-IN", &d.scte35_in)] {
        if let Some(value) = value {
            put(name, loose(value));
        }
    }
    if d.end_on_next {
        put("END-ON-NEXT", "YES".to_owned());
    }
    for extra in &d.extra {
        put(&extra.name, if extra.quoted { quote(&extra.value) } else { loose(&extra.value) });
    }
    line
}

/// The tags in force that have been written, so that each is written where it
/// changes.
#[derive(Default)]
struct InForce<'a> {
    map: Option<&'a Map>,
    keys: Option<&'a [Key]>,
    bitrate: Option<u64>,
}

impl<'a> InForce<'a> {
    fn write(&mut self, out: &mut String, map: Option<&'a Map>, keys: &'a [Key], bitrate: Option<u64>) {
        if self.map != map {
            if let Some(m) = map {
                let _ = write!(out, "#EXT-X-MAP:URI={}", quote(&m.uri));
                if let Some(r) = &m.byte_range {
                    let _ = write!(out, ",BYTERANGE={}", quote(&range(r)));
                }
                out.push('\n');
            }
            self.map = map;
        }
        if self.keys != Some(keys) {
            for key in keys {
                out.push_str(&key_line("EXT-X-KEY", key));
                out.push('\n');
            }
            self.keys = Some(keys);
        }
        if self.bitrate != bitrate {
            if let Some(b) = bitrate {
                let _ = writeln!(out, "#EXT-X-BITRATE:{b}");
            }
            self.bitrate = bitrate;
        }
    }
}

impl Media {
    /// The canonical text of this playlist.
    pub fn to_text(&self) -> String {
        let mut out = String::from("#EXTM3U\n");
        if let Some(v) = self.version {
            let _ = writeln!(out, "#EXT-X-VERSION:{v}");
        }
        if let Some(t) = self.target_duration {
            let _ = writeln!(out, "#EXT-X-TARGETDURATION:{t}");
        }
        let _ = writeln!(out, "#EXT-X-MEDIA-SEQUENCE:{}", self.media_sequence);
        if self.discontinuity_sequence != 0 {
            let _ = writeln!(out, "#EXT-X-DISCONTINUITY-SEQUENCE:{}", self.discontinuity_sequence);
        }
        match self.playlist_type {
            Some(PlaylistType::Vod) => out.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n"),
            Some(PlaylistType::Event) => out.push_str("#EXT-X-PLAYLIST-TYPE:EVENT\n"),
            None => {}
        }
        if self.independent_segments {
            out.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
        }
        if self.iframes_only {
            out.push_str("#EXT-X-I-FRAMES-ONLY\n");
        }
        if let Some(control) = &self.server_control {
            out.push_str(&server_control_line(control));
            out.push('\n');
        }
        if let Some(us) = self.part_target_us {
            let _ = writeln!(out, "#EXT-X-PART-INF:PART-TARGET={}", seconds(us));
        }
        if let Some(start) = &self.start {
            let sign = if start.time_offset_us < 0 { "-" } else { "" };
            let _ = write!(out, "#EXT-X-START:TIME-OFFSET={sign}{}", seconds(start.time_offset_us.unsigned_abs()));
            out.push_str(if start.precise { ",PRECISE=YES\n" } else { "\n" });
        }
        for d in &self.dateranges {
            out.push_str(&daterange_line(d));
            out.push('\n');
        }
        if let Some(skip) = &self.skip {
            out.push_str(&skip_line(skip));
            out.push('\n');
        }
        let mut markers = self.markers.iter().peekable();
        let mut in_force = InForce::default();
        for (i, s) in self.segments.iter().enumerate() {
            while let Some(m) = markers.next_if(|m| m.before_segment <= i) {
                marker_line(&mut out, m.kind, &m.value);
            }
            if s.discontinuity {
                out.push_str("#EXT-X-DISCONTINUITY\n");
            }
            in_force.write(&mut out, s.map.as_deref(), &s.keys, s.bitrate_kbps);
            if let Some(us) = s.program_date_time_us {
                let _ = writeln!(out, "#EXT-X-PROGRAM-DATE-TIME:{}", time::format(us));
            }
            if s.gap {
                out.push_str("#EXT-X-GAP\n");
            }
            for part in &s.parts {
                part_line(&mut out, part);
            }
            if let Some(r) = &s.byte_range {
                let _ = writeln!(out, "#EXT-X-BYTERANGE:{}", range(r));
            }
            let _ = writeln!(out, "#EXTINF:{},{}", seconds(s.duration_us), s.title);
            let _ = writeln!(out, "{}", s.uri);
        }
        for m in markers {
            marker_line(&mut out, m.kind, &m.value);
        }
        if let Some(open) = &self.open {
            if open.discontinuity {
                out.push_str("#EXT-X-DISCONTINUITY\n");
            }
            in_force.write(&mut out, open.map.as_deref(), &open.keys, open.bitrate_kbps);
            if let Some(us) = open.program_date_time_us {
                let _ = writeln!(out, "#EXT-X-PROGRAM-DATE-TIME:{}", time::format(us));
            }
            if open.gap {
                out.push_str("#EXT-X-GAP\n");
            }
            for part in &open.parts {
                part_line(&mut out, part);
            }
        }
        for hint in &self.preload_hints {
            hint_line(&mut out, hint);
        }
        for report in &self.rendition_reports {
            report_line(&mut out, report);
        }
        if self.endlist {
            out.push_str("#EXT-X-ENDLIST\n");
        }
        out
    }
}

fn marker_line(out: &mut String, kind: MarkerKind, value: &str) {
    let name = match kind {
        MarkerKind::TwitchPrefetch => "EXT-X-TWITCH-PREFETCH",
        MarkerKind::CueOut => "EXT-X-CUE-OUT",
        MarkerKind::CueOutCont => "EXT-X-CUE-OUT-CONT",
        MarkerKind::CueIn => "EXT-X-CUE-IN",
        MarkerKind::Scte35 => "EXT-OATCLS-SCTE35",
    };
    if value.is_empty() {
        let _ = writeln!(out, "#{name}");
    } else {
        let _ = writeln!(out, "#{name}:{value}");
    }
}

/// `NAME=value` pairs joined by commas; absent ones skipped.
pub(crate) fn join(pairs: Vec<Option<String>>) -> String {
    pairs.into_iter().flatten().collect::<Vec<_>>().join(",")
}

fn opt_q(name: &str, value: Option<&String>) -> Option<String> {
    value.map(|v| format!("{name}={}", quote(v)))
}

impl Master {
    /// The canonical text of this playlist.
    pub fn to_text(&self) -> String {
        let mut out = String::from("#EXTM3U\n");
        if let Some(v) = self.version {
            let _ = writeln!(out, "#EXT-X-VERSION:{v}");
        }
        if self.independent_segments {
            out.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
        }
        if let Some(start) = &self.start {
            let sign = if start.time_offset_us < 0 { "-" } else { "" };
            let _ = write!(out, "#EXT-X-START:TIME-OFFSET={sign}{}", seconds(start.time_offset_us.unsigned_abs()));
            out.push_str(if start.precise { ",PRECISE=YES\n" } else { "\n" });
        }
        for r in &self.renditions {
            let kind = match r.kind {
                RenditionType::Audio => "AUDIO",
                RenditionType::Video => "VIDEO",
                RenditionType::Subtitles => "SUBTITLES",
                RenditionType::ClosedCaptions => "CLOSED-CAPTIONS",
            };
            let yes = |name: &str, on: bool| on.then(|| format!("{name}=YES"));
            let line = join(vec![
                Some(format!("TYPE={kind}")),
                Some(format!("GROUP-ID={}", quote(&r.group_id))),
                Some(format!("NAME={}", quote(&r.name))),
                opt_q("LANGUAGE", r.language.as_ref()),
                opt_q("ASSOC-LANGUAGE", r.assoc_language.as_ref()),
                yes("DEFAULT", r.default),
                yes("AUTOSELECT", r.autoselect),
                yes("FORCED", r.forced),
                opt_q("CHANNELS", r.channels.as_ref()),
                opt_q("URI", r.uri.as_ref()),
                opt_q("INSTREAM-ID", r.instream_id.as_ref()),
                opt_q("CHARACTERISTICS", r.characteristics.as_ref()),
            ]);
            let _ = writeln!(out, "#EXT-X-MEDIA:{line}");
        }
        for v in &self.variants {
            let line = join(vec![
                Some(format!("BANDWIDTH={}", v.bandwidth)),
                v.average_bandwidth.map(|b| format!("AVERAGE-BANDWIDTH={b}")),
                opt_q("CODECS", v.codecs.as_ref()),
                opt_q("SUPPLEMENTAL-CODECS", v.supplemental_codecs.as_ref()),
                v.resolution.map(|(w, h)| format!("RESOLUTION={w}x{h}")),
                v.frame_rate_milli.map(|m| format!("FRAME-RATE={}.{:03}", m / 1000, m % 1000)),
                opt_q("VIDEO-RANGE", v.video_range.as_ref()),
                opt_q("HDCP-LEVEL", v.hdcp_level.as_ref()),
                opt_q("AUDIO", v.audio.as_ref()),
                opt_q("VIDEO", v.video.as_ref()),
                opt_q("SUBTITLES", v.subtitles.as_ref()),
                v.closed_captions.as_ref().map(|c| match c {
                    Some(group) => format!("CLOSED-CAPTIONS={}", quote(group)),
                    None => "CLOSED-CAPTIONS=NONE".to_owned(),
                }),
            ]);
            let _ = writeln!(out, "#EXT-X-STREAM-INF:{line}\n{}", v.uri);
        }
        for v in &self.iframe_variants {
            let line = join(vec![
                Some(format!("BANDWIDTH={}", v.bandwidth)),
                v.average_bandwidth.map(|b| format!("AVERAGE-BANDWIDTH={b}")),
                opt_q("CODECS", v.codecs.as_ref()),
                v.resolution.map(|(w, h)| format!("RESOLUTION={w}x{h}")),
                opt_q("VIDEO-RANGE", v.video_range.as_ref()),
                opt_q("HDCP-LEVEL", v.hdcp_level.as_ref()),
                opt_q("VIDEO", v.video.as_ref()),
                Some(format!("URI={}", quote(&v.uri))),
            ]);
            let _ = writeln!(out, "#EXT-X-I-FRAME-STREAM-INF:{line}");
        }
        for d in &self.session_data {
            let line = join(vec![
                Some(format!("DATA-ID={}", quote(&d.data_id))),
                opt_q("VALUE", d.value.as_ref()),
                opt_q("URI", d.uri.as_ref()),
                opt_q("LANGUAGE", d.language.as_ref()),
            ]);
            let _ = writeln!(out, "#EXT-X-SESSION-DATA:{line}");
        }
        for key in &self.session_keys {
            out.push_str(&key_line("EXT-X-SESSION-KEY", key));
            out.push('\n');
        }
        if let Some(c) = &self.content_steering {
            let line = join(vec![
                Some(format!("SERVER-URI={}", quote(&c.server_uri))),
                opt_q("PATHWAY-ID", c.pathway_id.as_ref()),
            ]);
            let _ = writeln!(out, "#EXT-X-CONTENT-STEERING:{line}");
        }
        out
    }
}
