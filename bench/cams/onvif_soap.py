"""The SOAP side of the bench's ONVIF fixture camera (cams/onvif_camera.py): what a request asks and what a device answers.

No socket here: the functions take bytes and strings and give bytes and strings, so the tests (tests/test_onvif.py) hold
them without a network. The answers are written from ONVIF's schemas (Device, Media and Media2 WSDL, the schema
`tt:`), in the order the strict deserializer of onvif-zeep-async 4.3.0 wants - the one Home Assistant uses - and the
fixture is itself called by that library and by go2rtc's client in the lane's proofs.

Authentication is checked here too: WS-Security UsernameToken (PasswordDigest and PasswordText), HTTP Digest (RFC 7616,
MD5 and SHA-256) and Basic. Each is a different thing a real camera asks for, and a client that cannot do all of them is
a client that fails on somebody's camera.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import re
import secrets
import time
import xml.etree.ElementTree as ET
from datetime import UTC, datetime
from xml.sax.saxutils import escape

NS = {
    "s": "http://www.w3.org/2003/05/soap-envelope",
    "tt": "http://www.onvif.org/ver10/schema",
    "tds": "http://www.onvif.org/ver10/device/wsdl",
    "trt": "http://www.onvif.org/ver10/media/wsdl",
    "tr2": "http://www.onvif.org/ver20/media/wsdl",
    "ter": "http://www.onvif.org/ver10/error",
    "wsse": "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd",
    "wsu": "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd",
}
SERVICE_BY_NS = {NS["tds"]: "device", NS["trt"]: "media", NS["tr2"]: "media2"}
PASSWORD_DIGEST = "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0#PasswordDigest"
#: The operations a camera answers without a credential (ONVIF Core 5.9: the clock is needed to compute a digest).
PRE_AUTH = frozenset({"GetSystemDateAndTime"})
#: How far a UsernameToken's Created may be from the device's clock (the window real cameras use).
CLOCK_WINDOW_S = 300
ENVELOPE = (
    '<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="{s}" xmlns:tt="{tt}" xmlns:tds="{tds}" '
    'xmlns:trt="{trt}" xmlns:tr2="{tr2}" xmlns:ter="{ter}"><s:Body>{{body}}</s:Body></s:Envelope>'.format(**NS)
)
MULTICAST = ("<tt:Multicast><tt:Address><tt:Type>IPv4</tt:Type><tt:IPv4Address>0.0.0.0</tt:IPv4Address></tt:Address>"
             "<tt:Port>0</tt:Port><tt:TTL>1</tt:TTL><tt:AutoStart>false</tt:AutoStart></tt:Multicast>")


class Request:
    """One parsed SOAP request: the service, the operation, the body element and the credential it carries."""

    def __init__(self, service: str, operation: str, body: ET.Element, security: dict | None):
        self.service, self.operation, self.body, self.security = service, operation, body, security

    def text(self, local: str) -> str | None:
        """The text of the first descendant of the body whose local name is `local` (a token, a configuration)."""
        for el in self.body.iter():
            if el.tag.rsplit("}", 1)[-1] == local:
                return (el.text or "").strip()
        return None


def parse_request(raw: bytes) -> Request | None:
    """The request in `raw`, or None for anything that is not a SOAP envelope with an operation in its Body."""
    try:
        root = ET.fromstring(raw)
    except ET.ParseError:
        return None
    body = root.find(f"{{{NS['s']}}}Body")
    if body is None or len(body) == 0:
        return None
    op = body[0]
    namespace, _, local = op.tag.partition("}")
    if not local:
        return None
    return Request(SERVICE_BY_NS.get(namespace.lstrip("{"), "unknown"), local, op, _security(root))


def _security(root: ET.Element) -> dict | None:
    token = root.find(f".//{{{NS['wsse']}}}UsernameToken")
    if token is None:
        return None

    def get(name: str, space: str = "wsse") -> str | None:
        el = token.find(f"{{{NS[space]}}}{name}")
        return None if el is None else (el.text or "").strip()

    password = token.find(f"{{{NS['wsse']}}}Password")
    return {"username": get("Username"), "password": None if password is None else (password.text or "").strip(),
            "digest": password is not None and (password.get("Type") or "").endswith("#PasswordDigest"),
            "nonce": get("Nonce"), "created": get("Created", "wsu")}


def wsse_digest(nonce_raw: bytes, created: str, password: str) -> str:
    """PasswordDigest = Base64(SHA-1(nonce + created + password)), the nonce as bytes (WS-Security UsernameToken 1.0)."""
    return base64.b64encode(hashlib.sha1(nonce_raw + created.encode() + password.encode()).digest()).decode()  # noqa: S324


def wsse_header(username: str, password: str, now: float | None = None) -> str:
    """The `<s:Header>` a client sends (go2rtc's: a PasswordDigest with a fresh nonce and the creation time)."""
    nonce = secrets.token_bytes(16)
    created = datetime.fromtimestamp(time.time() if now is None else now, UTC).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    return (f'<s:Header><wsse:Security xmlns:wsse="{NS["wsse"]}"><wsse:UsernameToken>'
            f"<wsse:Username>{escape(username)}</wsse:Username>"
            f'<wsse:Password Type="{PASSWORD_DIGEST}">{wsse_digest(nonce, created, password)}</wsse:Password>'
            f"<wsse:Nonce>{base64.b64encode(nonce).decode()}</wsse:Nonce>"
            f'<wsu:Created xmlns:wsu="{NS["wsu"]}">{created}</wsu:Created>'
            "</wsse:UsernameToken></wsse:Security></s:Header>")


def wsse_ok(security: dict | None, username: str, password: str, now: float, allow_text: bool = True) -> bool:
    """Whether the UsernameToken is this device's credential, fresh by the device's own clock `now`."""
    if not security or security["username"] != username or security["password"] is None:
        return False
    if not security["digest"]:
        return allow_text and hmac.compare_digest(security["password"].encode(), password.encode())
    try:
        nonce = base64.b64decode(security["nonce"] or "", validate=True)
        created = datetime.strptime((security["created"] or "")[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=UTC)
    except ValueError:
        return False
    if abs(created.timestamp() - now) > CLOCK_WINDOW_S:
        return False
    return hmac.compare_digest(security["password"].encode(), wsse_digest(nonce, security["created"], password).encode())


# -- HTTP authentication -------------------------------------------------------

def parse_auth_params(value: str) -> dict[str, str]:
    """The `key=value` pairs of an `Authorization: Digest ...` header (quoted or bare values)."""
    return {k.lower(): (q if q else b) for k, q, b in re.findall(r'(\w+)=(?:"([^"]*)"|([^,\s]*))', value)}


def _hash(algorithm: str, text: str) -> str:
    return hashlib.new("sha256" if algorithm.upper().startswith("SHA-256") else "md5", text.encode()).hexdigest()


def digest_response(params: dict[str, str], method: str, username: str, password: str) -> str:
    """The `response` a client computes for the challenge `params` (RFC 7616, qop=auth)."""
    algorithm = params.get("algorithm", "MD5")
    ha1 = _hash(algorithm, f"{username}:{params['realm']}:{password}")
    ha2 = _hash(algorithm, f"{method}:{params['uri']}")
    return _hash(algorithm, f"{ha1}:{params['nonce']}:{params['nc']}:{params['cnonce']}:{params['qop']}:{ha2}")


def digest_ok(header: str, method: str, username: str, password: str, nonces: set[str]) -> bool:
    """Whether an `Authorization: Digest` header answers one of this device's nonces with its credential."""
    params = parse_auth_params(header[len("Digest "):]) if header.startswith("Digest ") else {}
    if params.get("username") != username or params.get("nonce") not in nonces or params.get("qop") != "auth":
        return False
    if not all(k in params for k in ("realm", "uri", "nc", "cnonce", "response")):
        return False
    return hmac.compare_digest(params["response"], digest_response(params, method, username, password))


def basic_ok(header: str, username: str, password: str) -> bool:
    if not header.startswith("Basic "):
        return False
    try:
        got = base64.b64decode(header[6:], validate=True).decode()
    except (ValueError, UnicodeDecodeError):
        return False
    return hmac.compare_digest(got.encode(), f"{username}:{password}".encode())


# -- answers ------------------------------------------------------------------

def envelope(body: str) -> bytes:
    return ENVELOPE.format(body=body).encode()


def fault(subcode: str, reason: str) -> bytes:
    """A SOAP 1.2 Sender fault with an ONVIF subcode (`ter:NotAuthorized`, `ter:InvalidArgVal`, `ter:ActionNotSupported`)."""
    return envelope(f"<s:Fault><s:Code><s:Value>s:Sender</s:Value><s:Subcode><s:Value>{subcode}</s:Value></s:Subcode></s:Code>"
                    f'<s:Reason><s:Text xml:lang="en">{escape(reason)}</s:Text></s:Reason></s:Fault>')


def _hms(t: datetime) -> str:
    return (f"<tt:Time><tt:Hour>{t.hour}</tt:Hour><tt:Minute>{t.minute}</tt:Minute><tt:Second>{t.second}</tt:Second></tt:Time>"
            f"<tt:Date><tt:Year>{t.year}</tt:Year><tt:Month>{t.month}</tt:Month><tt:Day>{t.day}</tt:Day></tt:Date>")


def system_date_and_time(now: float) -> bytes:
    t = datetime.fromtimestamp(now, UTC)
    return envelope("<tds:GetSystemDateAndTimeResponse><tds:SystemDateAndTime><tt:DateTimeType>NTP</tt:DateTimeType>"
                    "<tt:DaylightSavings>false</tt:DaylightSavings><tt:TimeZone><tt:TZ>UTC0</tt:TZ></tt:TimeZone>"
                    f"<tt:UTCDateTime>{_hms(t)}</tt:UTCDateTime><tt:LocalDateTime>{_hms(t)}</tt:LocalDateTime>"
                    "</tds:SystemDateAndTime></tds:GetSystemDateAndTimeResponse>")


def device_information(manufacturer: str, model: str, firmware: str, serial: str) -> bytes:
    return envelope("<tds:GetDeviceInformationResponse>"
                    f"<tds:Manufacturer>{escape(manufacturer)}</tds:Manufacturer><tds:Model>{escape(model)}</tds:Model>"
                    f"<tds:FirmwareVersion>{escape(firmware)}</tds:FirmwareVersion>"
                    f"<tds:SerialNumber>{escape(serial)}</tds:SerialNumber><tds:HardwareId>1.00</tds:HardwareId>"
                    "</tds:GetDeviceInformationResponse>")


def capabilities(host: str) -> bytes:
    return envelope("<tds:GetCapabilitiesResponse><tds:Capabilities>"
                    f"<tt:Device><tt:XAddr>http://{host}/onvif/device_service</tt:XAddr></tt:Device>"
                    f"<tt:Media><tt:XAddr>http://{host}/onvif/media_service</tt:XAddr><tt:StreamingCapabilities>"
                    "<tt:RTPMulticast>false</tt:RTPMulticast><tt:RTP_TCP>false</tt:RTP_TCP>"
                    "<tt:RTP_RTSP_TCP>true</tt:RTP_RTSP_TCP></tt:StreamingCapabilities></tt:Media>"
                    "</tds:Capabilities></tds:GetCapabilitiesResponse>")


def services(host: str, media2: bool) -> bytes:
    def one(namespace: str, path: str) -> str:
        return (f"<tds:Service><tds:Namespace>{namespace}</tds:Namespace><tds:XAddr>http://{host}/onvif/{path}</tds:XAddr>"
                "<tds:Version><tt:Major>2</tt:Major><tt:Minor>5</tt:Minor></tds:Version></tds:Service>")

    extra = one(NS["tr2"], "media2_service") if media2 else ""
    return envelope("<tds:GetServicesResponse>" + one(NS["tds"], "device_service") + one(NS["trt"], "media_service")
                    + extra + "</tds:GetServicesResponse>")


def scopes(items: list[str]) -> bytes:
    rows = "".join(f"<tds:Scopes><tt:ScopeDef>Fixed</tt:ScopeDef><tt:ScopeItem>{escape(i)}</tt:ScopeItem></tds:Scopes>"
                   for i in items)
    return envelope(f"<tds:GetScopesResponse>{rows}</tds:GetScopesResponse>")


def media_capabilities() -> bytes:
    return envelope('<trt:GetServiceCapabilitiesResponse><trt:Capabilities SnapshotUri="true" Rotation="false" '
                    'VideoSourceMode="false" OSD="false"><trt:ProfileCapabilities MaximumNumberOfProfiles="64"/>'
                    '<trt:StreamingCapabilities RTPMulticast="false" RTP_TCP="false" RTP_RTSP_TCP="true"/>'
                    "</trt:Capabilities></trt:GetServiceCapabilitiesResponse>")


def _source(token: str) -> str:
    return (f"<tt:Name>VSC</tt:Name><tt:UseCount>1</tt:UseCount><tt:SourceToken>src_{token}</tt:SourceToken>"
            '<tt:Bounds x="0" y="0" width="1920" height="1080"/>')


def _profile1(tag: str, token: str) -> str:
    return (f'<trt:{tag} token="{token}" fixed="true"><tt:Name>{token}</tt:Name>'
            f'<tt:VideoSourceConfiguration token="vsc_{token}">{_source(token)}</tt:VideoSourceConfiguration>'
            f'<tt:VideoEncoderConfiguration token="vec_{token}"><tt:Name>VEC</tt:Name><tt:UseCount>1</tt:UseCount>'
            "<tt:Encoding>H264</tt:Encoding><tt:Resolution><tt:Width>1920</tt:Width><tt:Height>1080</tt:Height></tt:Resolution>"
            "<tt:Quality>5</tt:Quality><tt:RateControl><tt:FrameRateLimit>15</tt:FrameRateLimit>"
            "<tt:EncodingInterval>1</tt:EncodingInterval><tt:BitrateLimit>4096</tt:BitrateLimit></tt:RateControl>"
            "<tt:H264><tt:GovLength>30</tt:GovLength><tt:H264Profile>Main</tt:H264Profile></tt:H264>"
            f"{MULTICAST}<tt:SessionTimeout>PT60S</tt:SessionTimeout></tt:VideoEncoderConfiguration></trt:{tag}>")


def profiles1(tokens: list[str]) -> bytes:
    return envelope("<trt:GetProfilesResponse>" + "".join(_profile1("Profiles", t) for t in tokens)
                    + "</trt:GetProfilesResponse>")


def profile1(token: str) -> bytes:
    return envelope("<trt:GetProfileResponse>" + _profile1("Profile", token) + "</trt:GetProfileResponse>")


def profiles2(tokens: list[str]) -> bytes:
    rows = "".join(
        f'<tr2:Profiles token="{t}" fixed="true"><tr2:Name>{t}</tr2:Name><tr2:Configurations>'
        f'<tr2:VideoSource token="vsc_{t}">{_source(t)}</tr2:VideoSource>'
        f'<tr2:VideoEncoder token="vec_{t}" GovLength="30" Profile="Main"><tt:Name>VEC</tt:Name><tt:UseCount>1</tt:UseCount>'
        "<tt:Encoding>H264</tt:Encoding><tt:Resolution><tt:Width>1920</tt:Width><tt:Height>1080</tt:Height></tt:Resolution>"
        '<tt:RateControl ConstantBitRate="false"><tt:FrameRateLimit>15</tt:FrameRateLimit><tt:BitrateLimit>4096</tt:BitrateLimit>'
        f"</tt:RateControl>{MULTICAST}<tt:Quality>5</tt:Quality></tr2:VideoEncoder></tr2:Configurations></tr2:Profiles>"
        for t in tokens)
    return envelope(f"<tr2:GetProfilesResponse>{rows}</tr2:GetProfilesResponse>")


def media_uri(operation: str, uri: str, media2: bool = False) -> bytes:
    """GetStreamUri / GetSnapshotUri: Media1's `MediaUri` or Media2's bare `Uri`."""
    if media2:
        return envelope(f"<tr2:{operation}Response><tr2:Uri>{escape(uri)}</tr2:Uri></tr2:{operation}Response>")
    return envelope(f"<trt:{operation}Response><trt:MediaUri><tt:Uri>{escape(uri)}</tt:Uri>"
                    "<tt:InvalidAfterConnect>false</tt:InvalidAfterConnect><tt:InvalidAfterReboot>false</tt:InvalidAfterReboot>"
                    f"<tt:Timeout>PT0S</tt:Timeout></trt:MediaUri></trt:{operation}Response>")
