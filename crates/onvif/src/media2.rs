//! Media2 (ver20) messages (F18 OVA3): `GetProfiles`, `GetStreamUri` and
//! `GetSnapshotUri`. Media2 answers are flatter than Media's: the address is
//! a bare `Uri`, with no `MediaUri` wrapper and no validity fields.

use crate::encoder::MediaVersion;
use crate::media::ProfileList;
use crate::op::{Operation, expect_request, expect_response, open_root};
use crate::profile::{parse_profile, write_profile};
use crate::svc_caps::service_capabilities_op;
use crate::tree::Node;
use crate::value::{Error, MAX_ENTRIES, MAX_PROFILES, NodeExt, clean_uri, limited};
use crate::writer::{Writer, ns};

/// The request of `GetProfiles`: one profile by token and/or the
/// configuration kinds to include (`All`, `VideoSource`, `VideoEncoder`...).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfilesRequest {
    /// The profile wanted; all of them when absent.
    pub token: Option<String>,
    /// Configuration kinds to include; the profiles come bare when empty.
    pub types: Vec<String>,
}

impl ProfilesRequest {
    /// Every profile with every configuration (`Type=All`).
    pub fn all() -> ProfilesRequest {
        ProfilesRequest { token: None, types: vec!["All".into()] }
    }
}

/// `tr2` `Protocol` of `GetStreamUri`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Protocol {
    /// `RtspUnicast`: RTP over UDP.
    RtspUnicast,
    /// `RtspMulticast`.
    RtspMulticast,
    /// `RTSP`: RTP interleaved in the RTSP connection (TCP).
    #[default]
    Rtsp,
    /// `RtspOverHttp`.
    RtspOverHttp,
    /// Any other name (the WebSocket variants among them), as written.
    Other(String),
}

impl Protocol {
    /// The wire name.
    pub fn as_str(&self) -> &str {
        match self {
            Protocol::RtspUnicast => "RtspUnicast",
            Protocol::RtspMulticast => "RtspMulticast",
            Protocol::Rtsp => "RTSP",
            Protocol::RtspOverHttp => "RtspOverHttp",
            Protocol::Other(s) => s,
        }
    }

    /// Reads a protocol name, in any case.
    pub fn parse(text: &str) -> Protocol {
        let t = text.trim();
        [Protocol::RtspUnicast, Protocol::RtspMulticast, Protocol::Rtsp, Protocol::RtspOverHttp]
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(t))
            .unwrap_or_else(|| Protocol::Other(t.to_string()))
    }
}

/// The request of `GetStreamUri`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamUriRequest {
    /// The profile to stream.
    pub profile_token: String,
    /// The protocol wanted.
    pub protocol: Protocol,
}

fn profile_token(body: &Node) -> Result<String, Error> {
    body.kid_text("ProfileToken").map(str::to_string).ok_or(Error::Missing("ProfileToken"))
}

fn uri_response(local: &str, uri: &str) -> String {
    let mut w = Writer::new();
    let p = open_root(&mut w, ns::TR2, local);
    w.element(p, "Uri", &[], uri);
    w.close(p, local);
    w.finish()
}

fn uri_of(body: &Node) -> Result<String, Error> {
    // A ver10-shaped answer (`MediaUri/Uri`) is read too.
    let holder = body.kid("MediaUri").unwrap_or(body);
    holder.kid_text("Uri").map(clean_uri).filter(|u| !u.is_empty()).ok_or(Error::Missing("Uri"))
}

service_capabilities_op!(
    /// `GetServiceCapabilities` of the Media2 service.
    GetServiceCapabilities,
    ns::TR2
);

/// `GetProfiles`.
pub struct GetProfiles;

impl Operation for GetProfiles {
    const NS: &'static str = ns::TR2;
    const NAME: &'static str = "GetProfiles";
    type Request = ProfilesRequest;
    type Response = ProfileList;

    fn build_request(req: &ProfilesRequest) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        if let Some(t) = &req.token {
            w.element("tr2", "Token", &[], t);
        }
        for t in &req.types {
            w.element("tr2", "Type", &[], t);
        }
        w.close("tr2", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<ProfilesRequest, Error> {
        expect_request::<Self>(body)?;
        // `Type` is repeated, and each may itself be a list (`xs:list`).
        // A client sends at most a few (`All`, `VideoSource`...); a hostile one
        // may pack tens of thousands of words into a document, so the list is
        // cut like every other list this crate reads.
        let types = body
            .kids("Type")
            .flat_map(|t| t.text_of().split_whitespace().map(str::to_string))
            .take(MAX_ENTRIES)
            .collect();
        Ok(ProfilesRequest { token: body.kid_text("Token").map(str::to_string), types })
    }

    fn build_response(resp: &ProfileList) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetProfilesResponse");
        for p in &resp.profiles {
            write_profile(&mut w, "tr2", "Profiles", MediaVersion::V20, p);
        }
        w.close("tr2", "GetProfilesResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<ProfileList, Error> {
        expect_response::<Self>(body)?;
        let (profiles, truncated) = limited(body.kids("Profiles").map(parse_profile), MAX_PROFILES);
        Ok(ProfileList { profiles, truncated })
    }
}

/// `GetStreamUri`.
pub struct GetStreamUri;

impl Operation for GetStreamUri {
    const NS: &'static str = ns::TR2;
    const NAME: &'static str = "GetStreamUri";
    type Request = StreamUriRequest;
    type Response = String;

    fn build_request(req: &StreamUriRequest) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        w.element("tr2", "Protocol", &[], req.protocol.as_str());
        w.element("tr2", "ProfileToken", &[], &req.profile_token);
        w.close("tr2", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<StreamUriRequest, Error> {
        expect_request::<Self>(body)?;
        let protocol = body.kid_text("Protocol").map(Protocol::parse).unwrap_or_default();
        Ok(StreamUriRequest { profile_token: profile_token(body)?, protocol })
    }

    fn build_response(resp: &String) -> String {
        uri_response("GetStreamUriResponse", resp)
    }

    fn parse_response(body: &Node) -> Result<String, Error> {
        expect_response::<Self>(body)?;
        uri_of(body)
    }
}

/// `GetSnapshotUri`.
pub struct GetSnapshotUri;

impl Operation for GetSnapshotUri {
    const NS: &'static str = ns::TR2;
    const NAME: &'static str = "GetSnapshotUri";
    type Request = String;
    type Response = String;

    fn build_request(token: &String) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        w.element("tr2", "ProfileToken", &[], token);
        w.close("tr2", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<String, Error> {
        expect_request::<Self>(body)?;
        profile_token(body)
    }

    fn build_response(resp: &String) -> String {
        uri_response("GetSnapshotUriResponse", resp)
    }

    fn parse_response(body: &Node) -> Result<String, Error> {
        expect_response::<Self>(body)?;
        uri_of(body)
    }
}
