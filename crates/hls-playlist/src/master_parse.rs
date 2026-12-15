//! The multivariant playlist parser.

use crate::attr::Attrs;
use crate::define::{Context, Variables};
use crate::error::ParseError;
use crate::limits::Limits;
use crate::master::{ContentSteering, IframeVariant, Master, Rendition, RenditionType, SessionData, Variant};
use crate::media::{Quirks, Start};
use crate::media_parse::key_from;
use crate::parse::split_tag;
use crate::text::{self, Lines};

pub(crate) fn parse(text: &str, limits: &Limits, ctx: &Context<'_>, quirks: Quirks) -> Result<Master, ParseError> {
    let mut master = Master { quirks, ..Master::default() };
    let mut vars = Variables::default();
    let mut pending: Option<Variant> = None;
    let mut saw_version = false;
    for (no, raw) in Lines::new(text) {
        if raw.is_empty() {
            continue;
        }
        if raw.len() > limits.max_line {
            return Err(ParseError::line(no, "a line that is too long"));
        }
        if let Some(rest) = raw.strip_prefix("#EXT-X-DEFINE:") {
            let attrs = attrs_of(rest, limits, no)?;
            vars.define(&attrs, ctx, limits, no)?;
            continue;
        }
        let line = vars.substitute(raw, limits, no)?;
        let Some(body) = line.strip_prefix('#') else {
            // The URI line of the variant before it.
            if let Some(mut variant) = pending.take() {
                if master.variants.len() >= limits.max_variants {
                    return Err(ParseError::Limit { what: "variants", limit: limits.max_variants });
                }
                variant.uri = line.into_owned();
                master.variants.push(variant);
            } else {
                master.quirks.stray_uris += 1;
            }
            continue;
        };
        if !body.starts_with("EXT") {
            continue;
        }
        let (name, value) = split_tag(body);
        if pending.take().is_some() {
            // A variant whose URI line never came.
            master.variants_without_uri += 1;
        }
        saw_version |= name == "EXT-X-VERSION";
        match name {
            "EXT-X-STREAM-INF" => pending = Some(variant(&attrs_of(value, limits, no)?)),
            "EXT-X-I-FRAME-STREAM-INF" => {
                if master.iframe_variants.len() >= limits.max_variants {
                    return Err(ParseError::Limit { what: "keyframe variants", limit: limits.max_variants });
                }
                if let Some(v) = iframe_variant(&attrs_of(value, limits, no)?) {
                    master.iframe_variants.push(v);
                }
            }
            "EXT-X-MEDIA" => {
                if master.renditions.len() >= limits.max_variants {
                    return Err(ParseError::Limit { what: "renditions", limit: limits.max_variants });
                }
                if let Some(r) = rendition(&attrs_of(value, limits, no)?) {
                    master.renditions.push(r);
                }
            }
            "EXT-X-SESSION-DATA" => {
                let attrs = attrs_of(value, limits, no)?;
                if let Some(id) = attrs.str("DATA-ID") {
                    let own = |n: &str| attrs.str(n).map(str::to_owned);
                    master.session_data.push(SessionData {
                        data_id: id.to_owned(),
                        value: own("VALUE"),
                        uri: own("URI"),
                        language: own("LANGUAGE"),
                    });
                }
            }
            "EXT-X-SESSION-KEY" => master.session_keys.push(key_from(&attrs_of(value, limits, no)?, no)?),
            "EXT-X-CONTENT-STEERING" => {
                let attrs = attrs_of(value, limits, no)?;
                if let Some(uri) = attrs.str("SERVER-URI") {
                    master.content_steering = Some(ContentSteering {
                        server_uri: uri.to_owned(),
                        pathway_id: attrs.str("PATHWAY-ID").map(str::to_owned),
                    });
                }
            }
            "EXT-X-VERSION" => master.version = text::uint(value).and_then(|v| u8::try_from(v).ok()),
            "EXT-X-INDEPENDENT-SEGMENTS" => master.independent_segments = true,
            "EXT-X-START" => {
                let attrs = attrs_of(value, limits, no)?;
                if let Some(offset) = attrs.str("TIME-OFFSET").and_then(text::signed_micros) {
                    master.start = Some(Start { time_offset_us: offset, precise: attrs.yes("PRECISE") });
                }
            }
            _ => {}
        }
    }
    if pending.is_some() {
        master.variants_without_uri += 1;
    }
    master.quirks.no_version = !saw_version;
    master.variables = vars.into_list();
    Ok(master)
}

fn attrs_of<'a>(value: &'a str, limits: &Limits, no: usize) -> Result<Attrs<'a>, ParseError> {
    Attrs::parse(value, limits.max_attributes).map_err(|e| ParseError::line(no, e.reason()))
}

fn variant(attrs: &Attrs<'_>) -> Variant {
    let own = |name: &str| attrs.str(name).map(str::to_owned);
    Variant {
        uri: String::new(),
        bandwidth: attrs.u64("BANDWIDTH").unwrap_or(0),
        average_bandwidth: attrs.u64("AVERAGE-BANDWIDTH"),
        codecs: own("CODECS"),
        supplemental_codecs: own("SUPPLEMENTAL-CODECS"),
        resolution: attrs.get("RESOLUTION").and_then(|a| a.as_resolution()),
        frame_rate_milli: attrs.get("FRAME-RATE").and_then(|a| a.as_milli()).and_then(|m| u32::try_from(m).ok()),
        video_range: own("VIDEO-RANGE"),
        hdcp_level: own("HDCP-LEVEL"),
        audio: own("AUDIO"),
        video: own("VIDEO"),
        subtitles: own("SUBTITLES"),
        closed_captions: attrs.get("CLOSED-CAPTIONS").map(|a| if a.quoted { Some(a.value.to_owned()) } else { None }),
    }
}

fn iframe_variant(attrs: &Attrs<'_>) -> Option<IframeVariant> {
    let own = |name: &str| attrs.str(name).map(str::to_owned);
    Some(IframeVariant {
        uri: own("URI")?,
        bandwidth: attrs.u64("BANDWIDTH").unwrap_or(0),
        average_bandwidth: attrs.u64("AVERAGE-BANDWIDTH"),
        codecs: own("CODECS"),
        resolution: attrs.get("RESOLUTION").and_then(|a| a.as_resolution()),
        video_range: own("VIDEO-RANGE"),
        hdcp_level: own("HDCP-LEVEL"),
        video: own("VIDEO"),
    })
}

fn rendition(attrs: &Attrs<'_>) -> Option<Rendition> {
    let own = |name: &str| attrs.str(name).map(str::to_owned);
    let kind = match attrs.str("TYPE")? {
        "AUDIO" => RenditionType::Audio,
        "VIDEO" => RenditionType::Video,
        "SUBTITLES" => RenditionType::Subtitles,
        "CLOSED-CAPTIONS" => RenditionType::ClosedCaptions,
        _ => return None,
    };
    Some(Rendition {
        kind,
        group_id: own("GROUP-ID")?,
        name: own("NAME").unwrap_or_default(),
        language: own("LANGUAGE"),
        assoc_language: own("ASSOC-LANGUAGE"),
        default: attrs.yes("DEFAULT"),
        autoselect: attrs.yes("AUTOSELECT"),
        forced: attrs.yes("FORCED"),
        channels: own("CHANNELS"),
        uri: own("URI"),
        instream_id: own("INSTREAM-ID"),
        characteristics: own("CHARACTERISTICS"),
    })
}
