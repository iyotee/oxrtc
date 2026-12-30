# Sources

A stream is a name and a list of sources: the ways oxrtc can get that
camera's media. Sources are opened **on demand** - by the first viewer,
reader or preload - and closed `api.idle_grace_ms` (5 s) after the last one
leaves (`api.transcode_idle_grace_ms`, 0, for a transcode). One connection to
the camera serves every reader. A source that fails is tried again on a
backoff (from 0.5 s up to 5 s; twice a second for two minutes after a healthy
camera drops; 30 s to 10 minutes after a refused password), and
`GET /api/streams` shows each source's `state` and last `error`.

`GET /api/schemes` lists the schemes this server takes: `ffmpeg`, `http`,
`https`, `publisher`, `rtp`, `rtsp`, `rtsp+http`, `rtsp+ws`, `rtsps`, `rtsps+http`, `rtsps+ws`, `rtspx`, `stream`, `udp`, `udp+mpegts`, `udp+rtp`, `webrtc`, `whep`, `wheps`. A source with any other scheme is refused
with the reason, and **no scheme runs a program or reads a file**: go2rtc's
`exec:`, `echo:` and `expr:` are refused in the file and through the API.

Every example on this page is started by `apps/oxrtc/tests/docs_examples.rs`
on the real binary's drivers, and each stream of it must be accepted; the
media path of each scheme is proven by the tests the table names.

| Scheme | What | Proven by |
|---|---|---|
| `rtsp://` | an IP camera over RTSP (TCP) | `crates/rtsp-client/tests/go2rtc.rs` (go2rtc 1.9.15 as the camera), `fake_camera.rs`, `apps/oxrtc/tests/real_cameras.rs` |
| `rtsps://`, `rtspx://` | RTSP inside TLS; `rtspx` is go2rtc's spelling for TLS that is never checked | `crates/rtsp-client/tests/rtsps.rs` |
| `rtsp+ws://`, `rtsps+ws://`, `rtsp+http://`, `rtsps+http://` | RTSP inside a WebSocket or an HTTP tunnel (MediaMTX's schemes; go2rtc's "RTSP over WebSocket" is `rtsp://...#transport=ws://...`, below), over TLS where the name says so (F13T2, D134) | `crates/rtsp-client/tests/tunnels.rs`, `peers.rs` (MediaMTX 1.21.3 and go2rtc 1.9.15 as peers) |
| `rtmp://`, `rtmps://`, `rtmpx://` | a camera or a server that plays over RTMP (and Enhanced RTMP for H.265); `rtmpx` is TLS that is never checked (CLI3) | `crates/rtmp/tests/pull.rs` (FFmpeg 8.0.1, MediaMTX 1.21.3 and go2rtc 1.9.15 as the servers) |
| `http://`, `https://`, `httpx://` | a webcam's Motion JPEG (a multipart stream, or a picture per request) | `crates/http-client/tests/webcam.rs`, `https.rs`, `apps/oxrtc/tests/webcam.rs` |
| `stream:`, `rtsp://127.0.0.1:<rtsp port>/<name>` | another stream of this server, with no network hop | `crates/core/tests/aliases.rs`, `apps/oxrtc/tests/openivr_layout.rs` |
| `publisher:` | no source at all: a client publishes into the stream (D80; RTSP's `ANNOUNCE` is wired to it, D182: `rtsp.publish`; RTMP, WHIP and SRT are not yet); a stream with an empty entry is this | `crates/core/tests/ingest.rs` |
| `ffmpeg:` | a transcode by FFmpeg of a stream or a URL; a sound transcode of G.711 or L16 made in process | `crates/ffmpeg/tests/transcode.rs`, `mjpeg.rs`, `native_audio.rs`, `apps/oxrtc/tests/cold_transcode.rs` |
| `rtp://`, `udp+rtp://` | a source that **listens**: an encoder (FFmpeg `-f rtp`, GStreamer, an IPTV head-end) pushes RTP over UDP or multicast at a port of this server (F14 RAWNET2, D172); MediaMTX's `udp+rtp://` with its `rtpSDP`, see [below](#rtp-and-udprtp---an-encoder-pushes-rtp) | `crates/rawnet/tests/ffmpeg_rtp.rs`, `crates/rawnet/src/receiver_tests.rs` |
| `udp://`, `udp+mpegts://` | a source that **listens** for MPEG-TS: an encoder (FFmpeg `-f mpegts udp://`, OBS, an IPTV head-end) pushes at a port or a multicast group; the tracks are discovered, the first sender of whole transport-stream packets is locked (D210) | `crates/rawnet/tests/ffmpeg_ts.rs`, `crates/rawnet/tests/udp_ts.rs` |
| `webrtc:`, `whep://`, `wheps://` | a stream pulled from a WebRTC peer (D103): go2rtc's `webrtc:http(s)://host/api/webrtc?src=` (WHEP) and `webrtc:ws(s)://host/api/ws?src=`, MediaMTX's `whep://` and `wheps://`; the grammar, the driver and WHEP are built, the other dialects are not (below) | `crates/webrtc/src/source/spec_tests.rs`, `driver_tests.rs`, `dialect_tests.rs`, `ice_tests.rs` |
| `hass:`, `hass://` | a Home Assistant camera by its live API (WebSocket, `wss://` verified, the Supervisor's proxy; WebRTC by `camera/webrtc/*`, the other modes come with HASAPI4 and 5), see [below](#the-live-api-hasapi1-and-2-the-connection-tls-the-supervisor-the-token-the-stream-modes-come-with-hasapi3-to-5) | `crates/hass/tests/connect.rs`, `driver.rs` |

A source's options follow it as `#key=value` fragments, go2rtc's notation
(`rtsp://cam/stream#timeout=15`). A credential is written in the URL
(`rtsp://user:password@host/...`, percent-encoded where it holds `@`, `:` or
`/`); it is never shown back: the API, the log and the web interface write
`rtsp://***@host/...`.

## `rtsp://`, `rtsps://` and `rtspx://`

| Fragment | Default | What it does |
|---|---|---|
| `#timeout=N` | 15 | the stall timeout in seconds, 1 to 3600: a ceiling, since a camera that has shown its cadence is restarted after four times its longest gap between two frames (at least 10 s) |
| `#verify` | off | `rtsps` only: checks the camera's certificate against the system's roots and the host the URL names. Without it nothing about the certificate is checked, as go2rtc does (a camera with its own self-signed certificate plays); the password is protected from a passive observer, not from someone who can answer in the camera's place |
| `#insecure` | | accepted and changes nothing (it is what `rtsps` already does); refused beside `#verify` |
| `#transport=` | `rtsp.client.transport` (`tcp`) | how the camera's media reaches oxrtc: `tcp` (interleaved in the RTSP connection, go2rtc's default). `udp` (UDP unicast, D140: ports from `rtsp.client.udp_ports`, packets put back in order within `rtsp.client.udp_reorder_ms`, receiver reports sent, the loss and the repeats counted on the source in `/api/streams`). `auto` (D144: MediaMTX's `automatic`, UDP first and TCP when the camera answers 461 to UDP or sends nothing over it, a TCP session being opened beside a silent UDP one after `rtsp.client.udp_grace_ms`; the source remembers the fallback for a minute, doubling to an hour, and says it in `/api/streams` as `transport_fallback`; `#transport=udp` never falls back). `ws://[user:pass@]host[:port]/path` and `wss://...` (go2rtc's "RTSP over WebSocket", below) carry the whole RTSP connection through a WebSocket, as the tunnel schemes do (F13T2). `multicast` is read as an option and refused with `unsupported source option`, naming the step that brings it, until it lands: a source never plays on another transport than the one it names. `#any_port` (MediaMTX's `rtspAnyPort`, with `#transport=udp` or `auto`, where it applies to the UDP attempt) takes the camera's datagrams from any port of its address, for cameras that omit `server_port` or send from another port than they announce. Any other value is refused naming the choices |
| `#backchannel=` | `1` | whether the camera may be asked for its speaker (ONVIF's backchannel, Streaming Specification 5.3, F12A3): on by default, as go2rtc's is. A request for the speaker is a session of its own, opened when something talks to the camera (`POST /api/streams?dst=`, a page's microphone, `GET /api/streams?src=...&microphone`) and never the session that reads it: the viewers of the camera see no gap, where go2rtc closes its reading session and opens it again. `0` (or `false`) is for the doorbells (Dahua, Amcrest) that choke on the request: the camera is never asked and the source has no speaker |
| `#talk_format=` | none | `pcma/8000`, `opus/48000/2`: the one format of the camera's speaker lines this source offers, for a camera whose first line is not the one that works. A camera with no line in it has no speaker (`no speaker: the camera has no speaker line in ... (#talk_format)`) |
| `#talk_timeout=N` | the stall timeout | seconds each step of opening the speaker (connection, DESCRIBE, SETUP, PLAY) waits for the camera, and how long a camera that does not read its speaker line is waited for before the line ends; 1 to 3600 |
| `#talk_transport=` | `tcp` | how the speaker's sound reaches the camera: `tcp` (interleaved in the RTSP connection). `udp` and `auto` are refused with `unsupported source option` naming F12A4 until they land |
| `#fingerprint=sha256:<hex>` | none | `rtsps` only (D67): the one certificate the camera may present, named by the SHA-256 digest of its DER (what `openssl x509 -noout -fingerprint -sha256` prints, with or without `sha256:`, upper or lower case, with or without the colons). The chain and the name are not looked at, so a camera's self-signed certificate is pinned, and the handshake's signatures are checked (the pin names a certificate anyone can read; a camera whose key rustls will not verify, a 1024-bit RSA one, is still read with no option at all). Another certificate ends the connection before a request is sent, and `sources[].error` says the digest it sent. Refused beside `#verify` or `#insecure`, and on `rtsp`. MediaMTX's `sourceFingerprint` is the same pin; go2rtc has none |
| `#media=video\|audio\|video,audio` | `video,audio` | the tracks of the camera this source takes (D67, go2rtc's option): `#media=audio` sets up the camera's sound and never asks for its picture, `#media=video` the reverse. A camera with none of the kind named is a source that fails with the reason (`no audio stream in a codec oxrtc carries (#media=audio)`). On a stream of this server (`rtsp://127.0.0.1:8554/name#media=audio`) it is the query `?audio`; written beside a query it is refused |

RTSP is read over TCP, Digest or Basic, the camera's name resolved to every
address it has and each tried in turn. An `rtsps` URL without a port dials
322 (IANA's, D20) and an `rtspx` one 554, go2rtc's. A camera that answers with a status other than 401 or 404 (an XM
camera's `461`, a `503`) is retried on the backoff, never twice a second.

```yaml
streams:
  hall: "rtsp://admin:secret@192.168.1.100:554/Streaming/Channels/101#timeout=20"
  hall_sub: "rtsp://admin:secret@192.168.1.100:554/Streaming/Channels/102"
  porch: "rtsps://admin:secret@192.168.1.101:322/stream1"
  porch_checked: "rtsps://admin:secret@camera.example.net:322/stream1#verify"
  porch_x: "rtspx://admin:secret@192.168.1.102:8322/stream1"
  doorbell: "rtsp://admin:secret@192.168.1.103/ch0#backchannel=0#transport=tcp#media=video"
```

### Tunnels: `rtsp+ws://`, `rtsp+http://` and `#transport=ws://`

Some cameras and gateways can be reached only through port 80 or 443, or
through a proxy that lets HTTP through and nothing else. RTSP then travels inside
another protocol, the whole connection (the interleaved RTP included) as the
tunnel's payload:

| Written | The tunnel | Asks for |
|---|---|---|
| `rtsp+ws://host[:port]/path`, `rtsps+ws://...` | a WebSocket (RFC 6455), subprotocol `rtsp.onvif.org` as MediaMTX's and the ONVIF streaming specification's | `GET /`, as gortsplib asks |
| `rtsp+http://host[:port]/path`, `rtsps+http://...` | Apple's QuickTime tunnel (FFmpeg's `-rtsp_transport http`): a `GET` carries the camera's bytes, a `POST` with the same `x-sessioncookie` ours in base64 | `GET` and `POST` of the URL's path |
| `rtsp://host/path#transport=ws://[user:pass@]host[:port]/path`, `wss://...` | go2rtc's: the WebSocket is at an address of its own (an Axis or Dahua camera's `/rtspoverwebsocket`), the RTSP URL is what is spoken inside it; subprotocol `binary`, as Axis asks | the address as written |

The default port of `rtsp+ws` and `rtsp+http` is 554 and of `rtsps+...` 322, as the
URL schemes they carry; the one of `ws://` is 80 and of `wss://` 443. `rtsps+...` and
`wss://` put TLS under the tunnel: `#verify`, `#insecure` and `#fingerprint=` mean what they do for
`rtsps://` (`wss://` to a name checks the certificate unless `#insecure` says no, as
go2rtc's `https`; to an address it does not). The media goes over TCP inside the
tunnel, so `#transport` can say only `tcp` on the four schemes; `#transport=ws://`
is for a plain `rtsp://` source, since the tunnel's own scheme says whether it is TLS.

Credentials: a URL's user information is the RTSP login and also what the tunnel's own
HTTP answers a `401` with (Digest when the server offers it, Basic otherwise); in `#transport=ws://user:pass@...`
it is the WebSocket's alone, separate from the RTSP URL's. A password is **never sent before the server
asks for it**, and nothing but a challenge makes it leave. A redirect is never followed: the
tunnel goes to the host the source names and to no other. A tunnel that breaks is a reconnection like any
source's. Every place a source is shown (`/api/streams`, logs, errors) hides both logins.

```yaml
streams:
  gateway: "rtsp+ws://admin:secret@192.168.1.110:8554/cam1"
  gateway_tls: "rtsps+ws://admin:secret@gateway.example.net/cam1"
  fridge: "rtsp+http://192.168.1.111:8080/cam2#timeout=20"
  axis: "rtsp://root:pass@192.168.1.112/axis-media/media.amp#transport=ws://root:pass@192.168.1.112/rtspoverwebsocket"
```

What a source says of itself: `GET /api/streams` lists, for a source that is
connected, go2rtc's `protocol` (`rtsp+tcp`) and `remote_addr` (the camera's
address and port) on its producer, and `transport`, `rtp_packets`, `rtp_lost`,
`rtcp_packets` and `jitter_ms` on its `sources` entry ([API.md](API.md)); none of them can
carry a credential.

## `rtmp://`, `rtmps://` and `rtmpx://`

oxrtc connects to the server, asks to `play` the stream and reads its FLV tags:
H.264 and H.265 (Enhanced RTMP `hvc1`, and the older codec id 12) pictures,
AAC, G.711, MP3 and linear PCM sound. Anything else (AV1, VP9, Opus over
Enhanced RTMP) is not read yet: its track is refused by name and the others
play.

The path is split at its first `/`: the first segment is the application, all
that follows (query included) is the stream key. The key is a credential for
most servers and is shown as `***` in every listing, log and error.

| Fragment | Default | What it does |
|---|---|---|
| `#timeout=N` | 15 | the stall timeout in seconds, 1 to 3600 |
| `#app=`, `#key=` | the path's split | name the application and the key when the split guesses wrong |
| `#flashver=`, `#swfurl=`, `#pageurl=` | `FMLE/3.0 (compatible; FMSc/1.0)`, none, none | what `connect` says (some servers refuse other values) |
| `#verify`, `#insecure`, `#fingerprint=sha256:<hex>` | see below | what `rtmps` checks of the certificate |

`rtmps` checks the certificate of a host **name** and not of an IP address (a
camera on the LAN has a certificate of its own); `#verify` checks it too,
`#insecure` never does, `#fingerprint` pins one certificate. `rtmpx` never
checks. The port is 1935 for `rtmp` and 443 for the others (MediaMTX's own
`rtmps` listens on 1936: write it).

A server that asks for a password (`authmod=adobe` or `llnw`, as Wowza and FMS
do) is answered from the URL's `user:password@`, on a new connection, twice at
most; refused credentials are an authentication error. go2rtc and MediaMTX have
a stream missing when they close the connection at `play`: that is taken as
"no such stream" and retried on the slow schedule, as is a
`NetStream.Play.StreamNotFound`.

go2rtc 1.9.15 does not read a `connect` that lists the Enhanced RTMP codecs
(its AMF reader has no arrays): when a server says nothing but its chunk size
for 150 ms, the `connect` is sent again without the list, and the next ones of
this source go without it from the start.

```yaml
streams:
  door: "rtmp://192.168.1.53/live/door"
  cam: "rtmp://192.168.1.54/bcs/channel0_main.bcs?channel=0&stream=0&user=admin&password=x"
  far: "rtmps://media.example.net/live/yard#timeout=20"
```

## `http://` and `https://` - webcams

A `GET` of the URL, then what its `Content-Type` says:
`multipart/x-mixed-replace` is the camera's stream, one JPEG per part, for as
long as the response stays open; `image/jpeg`, `application/octet-stream` or
no type is one picture per request, asked every `#interval`; anything else is
an error naming the type. The track is `video, recvonly, JPEG`: no sound.
Basic and Digest from the URL's credential, sent to that origin only; up to 5
redirects. `httpx://` is go2rtc's spelling of `https://` with `#insecure` (go2rtc
1.9.15, `internal/http/http.go`): the certificate is not checked.

| Fragment | Default | What it does |
|---|---|---|
| `#timeout=N` | 15 | the stall timeout in seconds, 1 to 3600, as for RTSP |
| `#interval=MS` | 100 | the time between two requests of a camera that serves one picture per request, 10 to 60000 ms (go2rtc asks again the moment it has the picture) |
| `#insecure` | off | does not check an `https` camera's certificate (go2rtc 1.9.15 checks none: a camera that works there with a certificate of its own needs it here) |
| `#allow_private` | off | (HLS, D238) this source's playlist may name targets in a more private network than its own: a public playlist that names a LAN, loopback, link-local or cloud-metadata address is refused (`target in a more private network than the playlist (<class>)`) unless this is set or `sources.hls_allow_private_targets` is; this server's own listeners stay refused either way. The source's own URL is never refused |
| `#fingerprint=sha256:<hex>` | none | `https` only (D67): pins the camera's certificate by its SHA-256 digest, as for `rtsps` (above), in place of `#insecure`: a camera with a certificate of its own is read, and nobody else's is. Refused beside `#insecure` |
| `#header=Name: value` | none | a header sent with every request to the source's own origin (D67, go2rtc's option): an API token, a gateway's key, a `User-Agent` or `Accept` of its own (they replace the defaults); written several times, at most 8, a name of at most 64 characters and a value of printable ASCII of at most 1024 bytes (a CR, LF or any control character is refused with the whole spec; `#` ends the option, so a value cannot hold one). The names the client writes itself (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`, `Upgrade`, `TE`, `Trailer`, `Expect`, `Keep-Alive`, `Proxy-Connection`) are refused. An `Authorization` of its own is sent as it is, and the URL's credential is not answered beside it. A redirect to another origin drops the headers, as it drops the credentials. The value is a credential: `rtsp://`-style, the API, the log and the web interface write `#header=Authorization: ***` |

```yaml
streams:
  street: "http://192.168.1.50/mjpg/video.mjpg"
  shop: "http://user:pass@192.168.1.51/snapshot.jpg#interval=500"
  roof: "https://192.168.1.52/video.mjpg#insecure#timeout=30"
```

A Motion JPEG stream is passed on as it came (RTSP as RTP/JPEG, WebRTC
through an H.264 transcode, `stream.mjpeg` and `frame.jpeg` as the camera's
own pictures); for a browser's WebRTC or MSE add an H.264 transcode (below).

## `publisher:` - a client publishes into the stream

`publisher:` takes no address and no option: nothing dials, nothing runs it.
It is the stream's place for a client that dials oxrtc and sends media.
`streams: { camera1: }` with nothing after the name is go2rtc's way to say
the same, and MediaMTX's `source: publisher`; oxrtc reads it as the one source
`publisher:`. It is **never opened by a reader**: a stream nobody publishes
into offers no media and a reader is refused at once (`GET /api/streams`
shows the source `idle`), and it is `publishing` while a client holds it, its
protocol, address, user and age in `publisher` of the source.

```yaml
streams:
  camera1:                            # FFmpeg publishes into it
  yard:                               # first the camera, then a client's stream if the camera is down
    - "rtsp://admin:secret@192.168.1.100/stream1"
    - "publisher:"
  backup:                             # first a client, the camera when none is there
    - "publisher:"
    - "rtsp://admin:secret@192.168.1.100/stream1"
```

A source is a place in the stream's order like any other: readers take the
first source that has what they want, so a client's stream is read only
where it comes first or where the sources before it have nothing. A client
that publishes into a stream that has no `publisher:` source is given one, shown as
`publisher:#ingest` and marked `derived`, after the stream's sources; it goes with
the client. Who may publish, into which names and how many is decided by
each protocol's publish policy (D80); nothing is open until the file opens it,
and RTSP has its keys (`rtsp.publish*`, D182); the other protocols' come with their servers.

## `stream:` - another stream of this server

`stream:<name>[?<query>]` reads stream `<name>` in the same process: its
consumers read that stream's own source, chosen when they subscribe, with the
query's filter (`video`, `audio`, `video=h264`, `audio=opus`). go2rtc's
spelling, a loopback RTSP URL of this server's own port
(`rtsp://127.0.0.1:8554/<name>?video`), is read the same way (its
`#timeout` is accepted and has no effect). A stream that would read itself,
directly or through others, is refused.

```yaml
streams:
  yard_src: "rtsp://user:pass@192.168.1.102/stream1"
  yard_video: "stream:yard_src?video"
  yard: ["rtsp://127.0.0.1:8554/yard_src?video#timeout=20", "ffmpeg:yard_src#audio=opus"]
```

## `webrtc:`, `whep://` and `wheps://` - a WebRTC peer

A stream pulled from a peer that speaks WebRTC: a go2rtc or a MediaMTX on
another machine, a camera with its own WHEP endpoint, later a vendor's cloud
(D103). Two spellings, go2rtc's and MediaMTX's:

| Source | What it is |
|---|---|
| `webrtc:http://host:1984/api/webrtc?src=hall`, `webrtc:https://...` | WHEP over HTTP, go2rtc's spelling |
| `whep://host:8889/hall/whep`, `wheps://host/hall/whep` | WHEP over HTTP and over TLS, MediaMTX's spelling |
| `webrtc:ws://host:1984/api/ws?src=hall`, `webrtc:wss://...` | go2rtc's own WebSocket signalling |
| `webrtc:wss://v-<id>.kinesisvideo.<region>.amazonaws.com/?X-Amz-...#format=kinesis#client_id=<id>` | Amazon Kinesis Video Streams' WebRTC as a viewer, the signed URL given as go2rtc takes it |
| `webrtc:...#format=<name>` | a vendor's dialect: `kinesis` (built), `openipc`, `switchbot` (WebSocket); `milestone`, `creality`, `wyze` (HTTP) |

**What is built, and what is not.** The address, every fragment below, the
credentials' redaction, the driver (one run is one session, closed at the peer
when the source stops, listed with go2rtc's `protocol` word `http+udp` or
`ws+udp`), the dialect registry, WHEP over HTTP (`whep://`, `wheps://`,
`webrtc:http(s)://`, D174), go2rtc's WebSocket (`webrtc:ws(s)://`, D197) and
Amazon Kinesis as a viewer (`#format=kinesis`, D222) are in this build. The media engine is built
(`crates/webrtc/src/client`, [ARCHITECTURE.md](ARCHITECTURE.md)); the vendors'
dialects are the next steps of the F29 programme ([ROADMAP.md](ROADMAP.md)).
A `#format=` whose
dialect is not built is refused when the source is read, naming the step that
brings it: go2rtc plays an unknown `#format` as the plain dialect.

**WHEP, in the order it goes** (D174): `OPTIONS` (a failure is tolerated: go2rtc
answers `204` and nothing else); `Access-Control-Allow-Methods` listing `PATCH`
turns trickle on under `#trickle=auto`, and `Link: <turn:...>; rel="ice-server"`
headers (at most 8) join the session's ICE servers; `POST application/sdp`, the
offer at once when trickling and the complete offer otherwise; `201` and
`application/sdp` expected (a `200`, or an answer with no type that is an SDP,
is taken); the `Location` of the session resource must stay on the authority
that answered; candidates found after the offer go by `PATCH` with the `ETag`
(64 at most, never again after a `405` or `501`); the resource is `DELETE`d when
the source stops. Credentials: `#token` as a bearer, else the address's user and
password as Basic (`whep://user:pass@host/...`), else `#header=`. The answer is
read up to 128 KiB, a request takes 5 s, three redirects are followed and stay on
the host the address names.

**go2rtc's WebSocket, in the order it goes** (D197): the socket is opened
(`webrtc:ws://host:1984/api/ws?src=hall`; 10 s for the connection, the TLS
handshake and the upgrade together; no redirect is followed; no `Origin` is
sent); the address's user and password go as `Basic`, `#token` as a bearer,
`#header=` as written, and the certificate of `wss://` is verified unless
`#insecure` or pinned by `#fingerprint=`. The offer goes at once as
`{"type": "webrtc/offer", "value": <sdp>}` (the form both go2rtc's and this
server's `/api/ws` read); with `#ice_servers=` it goes as `{"type": "webrtc",
"value": {"type": "offer", "sdp": ..., "ice_servers": [...]}}`, which go2rtc's
server builds its own peer connection with (the servers of this server's own
configuration are never sent). The answer, `webrtc/answer` or `webrtc`, is
awaited 10 s. Candidates then trickle both ways as `webrtc/candidate`, at most
64 each way, with no wait for a complete offer. Once the peer connection is up,
or has failed, the socket is closed: the server keeps the session on the peer
connection alone, as go2rtc's own client leaves it. A server's
`{"type": "error"}` becomes `declined` for `stream not found` and `codecs not
matched`, `busy` for a limit, and `unreachable` with its words for any other
(its camera not up yet may be on the next try); an upgrade refused with `401` or
`403` is `authentication refused`. The talk line (go2rtc's `audio, sendonly`
offer) comes with the speaker of WP5.

| Fragment | Default | What it does |
|---|---|---|
| `#timeout=N` | 15 | the stall timeout in seconds, 1 to 3600: a ceiling, since a camera that has shown its cadence is restarted after four times its longest gap between two frames (at least 10 s) |
| `#verify` | off | `rtsps` only: checks the camera's certificate against the system's roots and the host the URL names. Without it nothing about the certificate is checked, as go2rtc does (a camera with its own self-signed certificate plays); the password is protected from a passive observer, not from someone who can answer in the camera's place |
| `#insecure` | | accepted and changes nothing (it is what `rtsps` already does); refused beside `#verify` |
| `#transport=` | `rtsp.client.transport` (`tcp`) | how the camera's media reaches oxrtc: `tcp` (interleaved in the RTSP connection, go2rtc's default). `udp` (UDP unicast, D140: ports from `rtsp.client.udp_ports`, packets put back in order within `rtsp.client.udp_reorder_ms`, receiver reports sent, the loss and the repeats counted on the source in `/api/streams`). `auto` (D144: MediaMTX's `automatic`, UDP first and TCP when the camera answers 461 to UDP or sends nothing over it, a TCP session being opened beside a silent UDP one after `rtsp.client.udp_grace_ms`; the source remembers the fallback for a minute, doubling to an hour, and says it in `/api/streams` as `transport_fallback`; `#transport=udp` never falls back). `multicast` and a WebSocket tunnel (`ws://host/path`, `wss://...`, go2rtc's "RTSP over WebSocket") are read as options and refused with `unsupported source option`, naming the step that brings each, until they land: a source never plays on another transport than the one it names. `#any_port` (MediaMTX's `rtspAnyPort`, with `#transport=udp` or `auto`, where it applies to the UDP attempt) takes the camera's datagrams from any port of its address, for cameras that omit `server_port` or send from another port than they announce. Any other value is refused naming the choices |
| `#backchannel=` | `1` | whether the camera may be asked for its speaker (ONVIF's backchannel, Streaming Specification 5.3, F12A3): on by default, as go2rtc's is. A request for the speaker is a session of its own, opened when something talks to the camera (`POST /api/streams?dst=`, a page's microphone, `GET /api/streams?src=...&microphone`) and never the session that reads it: the viewers of the camera see no gap, where go2rtc closes its reading session and opens it again. `0` (or `false`) is for the doorbells (Dahua, Amcrest) that choke on the request: the camera is never asked and the source has no speaker |
| `#talk_format=` | none | `pcma/8000`, `opus/48000/2`: the one format of the camera's speaker lines this source offers, for a camera whose first line is not the one that works. A camera with no line in it has no speaker (`no speaker: the camera has no speaker line in ... (#talk_format)`) |
| `#talk_timeout=N` | the stall timeout | seconds each step of opening the speaker (connection, DESCRIBE, SETUP, PLAY) waits for the camera, and how long a camera that does not read its speaker line is waited for before the line ends; 1 to 3600 |
| `#talk_transport=` | `tcp` | how the speaker's sound reaches the camera: `tcp` (interleaved in the RTSP connection). `udp` and `auto` are refused with `unsupported source option` naming F12A4 until they land |
| `#fingerprint=sha256:<hex>` | none | `rtsps` only (D67): the one certificate the camera may present, named by the SHA-256 digest of its DER (what `openssl x509 -noout -fingerprint -sha256` prints, with or without `sha256:`, upper or lower case, with or without the colons). The chain and the name are not looked at, so a camera's self-signed certificate is pinned, and the handshake's signatures are checked (the pin names a certificate anyone can read; a camera whose key rustls will not verify, a 1024-bit RSA one, is still read with no option at all). Another certificate ends the connection before a request is sent, and `sources[].error` says the digest it sent. Refused beside `#verify` or `#insecure`, and on `rtsp`. MediaMTX's `sourceFingerprint` is the same pin; go2rtc has none |
| `#media=video\|audio\|video,audio` | `video,audio` | the tracks of the camera this source takes (D67, go2rtc's option): `#media=audio` sets up the camera's sound and never asks for its picture, `#media=video` the reverse. A camera with none of the kind named is a source that fails with the reason (`no audio stream in a codec oxrtc carries (#media=audio)`). On a stream of this server (`rtsp://127.0.0.1:8554/name#media=audio`) it is the query `?audio`; written beside a query it is refused |

RTSP is read over TCP, Digest or Basic, the camera's name resolved to every
address it has and each tried in turn. An `rtsps` URL without a port dials
322 (IANA's, D20) and an `rtspx` one 554, go2rtc's. A camera that answers with a status other than 401 or 404 (an XM
camera's `461`, a `503`) is retried on the backoff, never twice a second.

```yaml
streams:
  hall: "rtsp://admin:secret@192.168.1.100:554/Streaming/Channels/101#timeout=20"
  hall_sub: "rtsp://admin:secret@192.168.1.100:554/Streaming/Channels/102"
  porch: "rtsps://admin:secret@192.168.1.101:322/stream1"
  porch_checked: "rtsps://admin:secret@camera.example.net:322/stream1#verify"
  porch_x: "rtspx://admin:secret@192.168.1.102:8322/stream1"
  doorbell: "rtsp://admin:secret@192.168.1.103/ch0#backchannel=0#transport=tcp#media=video"
```

What a source says of itself: `GET /api/streams` lists, for a source that is
connected, go2rtc's `protocol` (`rtsp+tcp`) and `remote_addr` (the camera's
address and port) on its producer, and `transport`, `rtp_packets`, `rtp_lost`,
`rtcp_packets` and `jitter_ms` on its `sources` entry ([API.md](API.md)); none of them can
carry a credential.

## `http://` and `https://` - webcams

A `GET` of the URL, then what its `Content-Type` says:
`multipart/x-mixed-replace` is the camera's stream, one JPEG per part, for as
long as the response stays open; `image/jpeg`, `application/octet-stream` or
no type is one picture per request, asked every `#interval`; anything else is
an error naming the type. The track is `video, recvonly, JPEG`: no sound.
Basic and Digest from the URL's credential, sent to that origin only; up to 5
redirects.

| Fragment | Default | What it does |
|---|---|---|
| `#timeout=N` | 15 | the stall timeout in seconds, 1 to 3600, as for RTSP |
| `#interval=MS` | 100 | the time between two requests of a camera that serves one picture per request, 10 to 60000 ms (go2rtc asks again the moment it has the picture) |
| `#insecure` | off | does not check an `https` camera's certificate (go2rtc 1.9.15 checks none: a camera that works there with a certificate of its own needs it here) |
| `#fingerprint=sha256:<hex>` | none | `https` only (D67): pins the camera's certificate by its SHA-256 digest, as for `rtsps` (above), in place of `#insecure`: a camera with a certificate of its own is read, and nobody else's is. Refused beside `#insecure` |
| `#header=Name: value` | none | a header sent with every request to the source's own origin (D67, go2rtc's option): an API token, a gateway's key, a `User-Agent` or `Accept` of its own (they replace the defaults); written several times, at most 8, a name of at most 64 characters and a value of printable ASCII of at most 1024 bytes (a CR, LF or any control character is refused with the whole spec; `#` ends the option, so a value cannot hold one). The names the client writes itself (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`, `Upgrade`, `TE`, `Trailer`, `Expect`, `Keep-Alive`, `Proxy-Connection`) are refused. An `Authorization` of its own is sent as it is, and the URL's credential is not answered beside it. A redirect to another origin drops the headers, as it drops the credentials. The value is a credential: `rtsp://`-style, the API, the log and the web interface write `#header=Authorization: ***` |

```yaml
streams:
  street: "http://192.168.1.50/mjpg/video.mjpg"
  shop: "http://user:pass@192.168.1.51/snapshot.jpg#interval=500"
  roof: "https://192.168.1.52/video.mjpg#insecure#timeout=30"
```

A Motion JPEG stream is passed on as it came (RTSP as RTP/JPEG, WebRTC
through an H.264 transcode, `stream.mjpeg` and `frame.jpeg` as the camera's
own pictures); for a browser's WebRTC or MSE add an H.264 transcode (below).

## `publisher:` - a client publishes into the stream

`publisher:` takes no address and no option: nothing dials, nothing runs it.
It is the stream's place for a client that dials oxrtc and sends media.
`streams: { camera1: }` with nothing after the name is go2rtc's way to say
the same, and MediaMTX's `source: publisher`; oxrtc reads it as the one source
`publisher:`. It is **never opened by a reader**: a stream nobody publishes
into offers no media and a reader is refused at once (`GET /api/streams`
shows the source `idle`), and it is `publishing` while a client holds it, its
protocol, address, user and age in `publisher` of the source.

```yaml
streams:
  camera1:                            # FFmpeg publishes into it
  yard:                               # first the camera, then a client's stream if the camera is down
    - "rtsp://admin:secret@192.168.1.100/stream1"
    - "publisher:"
  backup:                             # first a client, the camera when none is there
    - "publisher:"
    - "rtsp://admin:secret@192.168.1.100/stream1"
```

A source is a place in the stream's order like any other: readers take the
first source that has what they want, so a client's stream is read only
where it comes first or where the sources before it have nothing. A client
that publishes into a stream that has no `publisher:` source is given one, shown as
`publisher:#ingest` and marked `derived`, after the stream's sources; it goes with
the client. Who may publish, into which names and how many is decided by
each protocol's publish policy (D80); nothing is open until the file opens it,
and no protocol has its keys yet (RTSP's come with F13P2).

## `stream:` - another stream of this server

`stream:<name>[?<query>]` reads stream `<name>` in the same process: its
consumers read that stream's own source, chosen when they subscribe, with the
query's filter (`video`, `audio`, `video=h264`, `audio=opus`). go2rtc's
spelling, a loopback RTSP URL of this server's own port
(`rtsp://127.0.0.1:8554/<name>?video`), is read the same way (its
`#timeout` is accepted and has no effect). A stream that would read itself,
directly or through others, is refused.

```yaml
streams:
  yard_src: "rtsp://user:pass@192.168.1.102/stream1"
  yard_video: "stream:yard_src?video"
  yard: ["rtsp://127.0.0.1:8554/yard_src?video#timeout=20", "ffmpeg:yard_src#audio=opus"]
```

## `webrtc:`, `whep://` and `wheps://` - a WebRTC peer

A stream pulled from a peer that speaks WebRTC: a go2rtc or a MediaMTX on
another machine, a camera with its own WHEP endpoint, later a vendor's cloud
(D103). Two spellings, go2rtc's and MediaMTX's:

| Source | What it is |
|---|---|
| `webrtc:http://host:1984/api/webrtc?src=hall`, `webrtc:https://...` | WHEP over HTTP, go2rtc's spelling |
| `whep://host:8889/hall/whep`, `wheps://host/hall/whep` | WHEP over HTTP and over TLS, MediaMTX's spelling |
| `webrtc:ws://host:1984/api/ws?src=hall`, `webrtc:wss://...` | go2rtc's own WebSocket signalling |
| `webrtc:wss://v-<id>.kinesisvideo.<region>.amazonaws.com/?X-Amz-...#format=kinesis#client_id=<id>` | Amazon Kinesis Video Streams' WebRTC as a viewer, the signed URL given as go2rtc takes it |
| `webrtc:...#format=<name>` | a vendor's dialect: `kinesis` (built), `openipc`, `switchbot` (WebSocket); `milestone`, `creality`, `wyze` (HTTP) |

**What is built, and what is not.** The address, every fragment below, the
credentials' redaction, the driver (one run is one session, closed at the peer
when the source stops, listed with go2rtc's `protocol` word `http+udp` or
`ws+udp`) and the dialect registry are in this build; a source with any of the
spellings is accepted, checked, and listed. The media engine is built
(`crates/webrtc/src/client`, [ARCHITECTURE.md](ARCHITECTURE.md)); the signalling of each dialect is the next step of the F29 programme
([ROADMAP.md](ROADMAP.md)): until then a pulled source fails when it runs with
`unsupported: the whep signalling is built by step WH2 of F29 and is not in this build`,
never played as something else. A `#format=` whose
dialect is not built is refused when the source is read, naming the step that
brings it: go2rtc plays an unknown `#format` as the plain dialect.

**Amazon Kinesis Video Streams, in the order it goes** (D222): the signed
socket is opened exactly as go2rtc's is (the same 10 s, no redirect, no `Origin`;
the URL is the credential, so no header is added unless `#token` or `#header=`
says so); video and audio are offered receive-only, `{"action": "SDP_OFFER",
"recipientClientId": <client id>, "messagePayload": <base64 of {"type":
"offer", "sdp": ...}>}` goes first and the viewer's candidates follow as
`ICE_CANDIDATE` (the payload is the candidate as a browser's
`RTCIceCandidateInit`, named by the offer's first section), never before the
offer; the master's `SDP_ANSWER` and `ICE_CANDIDATE` are read in whichever order
they arrive (a candidate before the answer is held and given to the engine
after it), 64 candidates each way, the answer awaited 10 s. A message the service
cut short, a payload that is not base64 or not the JSON its type names, a
`GO_AWAY`, a `RECONNECT_ICE_SERVER` and any message type nobody knows are
skipped; a `STATUS_RESPONSE` whose code is not 200 is kept and quoted when no
answer comes. The client id is `#client_id=`, else the signed URL's
`X-Amz-ClientId`; a source with neither is refused when it is read, naming
`#client_id`. The servers are `#ice_servers=` (the TURN list the service hands
out, `turns:` over TLS included; at most 8, none by default, never put in a
message). The socket stays until ICE is up and 5 s more, so a candidate the
master finds last is not lost (go2rtc closes at the connection). A signed URL
expires: the upgrade refused with `401` or `403` is `authentication refused`
and the log says a signed URL expires. A `webrtc:` source holds 16 KiB (other
schemes 4096 bytes), since a signed URL with a temporary credential's session
token and the TURN servers in `#ice_servers=` pass 4096; `#client_id` holds up
to 256 characters, as Amazon allows. Nothing signs a URL yet (WS4).

| Fragment | Default | What it does |
|---|---|---|
| `#format=<name>` | none | the vendor dialect, for the transport the address names (`milestone` on a `ws://` address is refused, as `kinesis` on `http://`); not on `whep://` |
| `#token=<bearer>` | none | sent as `Authorization: Bearer` (MediaMTX's `whepBearerToken`); printable ASCII, 1024 bytes at most; refused beside an `Authorization` `#header` |
| `#header=Name: value` | none | as for `http://` (above): at most 8, sent to the signalling's own origin only |
| `#timeout=N` | 15 | the stall timeout in seconds, 1 to 3600: no frame for this long ends the session and starts another |
| `#redirect=same\|any` | `same` | WHEP only: the redirects of the signalling stay on the host the address names (`same`), or may leave it, without the credentials (`any`); a hop from `https` to `http` is never followed |
| `#insecure` | off | does not check the signalling's certificate (`https`, `wss`, `wheps`); refused beside `#fingerprint` |
| `#fingerprint=sha256:<hex>` | none | pins the signalling's certificate by its SHA-256 digest (MediaMTX's `sourceFingerprint`), as for `rtsps` |
| `#dtls_fingerprint=sha256:<hex>` | none | the one certificate the peer's DTLS may present |
| `#stun_timeout=N`, `#handshake_timeout=N`, `#tracks_timeout=N` | 5, 10, 2 | MediaMTX's three timeouts, in whole seconds 1 to 120: how long a reflexive candidate may take to gather, how long ICE and DTLS may take to connect, how long the tracks may take to be known. go2rtc has none. The defaults are `webrtc.pull_stun_timeout_ms`, `pull_handshake_timeout_ms` and `pull_tracks_timeout_ms` (CONFIGURATION.md) |
| `#trickle=auto\|0\|1` | `auto` | `0` sends a complete offer (go2rtc's way), `1` sends it at once and trickles (MediaMTX's), `auto` is the dialect's own |
| `#ice=all\|relay` | `all` | `relay` never dials from an address of this side: media goes through a TURN server (D241), and with no usable `turn:` or `turns:` server the source fails |
| `#candidates=strict\|any` | `strict` | `strict` admits only the candidates whose address class the signalling host's own allows (a public peer cannot make this server probe a private address); `any` admits all |
| `#media=video\|audio\|video,audio` | both | as for `rtsp://` |
| `#codecs=<list>` | all | restricts the codecs offered: `h264`, `h265`, `opus`, `pcma`, `pcmu`; refused when with `#media` it leaves nothing to pull |
| `#ice_servers=<json>` | none | this source's own STUN and TURN servers, used after `webrtc.ice_servers` (D241): `[{"urls":["stun:host:3478"]},{"urls":"turn:host","username":"u","credential":"c"}]` (go2rtc's Kinesis and OpenIPC read the same JSON); at most 8 servers of 4 URLs, `stun:`, `stuns:`, `turn:` or `turns:` |
| `#client_id=<id>` | none | the identity a signalling service asks for |
| `#username=`, `#password=` | none | `#format=milestone`: the XProtect login (required; percent-decoded, `%23` is a `#`); the password is `***` in every listing |
| `#cameraId=`, `#streamId=` | none | `#format=milestone`: the camera (required) and its stream |
| `#playbackTime=<ISO 8601>`, `#skipGaps`, `#speed=N` | live | `#format=milestone`: play a recording from a zoned time (`2024-02-29T10:15:00Z`), skip the gaps between sequences, at a speed above 0 and at most 32; the last two need a `#playbackTime` |

**Creality and Milestone** (F29 WH3, D214). `webrtc:http://printer:8000/call/webrtc_local#format=creality` sends the
base64 JSON offer go2rtc sends (video only, `Content-Type: plain/text`) and repairs the printer's answer before it is
applied. `webrtc:https://vms.example/api#format=milestone#username=op#password=...#cameraId=<guid>` logs in, opens a
session, answers the server's offer, renews the token and ends the session; add `#playbackTime=2024-02-29T10:15:00Z`
(`#skipGaps`, `#speed=2`) to play a recording. Neither has been tried on a real printer or a real VMS
([COMPATIBILITY.md](COMPATIBILITY.md)).

An unknown fragment is refused naming the ones the source reads, and a value
is never quoted in a refusal (a token, a header and a TURN credential are
values). No public STUN or TURN server is ever added: the servers are
`webrtc.ice_servers`, the source's own and, for WHEP, the answerer's.

```yaml
streams:
  door: "whep://192.168.1.60:8889/door/whep#token=secret-bearer"
  lobby: "wheps://mtx.example.net/lobby/whep#fingerprint=sha256:0f4b9a1c2d3e4f5061728394a5b6c7d8e9f00112233445566778899aabbccdd0"
  yard: "webrtc:http://192.168.1.61:1984/api/webrtc?src=yard#media=video#timeout=30"
  gate: "webrtc:ws://192.168.1.61:1984/api/ws?src=gate#ice=relay#ice_servers=[{\"urls\":\"turn:turn.example.net:3478\",\"username\":\"u\",\"credential\":\"c\"}]"
```

The signalling address and the options are an SSRF vector for whoever may
`PUT /api/streams`: the same gate as every scheme (`api.allow_stream_changes`),
and the address's credential, `#token`, `#header` values and `#ice_servers` are
written `***` by the API, the log and the web interface ([SECURITY.md](SECURITY.md),
[THREAT_MODEL.md](THREAT_MODEL.md)).

## `ffmpeg:` - transcodes

`ffmpeg:<input>#<fragments>`: FFmpeg reads `<input>` and the stream gets
what it encodes. `<input>` is a stream of this server by name (read through
the RTSP server, nothing on the network), an `rtsp(s)://` URL or an
`http(s)://` URL. A stream may name itself (`ffmpeg:<own name>#audio=opus`,
what Home Assistant writes): the transcode reads the stream's other sources,
never itself. FFmpeg runs from an argument vector built from the templates
of the file's `ffmpeg:` section and go2rtc's built-in ones
([CONFIGURATION.md](CONFIGURATION.md)), never through a shell, confined on
Linux by `oxrtc-exec` and killed with oxrtc.

A transcode **declares its output**: `ffmpeg:cam#video=h264` is known to give
H.264 before it runs, so a viewer that can take the camera's own codec never
starts it, and FFmpeg starts only for the viewer who needs it.

| Fragment | What it does |
|---|---|
| `#video=<codec>` | encode the picture: `h264`, `h265`, `mjpeg` (alone, no other `#video` and no `#audio`), `copy`, or the name of a template of the file. Repeated, several tracks (go2rtc's multi-codec mode) |
| `#audio=<codec>` | encode the sound: `opus`, `opus/16000`, `pcma`, `pcmu`, `pcm` and their `/8000`, `/16000`, `/48000`, `aac`, `aac/16000`, `copy`, or a template's name. `opus`, `pcma`, `pcmu` and `pcm` of a G.711 or L16 input are made inside oxrtc with no FFmpeg (`ffmpeg.native_audio`) |
| `#width=W`, `#height=H` | scale, 1 to 16384, or `-1` for the side that keeps the shape |
| `#rotate=90`, `180`, `270`, `-90` | turn the picture clockwise |
| `#hardware`, `#hardware=<engine>` | encode on this machine's GPU (F16 FFHW3, D226): `#hardware` takes the first engine of the platform's order whose probe worked for the codec, `#hardware=cuda` (or `vaapi`, `v4l2m2m`, `dxva2`, `videotoolbox`, `rkmpp`, and oxrtc's `qsv`, `amf`, `mf`) forces one. Decode, scale and rotation move to the engine as go2rtc's `MakeHardware` does; a codec the engine has no template for (`mjpeg` on `cuda`) stays in software. `#hardware=software` and a source with nothing to encode change nothing; any other word is refused with the list |
| `#bitrate=B` | the video rate, `2000k`, `4M` or bits a second (`-b:v`, `-maxrate`, `-bufsize`) |
| `#raw=<template or arguments>` | add a template's arguments, or checked inline arguments (`#raw=-vf transpose=1`, `#raw=-ss 00:00:20`, `#raw=-r 10`: an allow-list of options and filters, D167), to the output options, before the codec arguments, in the order written; a `-vf` chain joins the filters of `#width`, `#height` and `#rotate`. Home Assistant's own mirrored and turned camera layouts are built in (D67, D6 narrowed): `#raw=-vf hflip`, `-vf vflip`, `-vf transpose=2,vflip` and `-vf transpose=1,vflip` are exactly what its go2rtc integration writes, with `-vf transpose=1`, `-vf transpose=2`, `-vf hflip,vflip`, `-vf vflip,hflip`, `-vf transpose=1,hflip` and `-vf transpose=2,hflip`; each stands for a fixed filter chain of oxrtc's, joined with the chain `#width`, `#height` and `#rotate` make (go2rtc runs two `-vf` and FFmpeg keeps the last), and a bare word is a template's name that must exist (an operator's template of that very text wins); anything the table does not take (`-y`, `-i`, `-filter_complex`, `-metadata`, a `movie=` filter, a path) is refused with the first bad token named, and goes in a template of the `ffmpeg:` section |
| `#input=<template or arguments>` | read the input with a template of the file instead of `rtsp` or `http`, or with inline input options that end with `-i {input}` once (`#input=-timeout {timeout} -i {input}`, `#input=-fflags nobuffer -flags low_delay -i {input}`; `{timeout}` is the `#timeout` in microseconds; `-f` may name decklink, v4l2, alsa, dshow, avfoundation, gdigrab or x11grab; D167) |
| `#timeout=N` | the input's socket timeout and the source's stall timeout, 1 to 3600 s (the `timeout` template's 5 otherwise) |
| `#query=<key=value>` | add to the query of a stream read by name (`#query=queue=recorder`) |
| `#async` | FFmpeg dates the input by the wall clock (`-use_wallclock_as_timestamps 1 -async 1`) |

Refused with the reason: `#drawtext` (not supported yet),
`#video=raw` (oxrtc carries no raw video track: the refusal names `GET /api/stream.y4m?src=<stream>&format=gray8`, which decodes any stream, D225),
`#audio=mp3`, `#audio=pcml` (outputs RTP cannot carry here),
an input of another scheme (a file, a device: M6).

```yaml
ffmpeg:
  low_delay: "-fflags nobuffer -flags low_delay -i {input}"
streams:
  gate_src: "rtsp://user:pass@192.168.1.103/h265"
  gate:
    - "rtsp://127.0.0.1:8554/gate_src?video"
    - "ffmpeg:gate_src#video=h264#width=1280#height=720#bitrate=2000k"
    - "ffmpeg:gate_src#audio=opus"
  gate_turned: "ffmpeg:gate_src#video=h264#rotate=90"
  gate_jpeg: "ffmpeg:gate_src#video=mjpeg#width=640"
  shed: "ffmpeg:rtsp://user:pass@192.168.1.104/stream1#video=copy#audio=aac#input=low_delay#timeout=10"
  attic: "ffmpeg:http://192.168.1.53/mjpg/video.mjpg#video=h264"
```

### HLS through FFmpeg (HSPR2, D223)

`ffmpeg:https://host/live/index.m3u8#video=copy#audio=aac` reads an HLS playlist with FFmpeg, as go2rtc's own
README advises for what its reader cannot (fMP4 segments, AES-128, a master playlist, an AAC that FFmpeg must
re-wrap): it is the fallback for what the native HLS reader refuses. A URL whose path ends in `.m3u8` is given
the `hls` input template ([CONFIGURATION.md](CONFIGURATION.md)); any other URL that is a playlist (a token path, a
`/playlist` route) says `#input=hls`. Proven on the real path with FFmpeg 8.0.1 packaging a live window: MPEG-TS and
fMP4 segments, a master playlist, AES-128 (FFmpeg fetches the key and decrypts), a playlist that has ended
(`#EXT-X-ENDLIST`, read with `-re` as a template of the file), the picture copied or transcoded to H.264, a WebRTC viewer
decoding it from a keyframe (`apps/oxrtc/tests/hls_source_ffmpeg.rs`).

What FFmpeg does not do, and the native reader does: it exits when the origin's playlist answers an error for ten
seconds (oxrtc starts it again, and the viewer waits for the next first picture), it cannot be asked to start at the
newest segment without waiting a segment for it (`-live_start_index -1` made the first picture 2.4 s later,
measured), and it reads a playlist's segments from any http host the playlist names. Every http input runs under
`-protocol_whitelist http,https,tcp,tls,crypto`, so a playlist cannot send FFmpeg to a file or a socket
([THREAT_MODEL.md](THREAT_MODEL.md)).

## `rtp://` and `udp+rtp://` - an encoder pushes RTP

The source **listens**: the URL names the local address and port, an encoder
sends RTP to it (`ffmpeg -re -i ... -f rtp rtp://host:5004`). Nothing is dialled
out, so the socket is bound when the stream's first reader asks, and released
`api.idle_grace_ms` after the last one leaves. The socket layer is the one of
`sources:` ([CONFIGURATION.md](CONFIGURATION.md)): `sources.udp_read_buffer_kib`
is the receive buffer, `sources.max_listeners` bounds every listening socket
together. `0.0.0.0` listens on every interface (said in the log); a multicast
group (`rtp://239.1.2.3:5004`) is joined.

An RTP stream does not say what it carries, so the source is told:
`#sdp=<base64url of the SDP>` (what `ffmpeg -sdp_file` writes: the
`sprop-parameter-sets` of H.264 and the `config=` of AAC come from it), or the
shorthands `#video=h264` and `#audio=opus`. One port carries every media,
told apart by payload type (MediaMTX's way); FFmpeg writes one output per
stream, so `#audio_port=` moves the sound to a port of its own. The media are
the first video and the first audio the description lists that oxrtc carries
(H.264, H.265, Motion JPEG; Opus, G.711, AAC, L16); RTP that carries MPEG-TS
comes with RAWNET4.

| Option | Default | What it does |
|---|---|---|
| `?source=<ip>` | none | only this sender's datagrams are taken (the others are counted); with a group it is a source-specific join. An SDP's `source-filter` is the default |
| `?interface=<name or ip or all>` | the route's | the interface a group is joined on |
| `#sdp=<base64url>` | | the SDP of the media, 8 KiB and 8 media sections at most |
| `#video=h264[/pt]`, `h265`, `mjpeg` | | a video track without an SDP: payload type 96 (26 for `mjpeg`) unless `/pt` says; `#video_fmtp=` is the SDP's `fmtp` text |
| `#audio=opus[/pt]`, `pcma`, `pcmu`, `aac`, `l16` | | a sound track: Opus 97, A-law 8, mu-law 0, the others 97; `#audio_rate=`, `#audio_channels=` and `#audio_fmtp=` complete it (AAC needs `#audio_fmtp=` with its `config=`) |
| `#audio_port=N` | the URL's | a second socket for the sound |
| `#buffer=KiB` | `sources.udp_read_buffer_kib` | the receive buffer of this source's sockets |
| `#max_pps=N` | 50000 | datagrams a second a socket takes before it sheds the rest (counted) |
| `#timeout=N` | the server's | the silence, in seconds, after which the source is started again |
| `#media=video` or `audio` | both | keeps one kind |

The receiver puts packets that arrive out of order back in order inside a
window of 32 packets or 100 ms, counts what never comes (a warning in the log
at most every 10 s, `lost` in `GET /api/streams`), and shows what it did with
the rest: `reordered`, `duplicate`, `late`, and `dropped` (not RTP, a payload
type nobody asked for, another sender, over the ceiling). **A track is locked to
the first sender (its SSRC) of the run**: another SSRC on the same payload
type is ignored until the first has been silent for 2 s, when it takes over and
the source starts the run again. MediaMTX 1.21.3 does not lock: anyone who can
send to the port can put pictures in the stream (D172 in
[DECISIONS.md](DECISIONS.md)). `?source=` is the protection where the network
is not trusted; an attacker who can spoof the sender's address can still send,
UDP has no better.

```yaml
streams:
  # FFmpeg: ffmpeg -re -i cam.mp4 -c copy -f rtp "rtp://127.0.0.1:5004"
  encoder: "rtp://127.0.0.1:5004#video=h264#audio=opus#audio_port=5006"
  # A multicast group from one head-end
  iptv: "udp+rtp://239.1.2.3:5004?source=10.0.0.5&interface=all#video=h265#audio=pcma"
  # With the SDP FFmpeg wrote: base64url of the file
  described: "rtp://0.0.0.0:5004?source=10.0.0.5#sdp=dj0wDQptPXZpZGVvIDUwMDQgUlRQL0FWUCA5Ng0KYT1ydHBtYXA6OTYgSDI2NC85MDAwMA0K"
```

## `udp://` and `udp+mpegts://` - an encoder pushes MPEG-TS

The source **listens**, as `rtp://` does: the URL names the local address and
port, an encoder sends an MPEG-TS stream to it (`ffmpeg -re -i ... -c copy -f
mpegts "udp://host:1234?pkt_size=1316"`, an IPTV head-end, OBS, GStreamer). The
socket layer, the bounds (`sources.udp_read_buffer_kib`, `sources.max_listeners`)
and the multicast rules are the ones of the RTP source above. Nothing says what
the stream carries: the tracks are **discovered** from the stream's own tables,
announced when every stream of the program has given a picture or `#probe=` ms
of its time have passed (go2rtc and MediaMTX fix the list at the start; here a
stream that appears later is added, with the track list told again). H.264 and
H.265, AAC (ADTS and LATM), Opus and G.711 are read ([COMPATIBILITY.md](COMPATIBILITY.md)
lists what the transport-stream reader does with each); a stream of any other
codec is skipped with a line in the log, and a program with none refuses the
source with MediaMTX's words. Packets of 188 bytes, 192 (M2TS) and 204 are
read; datagrams may cut the stream anywhere, since the datagram boundary means
nothing to a transport stream.

| Option | Default | What it does |
|---|---|---|
| `?source=<ip>` or `#source=<ip>` | none | only this sender's datagrams are taken (MediaMTX's query; the fragment says the same, and the two must agree) |
| `?interface=<name or ip or all>` or `#interface=` | the route's | the interface a group is joined on |
| `#program=N` | the first | the program number of a stream with several |
| `#probe=ms` | 1000 | how much of the stream's time is read before the tracks that have a picture are announced (100 to 30000) |
| `#format=` | `mpegts` | a raw bitstream pushed over UDP instead (`h264`, `hevc`, `adts`, `mjpeg`, ...), read by the raw-format reader of that name; only for `udp://`. `#fps=N` or `N/D` gives a bitstream its picture rate |
| `#buffer=KiB` | `sources.udp_read_buffer_kib` | the receive buffer of this source's socket |
| `#max_pps=N` | 50000 | datagrams a second taken before the rest are shed (counted) |
| `#timeout=N` | the server's | the silence, in seconds, after which the source is started again |

**The sender is locked.** The first sender to send whole transport-stream
packets (a datagram that is a multiple of 188, 192 or 204 bytes, each with its
sync byte) holds the source: a datagram from any other address and port is
counted and ignored for as long as the first one talks, and the lock goes
to another sender only after 2 s of silence (an encoder restarted from another
source port is carried on, a stranger while the encoder talks is not). Neither
MediaMTX 1.21.3 nor go2rtc 1.9.15 does this ([DECISIONS.md](DECISIONS.md) D210). The
datagrams wait for the reader in a queue of at most 4 MiB, and what does not fit is
shed and counted. `GET /api/streams` shows the sender as the peer, `rtp_packets`
(datagrams taken), `rtp_lost` (breaks of the continuity counters: at least one
packet each), `rtp_duplicate` (the standard's one repeat) and `rtp_dropped`
(another sender, not the stream's format, over the ceiling, queue full).

```yaml
streams:
  # FFmpeg: ffmpeg -re -i cam.mp4 -c copy -f mpegts "udp://127.0.0.1:1234?pkt_size=1316"
  encoder: "udp://127.0.0.1:1234"
  # An IPTV head-end on a group, one program of several
  iptv: "udp+mpegts://239.1.2.3:1234?source=10.0.0.5&interface=all#program=2"
  # Over a bad link: a bigger buffer and a longer wait for the first picture
  link: "udp://0.0.0.0:5000#buffer=16384#probe=3000#timeout=15"
```

## Changing a stream's sources

`PUT` and `PATCH /api/streams` (and a configuration written by the API) on a stream that
exists change its list of sources **in place** (D67): the stream, its readers (WebRTC, RTSP,
HLS, MSE, MP4, the web interface's, those reading it through an alias or a derived Motion
JPEG stream) stay. A source that is in both lists is kept running as it is, with its
connection and its cached group of pictures, and a source that is not in the new one is
stopped. A reader that was reading a stopped source resolves its media again among the new
sources and goes on from the new source's next keyframe, on the same clock (the hub's
timeline is wall-clock anchored, and the reader's dates never step back across the change);
a reader that cannot take the new sources' codecs ends, as it does when a camera reconnects with another one
(an RTSP reader's description and a WebRTC session's negotiated codec are fixed: H.264 to H.264 goes on, H.264 to H.265 ends them). go2rtc keeps
its consumers on a changed stream; MediaMTX reloads a changed path without
disconnecting the readers it can keep. A stream that is removed (`DELETE`) still ends its
readers.

## Several sources, one stream

A reader is given the first source whose codecs it takes; a source that
cannot give them is not opened. One stream can therefore hold a camera's own
H.265 and an H.264 transcode of it: a browser whose WebRTC or MSE decodes
the camera's profile and level gets the camera's picture with no FFmpeg
running; another gets the transcode, which starts for it alone. The sound
works the same way: a camera's AAC goes to MSE and HLS as it is, an Opus
transcode of it to WebRTC.

```yaml
streams:
  drive_src: "rtsp://user:pass@192.168.1.105/main"
  drive:
    - "rtsp://127.0.0.1:8554/drive_src"           # the camera's H.265 and AAC, as they are
    - "ffmpeg:drive_src#video=h264"               # for a browser without H.265
    - "ffmpeg:drive_src#audio=opus"               # for WebRTC
```

## `hass:` - Home Assistant's own files (HASIMP1: the readers; HASIMP2: the names)

The cameras an operator set up in Home Assistant are read from its configuration
directory, never from the network: `.storage/core.config_entries`, and for the names
`.storage/core.entity_registry` (only the `camera.*` entities) and
`.storage/core.device_registry` - three files, opened by name, bounded (32 MiB a file,
4096 entries, 1 MiB a record, 32 levels of nesting), each read again once if Home Assistant
is replacing it ([D124](DECISIONS.md)). Each camera config entry comes to one of three things:
an oxrtc source the files give, a camera only the live API can serve, or one nothing can serve
(with the reason). What a domain becomes, each form checked against Home Assistant 2026.11.3's own
`camera.py`:

| Domain | Becomes | From |
|---|---|---|
| `generic` with a `stream_source` | that address; the entry's `username` and `password` put in when the address has none and both are set (what Home Assistant does, go2rtc does not); `#transport=` from `rtsp_transport` on an RTSP address; `#insecure` when `verify_ssl` is off on a TLS one | `options`, and `options.advanced` for the keys the 2026.11 migration moved |
| `generic` with a template (`{{`, `{%`, `{#`) | a camera Home Assistant must render: needs the live API | |
| `generic` with only a `still_image_url` | an `http(s)` snapshot source, `#interval` from `framerate` (500 ms at the default of 2) | |
| `mjpeg` | its `mjpeg_url`, the entry's login replacing the URL's | `options` |
| `foscam` | `rtsp://<login>@<host>:<rtsp_port>/video<Main or Sub>`, the login percent-encoded; a camera set up with `rtsp_port` 0 has no stream | `data` |
| the 20 integrations whose address is computed at run time (`amcrest`, `axis`, `reolink`, `onvif`, `tplink`, `unifiprotect`...) | needs the live API: the address comes from the device or a cloud account, not from what the entry stores | |

A disabled entry or a disabled camera entity is listed and reported unusable. A secret (a
login in a `stream_source`) lives in a redacting type and never reaches a log, a listing or an
error. go2rtc reads the `generic` camera's address alone, as it stands, and none of the rest:
the table of differences measured on 1.9.15 is in [D124](DECISIONS.md). Not yet: cameras
written in YAML (HASIMP3), `homekit_controller`, `onvif` as a source and `roborock` (HASIMP4).

### Names: `hass:<name>` from the files (HASIMP2, [D184](DECISIONS.md))

With `hass.config` set, `hass:<name>` is the camera of that name in the files, served as the address they
hold (`rtsp://...`, an `http(s)` snapshot or Motion JPEG URL), and the live API only for what the files cannot
serve (a camera whose address Home Assistant computes, or a name they do not hold) unless the source says
`#static` (the files alone) or `#live` (the API alone). The key is tried in this order, each exactly and then
ignoring case: the entry's **title** (go2rtc's only key), the **entity id** (`camera.front_door`), the **names**
(the name you gave the entity, the integration's name for it, the device's name), the integration's **unique id**,
the **entry id**. Two cameras at one rung are refused, naming both and what to type
(`ambiguous: camera.a (Hall) and camera.b (Hall); use the entity id`): go2rtc keeps whichever entry it read
last. A name that is nowhere offers up to five near ones. `hass.entities` (a name and a source) is your own table,
searched first, and works with no `hass.config`.

The options of the `hass:` source reach the address (`hass:Hall#timeout=20` is the camera's `#timeout=20`;
`#interval=` its snapshot rate) and replace the file's own of that name; `#mode`, `#live`, `#static`, `#tls` and
`#insecure` are Home Assistant's and stop here. The files are looked at again at every connection (a stat of three
files, a reading only if one moved) and every `hass.refresh_s`, so an address you change in Home Assistant is the one
the next connection uses, with neither server restarted and the stream not rebuilt; a file that is deleted or half
written keeps the last reading and the log says so once. The address is a source like any other: a scheme this build
has no driver for (`exec:`, which no file can start; `homekit:` before its lane) is declined naming it, and a file
whose address is itself a `hass:` source is declined. What the stream lists is `hass:<name>`, never the address.

### Cameras written in YAML (HASIMP3, [D228](DECISIONS.md))

A camera of `configuration.yaml` (the `ffmpeg` platform; `generic`, `mjpeg`, `uvc`... of an older installation) is found as well, by its name or by
its entity id (`camera.` and Home Assistant's slug of the name: `Front door` is `camera.front_door`, a second one of the name `camera.front_door_2`;
a name written in an alphabet this build does not transliterate has no entity id but is found by its name). Only the keys `camera` and `camera <anything>`
are read, with `!include`, `!include_dir_list`, `!include_dir_merge_list`, `!include_dir_named`, `!include_dir_merge_named` and `!secret` (from the
`secrets.yaml` beside the file, then each directory above) resolved; `!env_var` and every other tag are ignored with a log line, `packages:` is not
followed. The stream of an `ffmpeg` camera is the **last space-separated word of `input`** (`-rtsp_transport tcp -i rtsp://cam/x` is `rtsp://cam/x`), as
Home Assistant takes it. Every file stays below `hass.config` (an absolute path, a `..` that leaves it or a link that leaves it is refused with a note),
at most 64 files of 4 MiB, includes four deep, 4096 cameras, and a document that expands through aliases is refused. The files are followed like the
storage ones: a file edited into something that does not parse keeps the last cameras and says so once.

### The live API (HASAPI1 and 2: the connection, TLS, the Supervisor, the token; the stream modes come with HASAPI3 to 5)

A camera the files cannot serve is asked of Home Assistant itself, over its WebSocket API
(`/api/websocket`, `ws://` or `wss://`), read from Home Assistant 2026.11.3's own source. The
spellings (every refusal names what is wrong and never quotes the token):

| Spelling | Means |
|---|---|
| `hass:camera.front_door` | that entity of the instance `hass.url` names ([CONFIGURATION.md](CONFIGURATION.md)) |
| `hass:Front door` | the camera of that friendly name (case ignored) in the live listing; two of one name are refused |
| `hass://host[:port]?entity_id=camera.x&token=...` | go2rtc's remote spelling; the port is the scheme's own (80, or 443 with `#tls`) as go2rtc reads it |
| `hass://supervisor?entity_id=camera.x` | go2rtc's add-on spelling: the Supervisor's proxy, `ws://supervisor/core/websocket`, with the add-on's `SUPERVISOR_TOKEN`; refused when that variable (or `hass.token`) is not set |

Options: `#tls` (`wss://`), `#insecure` (do not check the certificate), `#mode=auto|webrtc|hls|mjpeg|snapshot`,
`#timeout=N` (the stall timeout, 1 to 3600 s), `#interval=MS` (the pause between snapshots, 100 to 60000),
`#live` and `#static` (which side of the resolver; they exclude each other); other options are left for the
source the camera resolves to.

**Where a token goes.** The token a `hass://` spec carries (`token=`) is sent only to that host. The stored one
(`hass.token`, or the content of `hass.token_file`) is sent only to the host of `hass.url`: a `hass://` spec of
the same host and port uses it (and over TLS where `hass.url` is `http`, never the reverse: the same host in clear
would carry an `https` instance's token in clear), a spec of any other host with no `token=` is refused with "no
token for this host". The Supervisor's token goes only to the Supervisor's address, which is `hass.supervisor_url`
(`http://supervisor`) and nothing a source can say: no fragment moves it. Nothing prints a token: not the log, not
`/api/streams`, not an error, not a `Debug` (go2rtc 1.9.15 lists the whole URL, token included, in `/api/streams`).

**TLS.** `hass.url: https://...` or `#tls` on a `hass://` spec is `wss://`, with the certificate verified against
the system's roots and the host named (SNI included); go2rtc has no TLS at all and sends the token in clear.
`hass.ca_file` adds a private authority (Home Assistant's own self-signed `http: ssl_certificate` is the common
case: point `hass.ca_file` at that certificate). `#insecure` on a source, or `hass.verify: false` for all of
them, takes any certificate and warns at every connection. A refusal names its cause and never the token: "its
issuer is not trusted (hass.ca_file trusts a private authority; ...)", "it has expired", "it is not valid for the
host name used", "it is not valid yet".

**The token.** `hass.token`, or `hass.token_file`: a plain file of at most 4096 bytes read at **each** connection,
never cached, so a rotated Docker or Kubernetes secret is followed by the next connection and nothing waits for a
restart (a file readable by group or others is warned about once, on Unix). `hass.supervisor: true` (or
`SUPERVISOR_TOKEN` set with no `hass.url`) sends `hass:<camera>` through the Supervisor's proxy; that variable is
what the Home Assistant add-on gets, and the add-on's own interface listener and ingress path are the add-on
lane's, not this key's.

**A refused token is sent three times, then never again** until the token changes (`hass.auth_attempts`).
Home Assistant counts wrong logins per address and, with `http: ip_ban_enabled` set, bans the address after its own
`login_attempts_threshold` of them, which also locks the operator's own browser out; this server cannot see that
number, so the count is the operator's to set under it (1 where Home Assistant bans at the first wrong login). The
third `auth_invalid` (or a 403 from the ban middleware) for an address and a token stops the dialing: the source keeps its slow authentication backoff
(30 s doubling to 10 min) but each turn of it costs no connection, and a rotated `hass.token_file` or an edited
spec is a new token and gets its own three. A connection that is refused or reset (a Home Assistant restart takes
one to two minutes) is retried on the ordinary cadence; a close with code 1001, 1012 or 1013 and an HTTP 5XX or
429 are `Busy`: Home Assistant is stopping or starting, and is asked again on the backoff.

```yaml
streams:
  porch: hass://ha.example:8123?entity_id=camera.porch&token=LONG_LIVED_TOKEN
```

What a source does today: it takes one shared connection to its instance (every source of an instance
leases the same one, opened with the first and closed 30 s after the last), logs in, resolves the camera
and reads `camera/capabilities`; then, for a camera that lists `web_rtc` (mode `auto` or `#mode=webrtc`), it reads
it over WebRTC (below). A camera that does not list it ends with the reason "no stream mode yet ..." naming what it
does offer (an `Unsupported`: asking again does not help) until the HLS, MJPEG and snapshot modes land (HASAPI5), and
`#mode=webrtc` on a camera without `web_rtc` says "does not offer WebRTC through Home Assistant (it offers: hls)". go2rtc
opens a new WebSocket for each request and never times one out; the tables are in [D128](DECISIONS.md) and
[D145](DECISIONS.md).

### Mode `webrtc` (HASAPI3): the current protocol of `camera/webrtc/*`

The exchange of Home Assistant 2026.11.3 (`components/camera/webrtc.py`), recorded from it in
`crates/hass/tests/fixtures/real_client_config.json`, `real_offer_provider.json` and `real_offer_native.json`:

| step | what oxrtc sends or reads |
|---|---|
| 1 | `camera/capabilities` must list `web_rtc` (else the mode is refused naming what the camera offers) |
| 2 | `camera/webrtc/get_client_config {entity_id}`: the ICE servers Home Assistant hands its browsers are read into the session's configuration beside `webrtc.ice_servers` - the client gathers host candidates only for now, so neither list is used (ROADMAP, F29) - (only `stun:`, `stuns:`, `turn:`, `turns:` URLs are kept, at most 8 servers of 8 URLs; a TURN credential is a secret and never shown), and a named `dataChannel` is opened in the offer as its `application` line (Nest, Ring and Matter cameras need it; the channel is opened and its messages are ignored) |
| 3 | the offer: picture and sound, receive only, with **every host candidate already in the SDP** and sent at once. go2rtc's `hass://` waits for ICE gathering to finish before it sends anything |
| 4 | `camera/webrtc/offer {entity_id, offer}` is a subscription: a null result, then the events `session` (the id the candidates name), `answer` (applied: at most 64 KiB), `candidate` (handed to the engine: at most 32 per session, the engine's own admission refuses a class of address that Home Assistant's address is not in), `error` (`webrtc_offer_failed`: `Declined` with Home Assistant's message) |
| 5 | this side's own candidates found after the offer go with `camera/webrtc/candidate {entity_id, session_id, candidate}` (at most 32); an empty candidate ends them |
| 6 | the session ends with `unsubscribe_events` on the offer's subscription: when the last reader leaves, on a failed ICE, after 30 s without an answer, after 15 s of the answer without ICE connected, and when the run is dropped for a stall, so Home Assistant's provider never keeps a session nobody reads |

One session per source, on its own UDP socket (not the WHEP socket), at most `hass.max_sessions` together
(`Limit`: "hass.max_sessions"). Frames reach the readers through the engine's depacketizers (H.264, H.265,
Opus, G.711). The stream's listing shows `hass:<entity>`; the token is in no listing, log or error.

go2rtc 1.9.15's `hass://` sends `camera/web_rtc_offer`, a command Home Assistant removed (measured, D126): its source
fails against every release since 2024.11.0, so this mode is the only way a current Home Assistant's camera reaches
an NVR through a gateway of this kind; MediaMTX has no Home Assistant source. The decision is [D230](DECISIONS.md).

## A source that is away: `always_available:`

A stream listed in [`always_available:`](CONFIGURATION.md) does not go dark when its source does. The
binary hands the hub one maker (`apps/oxrtc/src/gap.rs`: the H.264 picture of `oxrtc-slate` and the silence of
every sound codec it makes, as one run for the whole shape) and the section's answer for a name, asked when a
stream looks, so a stream made after the start (`PUT /api/streams`, a restart) that matches `*` or a
`~pattern` has its slate too. A source whose connection goes quiet for `quiet_ms` (2 s at least once its
rhythm is learned, the stall timeout before), or that ends, shows the slate in the camera's size, profile and
sound until its next keyframe, and the stream never ends for a reader. `hold: true` reads the source from the
start, as `preload:` does, so the slate is there for the first viewer of a camera that is down and the source
is connected when nobody watches. A `file` or `image` slate is read at load but not shown yet (a stream that
asks for one keeps today's behaviour and the log says so once). Measured on the real path with go2rtc as the
camera server and FFmpeg `-xerror` as the reader (`apps/oxrtc/tests/always.rs`): [OUTPUTS.md](OUTPUTS.md).

## What go2rtc or MediaMTX reads that oxrtc does not yet

[PARITY.md](PARITY.md) names the milestone of each: RTSP over UDP and
multicast, RTSP over WebSocket or HTTP, a camera's backchannel
(two-way audio), SRT and HLS as inputs, a pulled WebRTC source's signalling and engine (above), ONVIF, FFmpeg's
files, devices and hardware encoders, a test pattern, HomeKit, the vendor
and cloud protocols (Tapo, DVR-IP, Nest, Ring...), and the raw HTTP and TCP
formats (FLV, MPEG-TS, ADTS, WAV, Y4M). `exec:`, `echo:` and `expr:` stay
refused, with no key to allow them ([SECURITY.md](SECURITY.md)).
