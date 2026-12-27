//! Media (ver10) messages (F18 OVA3): `GetProfiles`, `GetProfile`,
//! `GetStreamUri` and `GetSnapshotUri`. The video and audio sources and
//! encoders, their options and the metadata configurations are in
//! `media_cfg` (next step); Media2 is [`crate::media2`].

use crate::encoder::MediaVersion;
use crate::op::{Operation, expect_request, expect_response, open_root};
use crate::profile::{Profile, parse_profile, write_profile};
use crate::svc_caps::service_capabilities_op;
use crate::tree::Node;
use crate::value::{Error, MAX_PROFILES, NodeExt, bool_text, clean_uri, limited, parse_bool};
use crate::writer::{Writer, ns};

/// The profiles of one `GetProfiles` answer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileList {
    /// The profiles, at most [`MAX_PROFILES`] of them.
    pub profiles: Vec<Profile>,
    /// Whether the answer held more.
    pub truncated: bool,
}

/// `tt:StreamType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamType {
    /// `RTP-Unicast`.
    #[default]
    Unicast,
    /// `RTP-Multicast`.
    Multicast,
}

/// `tt:TransportProtocol`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportProtocol {
    /// `UDP`.
    #[default]
    Udp,
    /// `TCP`.
    Tcp,
    /// `RTSP` (RTP interleaved in the RTSP connection).
    Rtsp,
    /// `HTTP` (tunnelled).
    Http,
}

impl StreamType {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            StreamType::Unicast => "RTP-Unicast",
            StreamType::Multicast => "RTP-Multicast",
        }
    }
}

impl TransportProtocol {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            TransportProtocol::Udp => "UDP",
            TransportProtocol::Tcp => "TCP",
            TransportProtocol::Rtsp => "RTSP",
            TransportProtocol::Http => "HTTP",
        }
    }

    fn parse(text: &str) -> Option<TransportProtocol> {
        [TransportProtocol::Udp, TransportProtocol::Tcp, TransportProtocol::Rtsp, TransportProtocol::Http]
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(text.trim()))
    }
}

/// The request of `GetStreamUri`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamUriRequest {
    /// The profile to stream.
    pub profile_token: String,
    /// Unicast or multicast.
    pub stream: StreamType,
    /// The transport the client wants.
    pub protocol: TransportProtocol,
}

/// A `tt:MediaUri`: the address and how long it holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaUri {
    /// The address, cleaned ([`clean_uri`]).
    pub uri: String,
    /// Whether it stops working once someone connects.
    pub invalid_after_connect: bool,
    /// Whether it stops working after a reboot.
    pub invalid_after_reboot: bool,
    /// How long it lasts, as the duration the camera wrote (`PT0S`).
    pub timeout: String,
}

impl MediaUri {
    /// A URI that holds forever.
    pub fn new(uri: impl Into<String>) -> MediaUri {
        MediaUri { uri: uri.into(), invalid_after_connect: false, invalid_after_reboot: false, timeout: "PT0S".into() }
    }
}

/// Reads a `MediaUri` from an answer's body: the `MediaUri` element, or the
/// body itself when a camera answers in Media2's flat shape.
pub fn parse_media_uri(body: &Node) -> Result<MediaUri, Error> {
    let holder = body.kid("MediaUri").unwrap_or(body);
    let uri = holder.kid_text("Uri").map(clean_uri).filter(|u| !u.is_empty()).ok_or(Error::Missing("Uri"))?;
    Ok(MediaUri {
        uri,
        invalid_after_connect: holder.kid_text("InvalidAfterConnect").and_then(parse_bool).unwrap_or(false),
        invalid_after_reboot: holder.kid_text("InvalidAfterReboot").and_then(parse_bool).unwrap_or(false),
        timeout: holder.kid_text("Timeout").unwrap_or("PT0S").to_string(),
    })
}

fn write_media_uri(w: &mut Writer, uri: &MediaUri) {
    w.open("trt", "MediaUri", &[]);
    w.element("tt", "Uri", &[], &uri.uri);
    w.element("tt", "InvalidAfterConnect", &[], bool_text(uri.invalid_after_connect));
    w.element("tt", "InvalidAfterReboot", &[], bool_text(uri.invalid_after_reboot));
    w.element("tt", "Timeout", &[], if uri.timeout.is_empty() { "PT0S" } else { &uri.timeout });
    w.close("trt", "MediaUri");
}

fn profile_token(body: &Node) -> Result<String, Error> {
    body.kid_text("ProfileToken").map(str::to_string).ok_or(Error::Missing("ProfileToken"))
}

fn token_request(local: &str, token: &str) -> String {
    let mut w = Writer::new();
    let p = open_root(&mut w, ns::TRT, local);
    w.element(p, "ProfileToken", &[], token);
    w.close(p, local);
    w.finish()
}

service_capabilities_op!(
    /// `GetServiceCapabilities` of the Media service.
    GetServiceCapabilities,
    ns::TRT
);

/// `GetProfiles`: no parameters; the answer lists every profile.
pub struct GetProfiles;

impl Operation for GetProfiles {
    const NS: &'static str = ns::TRT;
    const NAME: &'static str = "GetProfiles";
    type Request = ();
    type Response = ProfileList;

    fn build_request(_: &()) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        w.close("trt", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<(), Error> {
        expect_request::<Self>(body)
    }

    fn build_response(resp: &ProfileList) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetProfilesResponse");
        for p in &resp.profiles {
            write_profile(&mut w, "trt", "Profiles", MediaVersion::V10, p);
        }
        w.close("trt", "GetProfilesResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<ProfileList, Error> {
        expect_response::<Self>(body)?;
        let (profiles, truncated) = limited(body.kids("Profiles").map(parse_profile), MAX_PROFILES);
        Ok(ProfileList { profiles, truncated })
    }
}

/// `GetProfile`: one profile by token.
pub struct GetProfile;

impl Operation for GetProfile {
    const NS: &'static str = ns::TRT;
    const NAME: &'static str = "GetProfile";
    type Request = String;
    type Response = Profile;

    fn build_request(token: &String) -> String {
        token_request(Self::NAME, token)
    }

    fn parse_request(body: &Node) -> Result<String, Error> {
        expect_request::<Self>(body)?;
        profile_token(body)
    }

    fn build_response(resp: &Profile) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetProfileResponse");
        write_profile(&mut w, "trt", "Profile", MediaVersion::V10, resp);
        w.close("trt", "GetProfileResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<Profile, Error> {
        expect_response::<Self>(body)?;
        // A camera that answers `GetProfile` in `GetProfiles`' shape names the
        // element `Profiles`.
        let node = body.kid("Profile").or_else(|| body.kid("Profiles")).ok_or(Error::Missing("Profile"))?;
        Ok(parse_profile(node))
    }
}

/// `GetStreamUri`: the RTSP (or other) address of a profile.
pub struct GetStreamUri;

impl Operation for GetStreamUri {
    const NS: &'static str = ns::TRT;
    const NAME: &'static str = "GetStreamUri";
    type Request = StreamUriRequest;
    type Response = MediaUri;

    fn build_request(req: &StreamUriRequest) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, Self::NAME);
        w.open("trt", "StreamSetup", &[]);
        w.element("tt", "Stream", &[], req.stream.as_str());
        w.open("tt", "Transport", &[]);
        w.element("tt", "Protocol", &[], req.protocol.as_str());
        w.close("tt", "Transport");
        w.close("trt", "StreamSetup");
        w.element("trt", "ProfileToken", &[], &req.profile_token);
        w.close("trt", Self::NAME);
        w.finish()
    }

    fn parse_request(body: &Node) -> Result<StreamUriRequest, Error> {
        expect_request::<Self>(body)?;
        let setup = body.kid("StreamSetup");
        let stream = match setup.and_then(|s| s.kid_text("Stream")) {
            Some(t) if t.eq_ignore_ascii_case("RTP-Multicast") => StreamType::Multicast,
            _ => StreamType::Unicast,
        };
        let protocol = setup
            .and_then(|s| s.path(&["Transport", "Protocol"]))
            .map(Node::text_of)
            .and_then(TransportProtocol::parse)
            .unwrap_or_default();
        Ok(StreamUriRequest { profile_token: profile_token(body)?, stream, protocol })
    }

    fn build_response(resp: &MediaUri) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetStreamUriResponse");
        write_media_uri(&mut w, resp);
        w.close("trt", "GetStreamUriResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<MediaUri, Error> {
        expect_response::<Self>(body)?;
        parse_media_uri(body)
    }
}

/// `GetSnapshotUri`: the address of a JPEG of a profile.
pub struct GetSnapshotUri;

impl Operation for GetSnapshotUri {
    const NS: &'static str = ns::TRT;
    const NAME: &'static str = "GetSnapshotUri";
    type Request = String;
    type Response = MediaUri;

    fn build_request(token: &String) -> String {
        token_request(Self::NAME, token)
    }

    fn parse_request(body: &Node) -> Result<String, Error> {
        expect_request::<Self>(body)?;
        profile_token(body)
    }

    fn build_response(resp: &MediaUri) -> String {
        let mut w = Writer::new();
        open_root(&mut w, Self::NS, "GetSnapshotUriResponse");
        write_media_uri(&mut w, resp);
        w.close("trt", "GetSnapshotUriResponse");
        w.finish()
    }

    fn parse_response(body: &Node) -> Result<MediaUri, Error> {
        expect_response::<Self>(body)?;
        parse_media_uri(body)
    }
}
