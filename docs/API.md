# HTTP API

Every route below is served on `api.listen` (`127.0.0.1:1984` by default).
The surface is go2rtc 1.9.15's - its paths, its query parameters, its
answers - so that go2rtc's clients (openIVR, Home Assistant's `go2rtc`
integration, the WebRTC Camera card, go2rtc's own player) work unchanged;
what oxrtc adds is marked **oxrtc only**. The same routes are described for
programs in OpenAPI 3.1 at `GET /api/openapi.yaml`. Two tests hold this page
to the server: `crates/api/tests/api_doc.rs` fails when a route of the router
or of the OpenAPI file is missing here, or a route here is not answered or not
in the OpenAPI file; `crates/api/tests/openapi.rs` holds the OpenAPI file to
the router both ways. The wire details of each answer, measured against
go2rtc, are in [COMPATIBILITY.md](COMPATIBILITY.md).

## Authentication

Every request needs the API's credential, **loopback included** (go2rtc lets
any process of the machine in by default):

- HTTP Basic with `api.username` and `api.password`;
- or `Authorization: Bearer <api.token>`.

A missing or wrong credential is `401` with `WWW-Authenticate: Basic` (`Bearer`
when no `api.username` is set, and for a request a page's script or element
sends, `Sec-Fetch-Mode` other than `navigate`, or one carrying a session
cookie: no browser opens its own prompt over a page for it). A
credential in the query string is not one (it would land in proxies' logs and
browser history). With `api.allow_unauthenticated: true` and no credential
configured, every request is taken, and the log says so at every start. The
only routes read without the credential are an HLS or DASH session's own
(`/api/hls/...`): they take the session's 128-bit id, which only an
authenticated `stream.m3u8`, `stream.mpd` or `/api/ws` hands out.

**The web interface's session** (D58). A browser has a third way:
`POST /api/login` with the token, or the user name and password, typed once on
`login.html`, answers a session cookie (`oxrtc_session_<port>`, the port the
request's `Host` names, so that two servers of one host name keep a session
each - `oxrtc_session` when it names none; `HttpOnly`,
`SameSite=Strict`, `Path=/`, no `Max-Age`: it ends with the browser;
`__Host-oxrtc_session[_<port>]` and `Secure` when a TLS proxy says
`X-Forwarded-Proto: https` or `Forwarded: proto=https`), which every route
takes in place of the credential, but only from a page of this server:
`Sec-Fetch-Site: same-origin` (or `none`, what the operator typed), or,
without fetch metadata, no `Origin` or one of exactly the request's `Host`,
whatever `api.origin` says. A session ends 8 hours after its last use, 24
hours after its login, at `POST /api/logout`, or when 64 newer ones push the
least recently used out; the server's restart ends them all. A browser that
navigates to a page of the interface without a credential is sent `303` to
`login.html?next=<the page>` - but where `api.username` is set and no session
cookie is sent, it is still challenged `Basic` (the browser's prompt, a preset
credential), with a page that goes to the login page if the prompt is
cancelled. `login.html`, `/ui/login.js`,
`/ui/style.css`, `/ui/icon.svg` and the two logos are read without a credential.

**Pages of other sites.** A request that may change the server (any method
but `GET`, `HEAD` and `OPTIONS`) and the `/api/ws` handshake are refused
`403` when they carry an `Origin` other than the request's own `Host`
(`api.origin`, [CONFIGURATION.md](CONFIGURATION.md)); a `GET` sent by a page
of another site (`Sec-Fetch-Site: cross-site` or `same-site`) never sets a
stream from its `src`. A program that sends no `Origin` is not concerned.
With `api.origin: "*"` every answer carries `Access-Control-Allow-Origin: *`
(with go2rtc's `Access-Control-Allow-Methods` and `-Headers`), so a page of
another origin reads the API with a credential of its own, and a CORS
preflight (`OPTIONS` with `Access-Control-Request-Method`) is answered `204`
without a credential (D54). A WHEP answer's `Location`, `Accept-Patch`
and `ETag` are exposed to such a page and `If-Match` is allowed, so that it
trickles and ends its session as MediaMTX's reader does (D55). With
`api.origin` a list of origins (`[http://nvr.lan:8123]`, as MediaMTX's
`apiAllowOrigins` and its wildcards, `*` staying within one name of the
host, D59), a page of a listed origin gets the same - its own
origin echoed in `Access-Control-Allow-Origin`, its preflight answered `204`,
its changes and its `/api/ws` let in - and a page of another origin nothing;
every answer then says `Vary: Origin`. `/api/config` is the exception: no
header, its preflight left to the route, so that no page of another origin
reads the file and its credentials (D56), whatever the list.

**Frames.** The web interface's pages are framed by this server's own pages
only (`Content-Security-Policy: ... frame-ancestors 'self'` and
`X-Frame-Options: SAMEORIGIN`) unless `api.frame_ancestors` lists other sites,
which `frame-ancestors` then names (`*`: any site); `X-Frame-Options` stays
for a browser that reads only it (D59).

## What every request shares

- **Errors** are `text/plain` with the reason (`stream not found`, `src is
  required`, `disabled by configuration: set api.allow_restart: true in the
  file to allow it`). A reason never carries a source's credential: every URL
  in it is redacted (`rtsp://***@camera/...`).
- **Bodies** are at most 64 KiB (`413`), the configuration file 1 MiB.
- **Deadlines**: 10 s for most requests, 60 s for those that wait for a
  source (`/api/webrtc`, `/api/preload`, the media routes' head), `408`
  past it. A request's head must arrive within 10 s of its first byte; a
  connection silent for 75 s is closed.
- **Connections**: `api.max_connections` (256) at once,
  `api.max_connections_per_ip` (128) from one address.
- **Query**: at most 64 parameters (`400`).
- **What changes the server** answers only as the file's `api.allow_*` keys
  allow, `403` naming the key otherwise. No route can turn one on.
- An unknown path is `404 not found`; a known path with another method `405`.

## Application

### `GET /api`

Health and facts. `200` `application/json`:

```json
{
  "version": "1.9.15+oxrtc.0.2.0",
  "oxrtc_version": "0.2.0",
  "host": "127.0.0.1:1984",
  "config_path": "/etc/oxrtc/oxrtc.yaml",
  "rtsp": {"listen": "127.0.0.1:8554"},
  "output_memory": {"budget": 268435456, "held": 0, "readers": 0, "skips": 0, "limit": 2147483648, "available": 1610612736, "source": "cgroup v2 memory.max"},
  "uptime_seconds": 3600,
  "allow": {"stream_changes": true, "config_read": false, "config_write": false, "restart": false, "exit": false, "reload": false, "hooks_test": false, "path_changes": false, "talk": true},
  "log": true,
  "web_ui": true,
  "session": false
}
```

`allow.talk` is `api.allow_talk` and an audio player (the routes of "`POST /api/ffmpeg`" below).

`version` is the go2rtc API this server answers with oxrtc's release as build
metadata, which Home Assistant's client checks (`api.reported_version: oxrtc`
makes it the release alone); **`oxrtc_version` is the release**: compare it,
not `version`. `host` is the request's own `Host`. `output_memory` (the budget
of `api.output_memory`, what it holds, its readers and the skips it made, and
the host's reading it is sized from: the process's `limit` and what it could
still take, `available`, in bytes, and their `source`: `cgroup v2 memory.max`,
`cgroup v1 memory.limit_in_bytes`, `/proc/meminfo` or `physical memory`;
`null` and `unknown` when the host could not be read),
`"rtmp": {"listen": ...}` is there only when `rtmp.listen` is set.
`uptime_seconds`, `allow`, `log`, `web_ui` and `session` (whether this request
was authenticated by the web interface's session cookie, D58) are oxrtc only.

### `GET /api/openapi.yaml`

This API in OpenAPI 3.1, its version filled in. `200` `application/yaml`.
go2rtc publishes its own on its web site; its server answers `404` here.

### `GET /api/schema.json`

The JSON Schema (draft-07) of the configuration file, generated from the key
registry: one property per key with its type, default, range and summary, the
go2rtc keys oxrtc does not serve present and `deprecated`, `additionalProperties:
false` in every section so that a typo is a red line in an editor. `200`
`application/json`, about 90 KB, the same bytes for every caller (under the
API's authentication like every route: the schema holds no secret, but the API is
never open by default). `oxrtc --schema` prints it and `docs/oxrtc.schema.json`
is the committed copy (`# yaml-language-server: $schema=...`).

### `GET /schema.json`

The same schema at go2rtc's path (its web interface fetches it from there).

### `GET /api/schemes`

The schemes a source may have here, sorted: `200`
`["ffmpeg", "http", "https", "rtsp", "rtsp+http", "rtsp+ws", "rtsps", "rtsps+http", "rtsps+ws", "rtspx", "stream"]`. Home Assistant
hands a camera over only when its source's scheme is listed.

### `GET /api/log`

The newest log lines (1 MiB), one JSON object a line (`application/jsonlines`):
`level`, `time` (Unix milliseconds), `module`, the event's fields and
`message`, every text redacted. go2rtc's `log.html` reads it. `501` when the
binary keeps no log in memory.

### `DELETE /api/log`

Forgets the lines kept in memory (the process's own output is untouched):
`200 OK`.

### `GET /api/stack`

What the server is doing and what is stuck (F21D4), as go2rtc's `/api/stack`
answers it for its goroutines, in plain text, `Cache-Control: no-store`, behind
the API's credential. In order: the tasks by kind (listeners, sources, sessions,
workers: the long-lived tasks the server names, `oxrtc_core::tasks`) and the
forty oldest with their label (a kind, a stream name and an index, never an
address), the runtime's numbers (workers, tasks alive, global queue), the
threads with their CPU seconds where the system says it (Linux), the panic
counter and where the last panic was (never its message), every stream with its
sources (scheme only, state, the age of the last frame, frames, failures, the
last error redacted), the FFmpeg processes with pid, role and age, the readers
by kind, and a last line `Total: N tasks, M threads`. A source stuck on a camera
that stopped sending shows as a last-frame age that only grows. At most 4,096
tasks are listed; a task past the cap is still counted. The same text is
`stack.txt` of `GET /api/v1/diagnostics`.

### `POST /api/restart`

**`api.allow_restart`** (`403` otherwise). The file is read and checked
first: one the server would not start from is `400` with the reason and the
server goes on. Then `200 OK`, and once the answer is written every listener
stops and starts again from the file, in the same process (on Windows too,
where go2rtc 1.9.15 answers `200` and does nothing). A restart that still
cannot start (a port taken meanwhile) comes back on the configuration that
ran. `501` where the binary takes no command.

### `POST /api/exit`

**`api.allow_exit`**. `?code=N`, 0 to 125 (`400 Code must be in the range
[0, 125]` otherwise). `200 OK`, then the server stops as on a signal and the
process ends with `N`.

### `POST /api/reload`

**`api.allow_reload`** (`403` otherwise; `501` where the binary wired no
reload task). The configuration is read again (every `-c` piece) and what
changed is applied per component, without stopping anything a change does not
touch ([CONFIGURATION.md](CONFIGURATION.md#reloading) says which keys apply
and which wait for a restart). `?check`: everything runs but nothing commits.
The candidate is read and validated first, as a start validates it: one that
cannot be parsed, that would leave the API unusable or that a start would
refuse changes nothing, and the report says so (`ok: false`, `failed` names
`load`). `200 application/json`, the report, awaited up to 30 s:

```json
{
  "at": 1764600000000,
  "trigger": "api",
  "check": false,
  "ok": true,
  "elapsed_ms": 4,
  "applied": ["streams.garden"],
  "pending_restart": ["api.listen"],
  "failed": [],
  "warnings": [],
  "sources": [{"path": "/etc/oxrtc/oxrtc.yaml", "changed": true}]
}
```

`trigger` is `"api"`, `"signal"` (SIGHUP on Unix) or `"watch"` (the file
changed, `app.watch`); the reload it starts is kept for `GET /api/reload` like
any other. `applied` and `pending_restart`
are key paths, never a value: `pending_restart` is every key the file says
differently from what the server started with and that nothing applies live.
`failed` names the component (`streams`, `log`, or `load`), its keys and a
redacted reason; a refused part is retried at the next reload regardless.
`ok` is `false` while `failed` is not empty, and the others still took
effect. One reload at a time (`409` for a second while one runs) and at most
one per `app.reload_min_interval_ms` (`429` with `Retry-After` otherwise).
go2rtc has no such route (its "restart" replaces the process, unsupported on
Windows); MediaMTX's hot reload recreates every path on almost any change.

### `GET /api/reload`

**`api.allow_reload`**. The most recent report above, or `null` before the
first reload ran; `?history` answers the kept ones (the last 16), oldest
first. Never starts a reload. `GET /api` carries the most recent one as
`reload` where the API lets a client reload.

### `POST /api/login`

The web interface's login (D58). Body `application/json`, at most 4 KiB:
`{"token": "<api.token>"}` or `{"username": "<api.username>", "password":
"<api.password>"}`, each at most 1024 bytes, compared in constant time.
`204` with the session cookie (`Set-Cookie`, above); `401` wrong
credential (`WWW-Authenticate: Bearer`, so that no browser prompts); `400`
another body; `413` larger; `415` not `application/json` (a credential is
never read from a URL or a form another site can post); `403` from a page of
another origin (`Sec-Fetch-Site` other than `same-origin`, or an `Origin` not
exactly the request's `Host`), whatever `api.origin` says; `429` with
`Retry-After` once one address (an IPv6 /64 as one) failed 5 times in a
minute, or every address 30 times in all, the right credential included
until the minute ends. A success forgets the address's failures. No
credential is needed (with `api.allow_unauthenticated` the answer is `204`
and no cookie). The log says each refusal (at most once a second) and each
login with the peer's address, never the credential or the session.

When the API's principals are an authorizer's users (`Auth::Users`, F20H3:
the engine of the `auth:` section's users), the same two bodies name a user:
`{"username", "password"}`, or a token (`user:password` too, as the
authorizer reads a bearer), and **any** principal may log in - a viewer of one
stream, a user with no permission at all - because the login only says who
the principal is. The session then holds that principal's grant, and every
request that carries the cookie is asked what the grant allows (a stream the
viewer has no `read` rule for is `403`, a listing shows only what it may
read). A wrong password, an unknown name, a user whose `ips` list leaves out
the peer and a user that needs no credential (`any`) are one `401` after the
contract's 250 ms pause, counted as a failure of the address (the `429` rule
above); an authorizer that cannot decide (its hashing gate is busy) is `503`
with `Retry-After` and no failure. The session ends at the grant's end (a
token's `exp`, a backend's `expireAt`) and as soon as the user is removed or
changed (`Authorizer::is_current`, read at the session's next use). A stream
or a socket already open is not ended by either.

Beyond the stream a request names, the grant is asked for what the request
does:

- a `src` that is a source (`/api/ws`, `/api/frame.jpeg`, `/api/stream.mp4`,
  go2rtc's `GetOrPatch`) needs `streams` on the name it is set under: `read`
  alone does not make the server open a URL;
- a `src` that links to this server's own RTSP listener needs `read` on the
  stream it links to;
- a permission limited to some `protocols` holds for each message of
  `/api/ws` (`webrtc`, `mse`, `hls`, `mjpeg`, `mp4`), answered
  `{"type": "error", "value": "<type>: not allowed"}` otherwise;
- a viewer's microphone line is taken only with `talk` on the stream, and
  `POST /api/streams?dst=<stream>` (play on its speaker) needs `talk`;
- a request that names no stream (a listing other than `GET /api/streams`,
  `DELETE /api/publish`, the RTSPtoWeb routes whose body names it) needs a
  permission on every stream: no `path`, or `*`, and no `except`.

### `GET /api/login`

Whether the request's cookie names an open session (taken as every route
takes it: from a page of this server) and which credentials a login takes:
`200` `{"session": false, "methods": ["token", "password"]}` (`methods`
empty with `api.allow_unauthenticated`), `Cache-Control: no-store`. For the
session of a user's login the answer adds `user`, `actions` (the actions the
user has a rule for: `read`, `streams`, `api`...) and `expires` (RFC 3339, or
`null`); `methods` then follows the users' credentials (`password` when a
user has one, `token` when one is reached by a token). No
credential is needed and none is read (a `token` in the query is ignored);
never `401`, so that the login page asks it without a refusal in the
browser's console. The login page goes straight on when `session` is true.

### `GET /api/auth/whoami`

Who the request's credential is and what it may do (F20H3), for a program as
for a page: `200` `{"user": "viewer", "actions": ["read"], "expires": null,
"session": false}`, `Cache-Control: no-store`. Any valid grant may ask (an
`Authorization` header, or the session cookie, which sets `session`); `401`
without one. With the API's own credential (`api.username`, `api.token`) the
user is `api` and every action is listed (the `api.allow_*` switches still cap
them); where the API is open it is `anonymous`.

### `POST /api/logout`

Ends the session the request's cookie names, if any, and removes the cookie
(`Max-Age=0`, under both names). `204`; `403` from a page of another origin,
as the login. No credential is needed.

## Configuration

### `GET /api/config`

The file as written, comments and credentials included: `200`
`application/yaml`. **`api.allow_config_read` or `api.allow_config_write`**
(`403` otherwise; go2rtc answers every caller). `410` when the server runs
without a file, `404` when it cannot be read.

`GET /api/config?effective` (oxrtc only, F22LD3, D165) answers the configuration that runs instead of the file: every `-c` source
merged, `${NAME}` replaced, the defaults of the keys nobody set filled in, and after each value `# source N: <file|inline|key>` or
`# default` (`200` `application/yaml`). `&format=json` gives `{"config": <tree>, "provenance": {"api.listen": "source 1: x.yaml"},
"sources": ["x.yaml"]}` (`format` is `yaml` or `json`, `400` otherwise). Same right as the file (`api.allow_config_read` or
`api.allow_config_write`), but a secret is `***` even for a reader who may read the file: a key the registry marks secret, a `paths:` secret or credential key (`readPass`, `srtReadPassphrase`...), a web hook header that names a credential, an `env:`
value, the user information of a stream URL, a value the process holds as a secret. It answers the configuration the server last
loaded (the start, or the last accepted reload: a key whose change needs a restart shows its new value from that reload on, and `GET /api/reload`'s `pending_restart` says which ones do not run yet), and works with no file (an inline-only run). `501` where the server was not given one.

### `POST /api/config`

**`api.allow_config_write`.** The body becomes the file, once oxrtc's own
parser takes it: `400` with the key at fault, or when the API would have no
credential; `403` when it changes `api.allow_*`, `api.allow_unauthenticated`,
`rtsp.local_auth` or anything under `ffmpeg:` (what the API may do and what
runs are edited by hand only); `409` when the file on disk does not parse;
`413` over 1 MiB. Written to a temporary file with the file's permissions,
synced, renamed over it. The running server is unchanged until
`POST /api/restart`. **`?check`** (oxrtc only): the same checks, nothing
written, `200 configuration is valid` - what the web interface's editor asks
before it saves.

### `PATCH /api/config`

**`api.allow_config_write`.** go2rtc's merge of a YAML map into the file
(maps merged key by key, anything else replaced), then the checks and the
write of `POST`. The file is written again from the merged tree: its
comments are lost, as go2rtc loses them. `400` when the body is not a map.

## Streams

### Names that a `paths:` pattern serves

A media route's `src` (`/api/frame.jpeg`, the MJPEG, progressive, segment, HLS,
WebRTC and WebSocket routes) may name no stream yet: when an entry of `paths:`
serves the name ([PATHS.md](PATHS.md)), the stream is made for this request,
listed by `GET /api/streams` while it is used and removed after. `503` past
`api.max_dynamic_streams` or past 20 new names a second from one address. A
page of another site makes none, and the routes that read or change a stream
(`GET`, `DELETE` `/api/streams?src=`, `/api/slate`) never make one.

### `GET /api/streams`

Every stream: `200 {"<name>": StreamInfo, ...}`; `?src=<name>` one stream
(`404 stream not found`). With `video`, `audio` or `microphone` in the
query (go2rtc's probe link, `&video=all&audio=all&microphone`) the stream is
first opened for those media and answered once its tracks are known (5 s at
most), `500 streams: <reason>` when no source gives them.

`StreamInfo` is go2rtc's, every source a `producer` (its redacted `url`
alone until it connects, then `format_name`, `protocol` and
`remote_addr` (a source that says them, as go2rtc's: `rtsp+tcp`,
`192.168.1.10:554`), `medias`, `receivers`, `bytes_recv`), every reader a `consumer` (`format_name`: `webrtc/whep`,
`mse/fmp4`, `mp4`, `mjpeg`, `hls/fmp4`, `hls/mpegts`, `rtsp`, `preload`,
`probe`, `native_audio`; `remote_addr`, `user_agent`). **oxrtc only**: each consumer's `queue`, `frames`, `bytes`
and `dropped`, and a `sources` list with **every** source, running or not,
its `state` (`idle`, `connecting`, `waking` - held while the stream's gate wakes what it reads, no failure counted -, `running`, `retrying`, `failed`, `publishing`), its
last `error` (redacted), `failures`, `last_frame_age_ms`, `frames`,
`bytes`, `rejected`, `demand`, and for a connected camera `transport` (`tcp`),
`rtp_packets`, `rtp_lost` (by sequence numbers), `rtcp_packets` (each packet of
a compound one) and `jitter_ms` (the RFC 3550 interarrival jitter of the media, to the microsecond, over TCP as over UDP; 0 until two packets have come), and, for a source read over UDP (F13C2), `rtp_reordered`, `rtp_duplicate`, `rtp_late` and `rtp_dropped` (packets put back in order, packets that came twice, packets that came after their gap was given up, datagrams dropped for not being the stream's), `transport_fallback` for a source read with `#transport=auto` that is not on UDP (F13C3, D144: `udp: the camera answered 461 to SETUP`, `udp: no packet in 750 ms`, `udp: failed before, tried again in 58 s`; absent otherwise), none of
which carries a credential; a source the
server runs for the stream (its Motion JPEG transcode, or the
`publisher:#ingest` source a client's publication added to the stream) is
marked `derived: true`. A `publisher:` source a client holds is `publishing`
and carries `publisher`: `protocol`, `remote_addr`, `user`, `age_ms`; as a
producer it is named by the protocol (`format_name`). go2rtc shows a source that
keeps failing as nothing at all.

**A slate (F24).** `StreamInfo` also has `available` (the stream has tracks to
read, a slate's included) and `online` (a source delivers its own media), the
two words of MediaMTX's paths. While a slate runs on a source, or the operator
set one (`POST /api/slate`), its entry in `sources` carries
`slate`: `active`, `cause` (`connecting`, `away`, `refused`, `failed`,
`forced`), `since` (RFC 3339: when the source went away or the maintenance slate
was set), `shape` (the codecs it carries, while it runs), its own `frames`, `bytes`
and `runs`, and `forced` (`text`, `until`) for a maintenance slate. The source's
own `frames` and `bytes` never count it, `state` stays what the source's is
(`retrying`, `connecting`...), and its `producers` entry lists no `medias`, so a
client that asks which cameras deliver (openIVR, Home Assistant's `go2rtc-client`
reads only the `url`) never reads a slate as one that does.

### `POST /api/slate`

**oxrtc only. `api.allow_stream_changes`.** `?src=<name>[&text=<text>][&for=<seconds>]`
shows a slate on the stream whatever its source does (cause `forced`), for the
maintenance of a camera: its readers keep their session and see the slate from
the next picture, `for` ends it by itself after 1 to 86400 whole seconds, and
the stream does not need an `always_available` entry (the default slate is made
for it while it is forced). `text` is at most 256 bytes with no control
character (a line break is allowed; placeholders as `always_available.text`),
default the stream's `always_available.text.forced`, else its name over
`MAINTENANCE`. `200 {"src", "text", "until"}`; `400` with the reason for a bad
`text` or `for` or a missing `src`; `403` while the permission is off or for a page
of another site; `404` for a name that is no stream; `501` for a build with no
slate maker. A slate needs a reader to run (as any slate does) and is listed
as set, `active: false`, until one comes. The same request again changes
nothing a reader sees; a new text is read by the next slate, so lift one and set
another to change what a running one says. Not saved in the file, and gone with
the stream or at a restart. A stream made from a `paths:` pattern is not removed
as unused while its maintenance slate is set. A reader that arrives while it is
set is never given the camera's cached pictures, and the slate is made of the
text even when the stream's own slate is a `file` or an `image`.

### `DELETE /api/slate`

**oxrtc only. `api.allow_stream_changes`.** `?src=<name>` lifts the maintenance
slate; `200` also when none was set, `404` for a name that is no stream. The
stream goes back to its source at the source's next keyframe, as from any slate
(its readers never see a broken picture, and no session ends), at once when the
source has not spoken.

### `PUT /api/streams`

**`api.allow_stream_changes`** (on by default). `?name=<name>&src=<source>[&src=...]`
creates or replaces a stream; the same sources again change nothing; `200`.
`400` with the reason for a source no driver takes ([SOURCES.md](SOURCES.md):
`exec:`, `echo:` and `expr:` are always refused). Without `name` the stream
is named after its first source, `src_<16 hex digits>`. Written into the file
only when `api.allow_config_write` allows it, the stream's entry edited in
place and every other line and comment kept; otherwise the change is the
running server's. **oxrtc only**: a `src` that is exactly the redacted form of
one of the stream's sources (as `GET /api/streams` shows it) stands for that
source, password included, and `from=<stream>` names the stream a rename
starts from: an editor sends back what it was shown and keeps the password it
never saw.

**A stream that exists keeps its readers when its sources change** (D67, as go2rtc
and MediaMTX): a WebRTC viewer, an RTSP, HLS, MSE or MP4 reader, a reader through
an alias goes on with the new sources from their next keyframe, on the same clock,
with no new session; a source named in both lists is not restarted. Only `DELETE`
ends them. `GET /api/streams` shows the new list at once.

### `PATCH /api/streams`

**`api.allow_stream_changes`.** go2rtc's update of one source:
`?name=<name>&src=<source>` creates the stream or replaces its sources by that
one; a `src` naming a stream of this server, or linking to one over this
server's RTSP port, makes `name` an alias of it. `400` without `name` or
`src`, or for a source no driver takes. Not written into the file, as go2rtc's. The
stream's readers stay (see `PUT`).

### `POST /api/streams`

go2rtc's route, `?src=&dst=`; `400` without `src` or `dst` (a push), and `404` when
neither names a stream. When `dst` names a stream, the source `src` is
**played on that stream's speaker** (F12C2; `api.allow_talk`, see "Playing a
sound on a camera" below); `200` with the destination's stream listing, as
go2rtc answers, and an empty or missing `src` (`src=`, or none: go2rtc's rule,
measured) stops what plays there. Otherwise
(**`api.allow_stream_changes`**) the stream `src` is **pushed** to the URL
`dst` until it is stopped or the stream is removed, started again whenever it
ends ([ARCHITECTURE.md](ARCHITECTURE.md)). `200` once the push is added, also
when it was already there (nothing is started twice); the destination is not
dialled before the answer, so `GET /api/publish` says how it goes. `400` with
the reason, redacted, for a destination nothing here pushes to, a destination
that is refused, or a push limit reached (`publish.max_per_stream`,
`publish.max_total`). A push added here is not written into the file.

**No protocol of this version takes a push yet**: every destination answers
`400` naming its scheme, until the RTMP pusher (F10) is in.

### `GET /api/publish`

**oxrtc only.** Every push, in the order they were added (go2rtc cannot list
them): `200 [{"id", "stream", "url", "protocol", "state", "error",
"remote_addr", "bytes", "uptime_seconds", "restarts", "configured"}]`. `url`
is the destination with its key hidden; `state` is `waiting` (declared in the
file, its stream not there), `connecting`, `sending` or `retrying`; `error`
is why the last run that failed did; `bytes` were written since the push was
added; `configured` marks one the file declares. A push being sent is also a
consumer of its stream in `GET /api/streams`, with `protocol` and `url`.

### `DELETE /api/publish`

**oxrtc only, `api.allow_stream_changes`.** `?id=<id>`, or `?src=<stream>&dst=<url>`
with the URL as it was given or as the listing shows it: stops that push,
`200`; it says goodbye to its destination and leaves the stream's consumers
within 2 s of the answer. `404 no such push`; `409` when several pushes of the stream are listed
as that URL (two keys of one service): name one by `id`; `400` without `id` or
both `src` and `dst`. One the file declares comes back at the next start.

### `DELETE /api/streams`

**`api.allow_stream_changes`.** `?src=<name>` removes the stream; its readers
end. `200`, `404` for a name that is no stream. Removed from the file under
`api.allow_config_write`.

### `GET /api/streams.dot`

The streams as a Graphviz graph (`text/vnd.graphviz`), go2rtc's shape: a node
per address, source, track and reader, edges labelled with what went through.
`?src=<name>`, repeated, for some streams. URLs redacted.

### `GET /api/preload`

The streams held open: `200 {"<name>": {...}}`.

### `PUT /api/preload`

Holds a stream's sources open with no viewer, as go2rtc's preload:
`?src=<name>[&video=...][&audio=...]`. Answered `200` **once the sources have
connected**; `500 streams: <reason>` when a wanted media cannot be produced (a
camera with no microphone). An unknown stream is `500 streams: stream not
found: <name>`, never `404` (openIVR reads a `404` as "this server has no
preload"). A second `PUT` of the same stream replaces the first once it holds.

### `DELETE /api/preload`

`?src=<name>` releases the hold: `200`, also for a stream held by nothing.

## WebRTC

### `POST /api/webrtc`

A viewer's offer for `?src=<name>`, in go2rtc's three forms, or a publisher's for
`?dst=<name>` (go2rtc's WHIP, below). `src` wins when both are given; an empty one is none.

- `Content-Type: application/sdp` (or none): WHEP (RFC 9725). `201`, the
  answer in the body, **`Location: /api/webrtc/<id>`** (the session) and
  `Accept-Patch: application/trickle-ice-sdpfrag`. Behind a reverse proxy
  that serves the API under a path and says so in `X-Forwarded-Prefix`
  (`/oxrtc`), the `Location` is under it, `/oxrtc/api/webrtc/<id>`
  (**oxrtc only**; [SECURITY.md](SECURITY.md)), and under `api.base_path`
  (go2rtc's key, D62) after it: `/oxrtc/rtc/api/webrtc/<id>`. A prefix that is not a plain
  absolute path (segments of `A-Z a-z 0-9 - . _ ~`, no `.` or `..`, 128 bytes
  at most), or two of them, is not used.
- `application/json` `{"type": "offer", "sdp": "..."}`: `200`
  `{"type": "answer", "sdp": "..."}` (Home Assistant).
- `application/x-www-form-urlencoded` with the offer base64 in `data`:
  `200`, the answer base64.

The answer is complete (no trickle needed): host candidates of every local
address and `webrtc.candidates`, ICE-TCP, and a reflexive or relayed one per
STUN or TURN server. The offer's codecs choose the source (a browser that
decodes the camera's H.265 gets it; one that does not gets the stream's H.264
source). `404 stream not found`; `400` for an offer that shares no codec with
the stream (go2rtc's words: `streams: codecs not matched: video:H265 => video:H264`);
`500 streams: <reason>` when no source opens; `503` past `webrtc.max_sessions`
or `webrtc.max_sessions_per_ip`.

#### `POST /api/webrtc?dst=<name>`: publish (WHIP)

go2rtc's WHIP address, the one OBS is given for it, `publish.html` and
`/<name>/publish` post to. The body is the publisher's SDP offer whatever its
`Content-Type` says (go2rtc reads it raw): `201`, `Content-Type:
application/sdp`, the answer, `Location: /api/webrtc/<id>` and `Accept-Patch`.
`{"type":"offer","sdp":...}` with `Content-Type: application/json` is answered
`200` in the same shape (**oxrtc only**). `<name>` is a declared stream.
Refusals, in plain text: `404 stream not found`, `400` the offer cannot be read,
`406` no usable track, `409` the stream has a publisher and overriding it is off,
`413` over 64 KiB, `408` the body late, `501 publishing is not enabled`, `503`
with `Retry-After` past `webrtc.max_publishers` or `max_publishers_per_ip`. The
permission is `Publish` on `<name>`, with the API's credential.

### `DELETE /api/webrtc`

go2rtc's way to end a session, a viewer's or a publisher's: `?id=<id>`, as
`DELETE /api/webrtc/{id}`; `400` without an `id`.

### `OPTIONS /api/webrtc`

`204` with `Allow: POST, DELETE, OPTIONS`, as go2rtc's `204`.

### `PATCH /api/webrtc/{id}`

**oxrtc only.** Trickled candidates for a session, `application/trickle-ice-sdpfrag`
(`415` otherwise): `204`. `404` for an unknown or ended session, `400` past 16
candidates a request or 64 a session.

A fragment whose `a=ice-ufrag` is not the one the session knows, with its
`a=ice-pwd`, is an **ICE restart** (RFC 9725, D256): `200`
`application/trickle-ice-sdpfrag` with the server's new `a=ice-ufrag`, `a=ice-pwd`
and candidates, and `ETag: "<new ufrag>"`; `If-Match` is not required and is not
read. `400` for new credentials without a password, shorter than RFC 8839's (4
and 22 characters), or past 64 restarts of one session. The media of the session
goes on. A publisher's and a viewer's session alike.

### `DELETE /api/webrtc/{id}`

**oxrtc only.** Ends the session: `200` once its viewer has left
`GET /api/streams`; `404` for an unknown or ended one.

### `PUT /api/webrtc/ice`

**oxrtc only.** Replaces the STUN and TURN servers of the running server for
the sessions made from then on, cutting none: the body is the shape of
`webrtc.ice_servers`, `[{"urls": [...], "username": "...", "credential": "..."}]`
(16 entries of 16 URLs, 1 KiB a field, at most). `200 {"turn": N, "stun": M}`,
the servers that were usable; `400` for another body (the answer never quotes
it); `501` when WebRTC is off. A TURN server whose credential changed is
allocated again beside the old allocation, which the sessions that use it keep.

### `GET /api/ws`

go2rtc's WebSocket API, `?src=<name>`: `101`, then JSON messages
`{"type": ..., "value": ...}`. A client sends `webrtc/offer` (go2rtc's
player) or `webrtc` (Home Assistant's library), `webrtc/candidate`, `mse`,
`mp4`, `hls` or `mjpeg`; the server answers in kind and sends the media of
`mse`, `mp4` and `mjpeg` as binary frames ([OUTPUTS.md](OUTPUTS.md)).
`403` before the upgrade for a page of another origin (`api.origin`), `503`
past 128 sockets or 64 from one address. **oxrtc only**: `start=next` starts
an `mse`, `mp4` or `mjpeg` at the next keyframe instead of the cached one.
A `src` that names no stream is, while `api.allow_stream_changes` holds and
the request is no other site's, a source: the stream `name` (or
`src_<hash>`) is set to read it (go2rtc's "get or patch").

**oxrtc only: the `talk` message** (F12B2, D208). An offer with a microphone
line (go2rtc's `video+audio+microphone`, the WebRTC Camera card's
`microphone`) is answered as `POST /api/webrtc` answers it ([COMPATIBILITY.md](COMPATIBILITY.md),
"A page's microphone"), and the server then writes, after the answer and its
candidates, `{"type": "talk", "value": {"state": ...}}` and one more at every
change of the line. `state` is `idle` (the line is answered, nothing heard,
no speaker held), `opening` (the first sound arrived, the speaker's line is
being opened), `active` (the sound reaches the speaker, `speaker` names its
format, `pcma/8000`), `ended` (the line closed: `reason` says taken over,
stopped, or the page hung up) or `unavailable` (the page cannot talk to this
stream, `reason` says why: no speaker, a speaker that takes nothing the page
sends, `api.allow_talk` or `webrtc.allow_microphone` off, `talk.max_per_ip`
reached). The texts are the server's own, redacted, at most 200 characters,
and nothing the page sent is echoed. An offer with no microphone line hears
none of this, and go2rtc's player and Home Assistant's card ignore the type.
`api.allow_talk: false` (read at every offer) refuses the line:
`unavailable`, `talking is switched off (api.allow_talk)`.

`GET /api/ws?dst=<stream>` is a **publisher's** socket (go2rtc's
`/api/ws?dst=`, the browser as a camera): its `webrtc/offer` or `webrtc`
message is an offer that sends, answered the same way and its candidates
exchanged the same way, and the session lives on after the socket closes. The role
comes from the query alone; `src` wins when both are given; `dst` names a
stream that exists (`webrtc/offer: stream not found` otherwise). A caller's
`ice_servers` are never used. A `dst` socket answers `mse`, `mp4`, `hls`
and `mjpeg` as a socket that names no stream. The offer is answered by the
WebRTC ingest: what the caller then sends is the stream's picture and sound (D252).

## MediaMTX's WebRTC layout

MediaMTX 1.21.3's addresses for WebRTC, on this server's own listener
(F11 WHIPR3, D224, `api.mediamtx_routes`, default `true`): a stream is named by
the **first path segment**, as a path is in MediaMTX, so a program written
for `http://host:8889/<name>/whep` or `/<name>/whip` (OBS, FFmpeg's `whip`
muxer, GStreamer's `whipclientsink`, a WHEP player) needs only another host and
port. They are the API's routes in every respect (credential, cross-site rule,
body limit, deadline, `webrtc.max_sessions`, the same backends and sessions as
[`POST /api/webrtc`](#post-apiwebrtc) and [`GET /api/ws`](#get-apiws)); only
the wording differs: MediaMTX answers these routes
`{"status":"error","error":"<reason>"}` (`Content-Type: application/json;
charset=utf-8`), and so do these. The credential is an `Authorization` header
(Basic, or the token as a Bearer, which is where OBS puts it) or the web
interface's session cookie for the pages; **a credential in the query
(`?user=&pass=`) is not read** (MediaMTX does not either), a URL being logged by proxies and browsers.
The name is letters, digits, `-`, `_` and `.`: one segment of 128 bytes at
most, or, for the offers, the session routes and the HLS address, several
joined by slashes, 256 bytes in all, none of them `.` or `..`, as MediaMTX
reads `/a/b/c/whep` (D244). A name that is the first segment of another route (`api`, `ui`,
`stream`, `streams`, `static`, `v3`, `metrics`, a page of the interface such as
`index.html`, `favicon.ico`) is never one of these, and a stream so named is
reached through `/api/webrtc` only, and so is a stream whose name has a
character this layout does not take (`streams:` allows `a b` and `ü`, D136). A
name with a slash (MediaMTX's `cam/sub`) has no page yet: `/<name>/`,
`/<name>/publish` and `/<name>` take one segment (ROADMAP). Nothing is
percent-decoded in a name with slashes. `api.mediamtx_routes: false` answers `404 not found`
for all of it.

### `POST /{name}/whip`

A publisher's offer (WHIP, RFC 9725 for the other direction): the body is the
SDP, `Content-Type: application/sdp` (parameters such as `; charset=utf-8`
allowed) or `400 invalid Content-Type`. It goes to the publisher backend as
`POST /api/webrtc?dst=` does. `201` with `Content-Type: application/sdp`, the
answer, `ETag: *`, `Accept-Patch: application/trickle-ice-sdpfrag` and
`Location: /<name>/whip/<id>` (under `X-Forwarded-Prefix` and
`api.base_path` as the other `Location` headers). Refusals: `400` the offer
cannot be parsed (the parser's reason), `404 stream not found`, `406` no usable
track, `409` the stream has a publisher and overriding it is off, `413`
the offer is over 64 KiB, `408` its body did not arrive within
`api.request_timeout_seconds` (`POST /api/webrtc` too), `501 publishing is not enabled`, `503` too many
publishers (`webrtc.max_publishers`, `webrtc.max_publishers_per_ip`; with
`Retry-After`). The permission is `Publish` on the name.

### `POST /{name}/whep`

A viewer's offer, answered as `POST /api/webrtc?src=<name>` does (the
SDP form only): `201`, `Location: /<name>/whep/<id>`. `400` for an offer that
shares no codec with the stream, `404 stream not found`, `500` when no source
opens, `503` past the session limits (with `Retry-After`). The permission is
`Read` on the name.

### `OPTIONS /{name}/whip`

`204` with `Accept-Post: application/sdp` and `Allow: OPTIONS, POST`, the
credential checked first, then the stream (`404`). The CORS headers are the
API's (`api.origin`), not MediaMTX's open ones: a page of an origin the
operator did not list gets none. Any method but `OPTIONS` and `POST` is
`405 method not allowed` with `Allow`.

### `OPTIONS /{name}/whep`

As `OPTIONS /{name}/whip`.

### `PATCH /{name}/whip/{id}`

Trickled candidates for the publisher session `<id>`
(`application/trickle-ice-sdpfrag`, `415` otherwise): `204`, or `200` with a
fragment for an ICE restart (as `PATCH /api/webrtc/{id}`). An id that is not
the 32 hexadecimal digits of this server's is `400 invalid secret`, one that
names no session `404 session not found`.

### `DELETE /{name}/whip/{id}`

Ends the publisher session: `200`; the errors of the `PATCH`.

### `PATCH /{name}/whep/{id}`

As `PATCH /{name}/whip/{id}`, for a viewer's session (the one
`POST /api/webrtc` made is reached here too).

### `DELETE /{name}/whep/{id}`

As `DELETE /{name}/whip/{id}`, for a viewer's session.

### `GET /{name}/index.m3u8`

MediaMTX's HLS address, for a name of one segment or several: `307` to
`/api/stream.m3u8?src=<name>` (under the proxy's prefix), this server's own
HLS session, with `Cache-Control: no-store`. A query that names no media asks
for fragmented MP4 with AAC and Opus (`video&audio=aac,opus`, what MediaMTX's
HLS carries); one with `mp4`, `video` or `audio` is kept as written; a `src`
in it is dropped. `HEAD` as `GET`. `404 stream not found` for a name no stream
has. The permission is `Read` on the name by HLS, checked here and again on
the address it leads to.

### `GET /{name}/publish`

The page that turns the browser into a camera for the stream `<name>`
(`publish.html` with `dst=<name>`): `200 text/html`, `no-cache`, an `ETag`,
the web interface's policy with `base-uri 'self'` for the one `<base
href="../">` the copy carries (the root of the interface, so that its relative
addresses are the root's: the copy also follows a reverse proxy's prefix), and
the camera and microphone permission of the capture pages. `HEAD` is the same
without the body. `404 stream not found` for a name no stream has (a stream
that does not exist cannot be published to: `publish.create` is WHIPR1's),
`404 not found` with `api.web_ui: false`. A browser with no credential is sent
to the root's `login.html` with `next=<name>/publish`.

### `GET /{name}/`

The player page for `<name>` (`stream.html` with `src=<name>`), as above.

### `GET /{name}`

`302` to `/<name>/` with the query kept (MediaMTX's answer), under the proxy's
prefix when there is one; `404 stream not found` for a name no stream has.

## RTSPtoWeb routes

RTSPtoWeb's own API on this server's listener (HASSHM1, D125), for the programs
written against it: the client library of Home Assistant's older
`rtsp_to_webrtc` integration (`rtsp-to-webrtc` 0.6.1) and anything that makes a
stream, then offers it a WebRTC session, the way that server is used. They
sit **outside** `/api` (RTSPtoWeb's own spelling, and go2rtc's), behind the
same authentication, the same cross-site rule, the same body (64 KiB) and time
limits as the routes above, and under `api.base_path` when one is set.
`api.rtsp_to_web: false` removes them (`404`).

Every answer but the offer's is `{"status": 1, "payload": ...}` when it
worked and `{"status": 0, "payload": "<reason>"}` when it did not, the reason
redacted. **The shim owns the streams it makes** (`api.rtsp_to_web_max`, 16 by
default, at once): `list`, `info`, `edit`, `delete` and `reload` act on those
only, and an id that names a stream the shim did not make is refused `409`
instead of replaced (go2rtc replaces it). The id is 1 to 64 characters of
letters, digits and `- _ . :` and names the stream (a `:` written `.`: a stream
name has none); the body's `name` is a label. A stream the shim made is removed
`api.rtsp_to_web_idle_s` (120 s by default) after its last viewer, and is not
written to the configuration file. A source goes through the same checks as
`PUT /api/streams` (a served scheme, `api.max_streams`), and every route that
changes the server answers only while `api.allow_stream_changes` holds (`403`).
`delete` and `reload` are `GET`s in RTSPtoWeb: a `GET` that a page of another
site sent (its fetch metadata) is refused `403` too.

### `GET /static`

The heartbeat of the RTSPtoWebRTC protocol: `{"status": 1, "payload": {}}`, go2rtc's answer.

### `GET /streams`

The streams the shim made, by id: `{"status": 1, "payload": {"<id>": {"name": "...", "channels": {"0": {"name": "ch1", "url": "rtsp://***@..."}}}}}`
(go2rtc's is always empty). The URL is redacted.

### `POST /stream/{id}/add`

Body `{"name": "...", "channels": {"0": {"name": "ch1", "url": "<source>"}}}`
(channel `0` only: one source a stream; the fields RTSPtoWeb has beyond these
are read and left). `200 {"status": 1, "payload": "success"}`. The same source
again changes nothing; another one is `409` (edit it). `400` for an id,
body or source this server refuses (the reason says which), `403` without
`api.allow_stream_changes`, `409` for an id that names a stream of the
operator's, `429` past `api.rtsp_to_web_max` or `api.max_streams`.

### `POST /stream/{id}/edit`

The same body: the stream's source changes in place, its viewers stay. `404`
without such a stream, `409` for one that is not the shim's.

### `GET /stream/{id}/delete`

Removes the stream; its viewers end. `404` or `409` as `edit`. `POST` and `DELETE` do the same (RTSPtoWeb's current server accepts them as well; a `GET` that a page of another site sent is refused `403`).

### `POST /stream/{id}/delete`

As the `GET`.

### `DELETE /stream/{id}/delete`

As the `GET`.

### `GET /stream/{id}/reload`

Starts the stream's sources again (a camera that rebooted).

### `GET /stream/{id}/info`

One stream, as `/streams` lists it.

### `POST /stream/{id}/channel/{channel}/add`

Body `{"name": "...", "url": "<source>"}`: channel `0` is the stream's own add
(a stream has one channel). Another channel number is `404`.

### `POST /stream/{id}/channel/{channel}/edit`

The channel's source changes, as `edit`.

### `GET /stream/{id}/channel/{channel}/delete`

Refused `400` for a stream of the shim's: a stream is its one channel, and a
stream without it is a stream deleted (`/stream/{id}/delete`).

### `POST /stream/{id}/channel/{channel}/delete`

As the `GET`.

### `DELETE /stream/{id}/channel/{channel}/delete`

As the `GET`.

### `GET /stream/{id}/channel/{channel}/reload`

As `/stream/{id}/reload`.

### `GET /stream/{id}/channel/{channel}/info`

The channel: `{"name": "ch1", "url": "rtsp://***@..."}`.

### `GET /stream/{id}/channel/{channel}/codec`

The codecs of the stream's tracks as they are now, `[{"Type": "H264", "kind": "video"}, ...]`;
a stream nobody reads has none yet (nothing is opened for the question).

### `POST /stream/{id}/channel/{channel}/webrtc`

The offer in the form field `data` (base64 of the SDP), the answer **base64 as
plain text** (`200`, `text/plain`, the session's resource in `Location` as
`POST /api/webrtc` names it, oxrtc only). It is answered by the same WebRTC
egress as `POST /api/webrtc` (the offer's codecs choose the source, the H.265
transcode, the session limits), for any stream of this server by id, the
operator's included, behind the API's credential (RTSPtoWeb serves it to
anyone; `?token=` and `?uuid=` are ignored). `404` for no such stream,
`400` for a form with no `data` or one that is not base64 (`{"status": 0, ...}`),
`500 streams: <reason>` when no source opens, `503` past the session limits,
`501` when WebRTC is off.

### `POST /streams/multi/control/add`

RTSPtoWeb's batch route (HASSHM2): body `{"streams": {"<id>": <the body of /stream/{id}/add>, ...}}`, at
most 256 streams. Each is made as `/stream/{id}/add` makes it (the same checks, the same registry and
caps), and the answer is `200 {"status": 1, "payload": {"<id>": {"status": 1, "payload": "success"}}}`
with each stream's own status and reason, **`"status": 0` overall when any failed**: read each
result even on `200`. `400` for a body that is not a non-empty `streams` object, `403` without
`api.allow_stream_changes`.

### `POST /streams/multi/control/delete`

Body: an array of ids (`["a", "b"]`, or `{"streams": [...]}`), at most 256. Each is removed as
`/stream/{id}/delete` does, with the same per-stream answer as the batch add.

### `GET /stream/{id}/channel/{channel}/hlsll/live/index.m3u8`

The same `307` as `hls/live/index.m3u8` below: one session kind serves both names.

### `GET /stream/{id}/channel/{channel}/hls/live/index.m3u8`

RTSPtoWeb's playback addresses, `hls` and `hlsll` (HASSHM2): `307` to `/api/stream.m3u8?src=<stream>`, this
server's own HLS session (its playlist's addresses are relative, so a player that follows the
redirect resolves them against it; the playlist carries the Low-Latency parts to a client that
asks for them, so both names go to the one session kind). `404` for no such stream. The same
credential is needed as for every route. RTSPtoWeb's MSE WebSocket address (`.../channel/0/mse`)
is **not served**: its first message is a byte `9` and the codec list, then the init segment and
the fragments (a protocol of its own, where `/api/ws` takes JSON commands); use `/api/ws` with
`{"type": "mse"}`.

## The older RTSPtoWebRTC server's routes

The server Home Assistant's `rtsp_to_webrtc` integration spoke before RTSPtoWeb (HASSHM2, D185),
`deepch/RTSPtoWebRTC`. They answer on the same listener, behind the same credential, cross-site
rule, limits and `api.rtsp_to_web`, and fail as `{"error": "<reason>"}` (the one field its
client library reads) with a status. Home Assistant's library, given a server that answers both
protocols, picks RTSPtoWeb's; go2rtc 1.9.15 answers `POST /stream` with a `307` to `/stream/` and `404 stream not found` on the two
others, and `404` on the batch routes (measured, 2026-12-22).

### `POST /stream`

Form fields `url` (the camera's address, at most 2048 bytes, no control character) and `sdp64`
(the offer, base64); other fields are read as nothing. The answer is `200 {"sdp64": "<base64
answer>"}` (the session's resource in `Location`, oxrtc only). The stream it plays is, in this order:

1. a stream of this server that already reads exactly that address (one connection to a camera
   that rations them; no permission needed, as any stream may be watched by its id);
2. else a **stream made for the request**, named `rtspw_` and 16 hex digits of the address (the
   same address is the same stream, for every viewer), counted in the shim's registry
   (`api.rtsp_to_web_max`), made only while `api.allow_stream_changes` holds and the address is a
   served scheme, removed `api.rtsp_to_web_idle_s` after its last viewer, never written to the
   configuration file.

`400` for a form without `url` or `sdp64`, a bad address or scheme, `403` without
`api.allow_stream_changes`, `503` past the registry's cap (`too many shim streams`) or the session
limits, `500 streams: <reason>` when no source opens, `501` when WebRTC is off.

### `POST /stream/receiver/{id}`

For a stream that exists (any stream of the hub): form field `data` (the offer, base64; `suuid` is
read as nothing), the answer base64 as plain text, as `/stream/{id}/channel/0/webrtc`. `404` for no
such stream. The ids `receiver` and `codec` are not stream ids of the RTSPtoWeb routes (a stream
named like them could not be reached on these paths).

### `GET /stream/codec/{id}`

The codecs of the stream's tracks as they are now, a bare JSON array
`[{"Type": "H264", "kind": "video"}, ...]` (empty for a stream nobody reads yet; nothing is
opened for the question). `404 {"error": ...}` for no such stream.

## Media

Each media route answers `404 stream not found` for an unknown `src` and
`400 src is required` without one, starts its stream's sources if they are
not running, and is listed as a consumer while it reads. `queue=live` (the
default) or `queue=recorder` (oxrtc only) chooses the reader's queue budget.

### `GET /api/frame.jpeg`

A still picture, `image/jpeg`: the stream's latest keyframe, at once from
its cached group of pictures while the source runs (so as old as the camera's
keyframe interval at most; go2rtc waits for the next keyframe). `width` (`w`) and `height` (`h`), 1 to 7680, a
side alone keeping the shape; `rotate` `90`, `180`, `270` or `-90`;
`cache=<duration>` (`10s`, `500ms`) serves a picture that young, per stream
and shape. A stream whose source is Motion JPEG gives the camera's own
picture when no change is asked; any other is encoded by FFmpeg. A `src` that
is a source sets a stream as `/api/ws` does. **oxrtc only**: `start=next`
waits for the first keyframe after the request and answers that picture, as
go2rtc takes every still (up to one group of pictures of waiting, then a
picture as new as the camera's); it is never served from `cache` but keeps
what it made for a later one, waits 30 s at most for its keyframe and is
counted with the MP4 responses meanwhile (`503` past them); `start=cache`
or none is the default; another value is the default too, named in the log.
`501` when stills are off; `500` with the reason when no picture can be
made. A source that is still starting has no keyframe yet: it is waited for
30 s at most (an `ffmpeg:` transcode probing a slow camera takes more than
10 s), and the picture then has 10 s to be encoded; `408` past 40 s. A
source that fails ends the wait at once.

### `GET /api/frame.mp4`

One keyframe as a fragmented MP4 with its `Content-Length` (Safari wants
it): `200 video/mp4; codecs="..."`. `filename=F` adds
`Content-Disposition: attachment`. **oxrtc only**: `start=next` takes a
picture after the request rather than the cached keyframe. `500 no keyframe
within 30s`; `503` past 64 MP4, MJPEG and AAC responses or 16 from one address.

### `GET /api/stream.mp4`

A progressive fragmented MP4 over a chunked body, for a `<video src>`, VLC,
FFmpeg or a recorder: `200 video/mp4; codecs="..."`, from the cached
keyframe (a picture at once). Codecs as go2rtc chooses them: none of the
below, H.264 or H.265 and AAC; `mp4=flac` adds G.711 and L16 written as FLAC;
`mp4=all` adds Opus; `video=...`, `audio=...` filter. `duration=S` ends the
file after `S` seconds of media; `filename=F` makes it a download;
`start=next` (oxrtc only) starts at the next keyframe. A `src` that is a
source sets a stream as `/api/ws` does. `500` when no source opens or no
codec matches; `503` past the response bounds.

`rotate=90|180|270` turns the picture and `scale=<x>:<y>` sets its pixel
aspect ratio, both written in the init segment as go2rtc writes them (the
media is untouched; Safari ignores the turn, Firefox the ratio; a value that
is none of those is set aside and logged). A Safari `User-Agent` (`Safari/`
and no `Chrome/`) with no `duration` is answered `301` to
`stream.m3u8?<the query>` (and `&mp4` when it has none), as go2rtc does.

### `GET /api/stream.aac`

The stream's AAC as one endless ADTS file over a chunked body, for an
`<audio src>` (Chrome, Edge and Safari play ADTS), VLC, ffplay or FFmpeg:
`200 audio/aac`, each access unit behind its 7-byte header as the AAC
track's config says it (MPEG-4, AAC-LC or HE-AAC's core, no CRC), nothing
decoded or encoded. As go2rtc's, which reads no filter: `audio=` and `video=`
are ignored. `duration=S` ends the response after `S` seconds of media;
`filename=F` makes it a download; `queue=` as for any reader; `start=`
(oxrtc only) is read and changes nothing, a sound having no keyframe to wait
for. A stream with no AAC track is `404`, its reason saying what it carries
(`the stream has no AAC track (it carries h264, pcma)`; go2rtc answers
`500 codecs not matched`): G.711 and Opus are not turned into AAC (D76), put
`#audio=aac` on an `ffmpeg:` source to have a stream that is. `500` for an
AAC config ADTS cannot name (an explicit sampling rate, a program config
element); `503` past the response bounds, which `stream.mp4` shares.

### `GET /api/stream.ts`

The stream as one endless MPEG-TS over a chunked body (`200 video/mp2t`,
`Cache-Control: no-store`), for ffplay, VLC, FFmpeg, a set-top box or
`mpegts.js` in a browser. Nothing is decoded or encoded: each frame is one
PES of the stream's own H.264, H.265, AAC or Opus. The body is the PAT and
the PMT, then the cached group of pictures from its keyframe (a first picture
at once, `start=next` waits for the next keyframe), then the live frames; the
two tables come again before every keyframe and at least every 100 ms of
media, and every picture carries the program clock reference, so a reader
that joins at any byte finds the tables within 100 ms and decodes from the
next keyframe (go2rtc writes the tables once and no clock reference: a
reader that joins late has no tables to find, D183). `video=` and `audio=` filter
as go2rtc's do among H.264, H.265, AAC and Opus (`video=h264` on a camera
whose H.265 a browser cannot read gives its H.264 transcode, as for
`stream.mp4`; G.711 and Motion JPEG are not carried by MPEG-TS and are left
out); with neither, H.264 or H.265 and AAC. `duration=S` ends the response
after `S` seconds of media, `filename=F` makes it a download, `queue=` and
`start=` as for any reader. A reader slower than the stream loses frames in
its queue and resumes at the next keyframe (`dropped` in the listing, one log
line per 10 s). `500 codecs not matched` when the stream has no track the
writer takes (go2rtc's words); `503` past the response bounds, which
`stream.mp4` and `stream.aac` share.

### `POST /api/stream.ts`

go2rtc's HTTP ingest (F14 TSOUT3, D218): a sender writes an MPEG-TS in the
body of the request and the stream `dst` is fed by it until the body ends,
for `ffmpeg -re -i file -c copy -f mpegts "http://host:1984/api/stream.ts?dst=camera1"`
(FFmpeg's HTTP muxer posts chunked; a body with a `Content-Length` is read the
same way). The stream must exist (`stream not found`, `404`, as go2rtc's: a
`streams:` entry with no source, `camera1:`, is the one made for it); the
request is read at the pace the sender writes it, with no total size, so a
live feed is one request. On a stream that has a source of its own the push is
one more source after it, as go2rtc's: readers get the camera's picture while
the camera answers, and the pushed one when it does not. To have the push and
nothing else, declare the stream with no source. Whatever FFmpeg or a script writes, the stream's
readers see tracks and frames as from a camera: H.264 and H.265 with AAC,
Opus or G.711, read by the transport-stream reader of the `udp://` source
(D168), and WebRTC, RTSP, HLS, `stream.mp4` and the recorders read them as
any stream's. The response ends when the body does (`200` empty); the push
stopping leaves the stream as it was, and the next push feeds it again.

oxrtc adds what go2rtc leaves open. **`api.allow_ingest: true` is needed**
(`403`, naming the key, without it: go2rtc lets whoever holds the API
credential push); the request needs the API's credential and, with scoped
credentials, a grant that may publish to `dst`. One publisher feeds a stream:
a second push replaces the first (MediaMTX's `overridePublisher`; go2rtc adds
a producer to the stream), whose request ends with `409`. At most
`api.max_ingests` (8) are open, `api.max_ingests_per_ip` (2) from one address
(`503` past them); a sender is held to `api.ingest_max_mbit` (100 Mbit/s) by
the connection's own flow control, not cut; one that writes nothing for 15 s
(a stalled link, a half-open connection) ends with `408`, and one that sends
no media for 15 s too. A body that is not media this build reads is `400`
(FLV and the like, which the build recognises and does not read as a source,
`415`), told from the first 64 KiB. The push is listed on the stream
(`publisher.protocol` is `http`, with the sender's address). MediaMTX has no HTTP ingest.

### `POST /api/stream`

The same for any format this build reads, told from the first bytes (go2rtc's
`magic.Open`): MPEG-TS (188-, 192- and 204-byte packets), H.264 and H.265
as Annex B, ADTS AAC, WAV, Motion JPEG (`-f mjpeg`) and multipart JPEG
(`-f mpjpeg`, no HTTP head of its own). FLV, YUV4MPEG2 and the rest
are told and refused `415`: no reader of them is built yet (go2rtc reads FLV
and YUV4MPEG2 pushes). As in: `ffmpeg -re -i file -c copy -f h264 "http://host:1984/api/stream?dst=camera1"`
or `-f adts`. The answers, the bounds and `api.allow_ingest` are
`POST /api/stream.ts`'s; `stream.ts` forces MPEG-TS (a body that is not is `400`),
`stream` tells it.

### `GET /api/stream.y4m`

The stream's picture as raw video, YUV4MPEG2 (`video/x-yuv4mpeg`), chunked,
for `ffplay -f yuv4mpegpipe`, OpenCV or a vision pipeline. One FFmpeg decodes
it for each reader (go2rtc serves it only from a source that is raw already,
`ffmpeg:camera#video=raw/gray8`, and answers an empty `200` for any other
stream): 64 at once (fewer where `ffmpeg.max_processes` is lower), 16 an
address, `503` past them, so that one analyser reads every camera and decoded
video still cannot take the machine. A YUV4MPEG2 file has no timestamps, so it is made
constant rate and small by default: 4:2:0, at most 1920x1080
(`api.y4m_max_pixels`), 15 pictures a second (`api.y4m_max_fps`).

| Query | Meaning |
|---|---|
| `src` | the stream |
| `width`, `height`, `rotate` | the picture's size and turn, as `frame.jpeg`'s; both sides together over `api.y4m_max_pixels` are a `400`, one side alone is scaled down to the bound |
| `format` | `gray8` (one byte a pixel, `Cmono`), `yuv420p` (the default), `yuv422p` or `yuv444p`: go2rtc's `raw/` templates (oxrtc only; another value is a `400` that lists them) |
| `fps` | pictures a second of the file, 1 to `api.y4m_max_fps`, constant (oxrtc only; the header says it: `F15:1`; more is a `400` that names the key) |
| `start` | `cache` (the default) or `next`, as `frame.mp4`'s (oxrtc only) |

`500` when the stream has no picture or FFmpeg cannot read it. The file's
header and every `FRAME` are checked as they pass: a file that is not
YUV4MPEG2, a picture over the bound or a frame that is not the header's size
ends the response instead of reaching the client (D225).

### `GET /api/stream.mjpeg`

Motion JPEG for an `<img src>`: `multipart/x-mixed-replace; boundary=frame`,
one JPEG a part. The camera's own pictures when a source is Motion JPEG,
else the stream's one shared FFmpeg encode (go2rtc answers such a stream an
empty body). `500` when no picture can be made; `503` past the response
bounds.

### `GET /api/stream.m3u8`

HLS: go2rtc's master playlist (`application/vnd.apple.mpegurl`) of the session
every reader of the same query plays (D81: one window a stream and variant, as
MediaMTX's one muxer, where go2rtc opens a session a request), its media playlist at `hls/playlist.m3u8?id=<session>`. MPEG-TS (H.264 or
H.265, AAC) by default; fMP4 when the query names codecs as `stream.mp4`
reads them (`mp4`, `mp4=flac`, `video`, `audio`). Segments cut at
keyframes, Low-Latency HLS parts of 100 ms in both containers. `503` past
`hls.max_sessions` or `hls.max_sessions_per_ip`.

### `GET /api/stream.mpd`

**oxrtc only** (neither go2rtc nor MediaMTX serves DASH). A dynamic
MPEG-DASH manifest (`application/dash+xml`) over the same session's fMP4
segments, the picture and the sound in an adaptation set each; its manifest
is reloaded at `hls/manifest.mpd?id=<session>`.

## Recordings

MediaMTX 1.21.3's playback server, byte for byte (its words, its statuses):
`list` and `get` of a stream's recordings. go2rtc 1.9.15 records nothing.
Served here under `api.listen`, and again on `playback.listen` with no
prefix (`CONFIGURATION.md`) for MediaMTX's own clients: both answer from the
same catalog, which has nothing until a store is wired (every request
answers MediaMTX's own `no recording segments found`). `path` (MediaMTX's
key) or `src` (oxrtc's own) names the stream; a name past the hub's or the
store's alphabet is `400 invalid path name: ...`, one with no recordings kept
and no live stream of that name `400 path '<name>' is not configured`.

### `GET /api/recordings`

The streams that have recordings, name order, a page of them: MediaMTX's
`/v3/recordings/list` (`{"itemCount", "pageCount", "items": [{"name",
"segments": [{"start", "duration"}]}]}`, `page` from 0, `itemsPerPage` 100 by
default, its words for a bad number) with oxrtc's fields in each item:
`recording` (a file of it is being written now), `bytes`, `first` (the start
of its oldest file), `last` (the end of its newest, `null` for a stream with
no file) and `segmentCount`. A file with no duration (MPEG-TS, or a header
that cannot be read) has `"duration": null`, as MediaMTX's. **oxrtc only**:
`itemsPerPage` is at most 1000 (refused over it, as `GET /api/paths`), and
the files shown by one answer are bounded together by `playback.max_entries`:
past it a stream shows its newest files and `segmentCount` says how many it
has (MediaMTX writes every file of every stream of the page).

### `GET /api/recordings/segments`

The files of one stream, oldest first: MediaMTX's `/v3/recordings/get/{name}`
(`{"name", "segments": [{"start", "duration"}]}`) and `segmentCount`. `path`
or `src` names the stream; one that is neither live nor kept is `400 path
'<name>' is not configured`, one with nothing recorded `200` with an empty
list (MediaMTX's). **oxrtc only**: `limit`/`offset` page a long list
(`playback.max_entries` at most a page, the rest at `Link: <...>;
rel="next"`).

### `GET /api/recordings/list`

The spans of a stream's recordings, oldest first: `200` with a JSON array of
`{"start", "duration", "url"}` (MediaMTX's shape, `url` an absolute `get`
with `duration`, `path` and `start`); `start`/`end` (RFC 3339) bound the
range; `404 no recording segments found` for an empty one. **oxrtc only**:
`limit`/`offset` page a long list (`playback.max_entries` at most a page,
the rest at `Link: <...>; rel="next"`, which MediaMTX does not send: it
answers the list whole).

### `GET /api/recordings/get`

The media of a range as fMP4 (`format=fmp4`, the default) or MP4
(`format=mp4`, read but not yet muxed differently: F19P3/P4 seek and mux the
store; this step always answers `404 no recording segments found` over the
stub catalog), chunked, `Accept-Ranges: none` as MediaMTX sends it;
`start` (required), `duration` (seconds, or a Go duration such as `1h30m`;
longer than `playback.max_duration_seconds` is cut to it; a negative or
`NaN` one is `404 no recording segments found`, MediaMTX's own answer to an
empty range); `filename=F` adds `Content-Disposition: attachment`. `503`
past `playback.max_responses` or `playback.max_responses_per_ip`.

### `GET /list`

`GET /api/recordings/list` as MediaMTX's own clients spell it: the same
handler, answered on `playback.listen` (and `playback.tls_listen`) with no
prefix, its `url`s addressing that listener, `Host` and `X-Forwarded-Proto`
(from `playback.trusted_proxies` only) as MediaMTX reads them.

### `GET /get`

`GET /api/recordings/get` on the playback listener, as `GET /list` above.

## HLS and DASH sessions

A session's routes take its `id` (128 random bits, handed out by
`stream.m3u8`, `stream.mpd` or the `hls` message) in place of the credential,
so that a player given the playlist needs nothing else. An unknown or ended id
is `404`. A session no request touches for `hls.idle_seconds` ends. A request
that waits (a blocking reload, a part not complete yet) holds one of
`hls.max_waiting` slots, `503` past them, and waits `hls.max_wait_seconds`
at most. Answers carry `Access-Control-Allow-Origin: *` (a player on another
page).

### `GET /api/hls/playlist.m3u8`

The media playlist. `_HLS_msn=N[&_HLS_part=P]`: a blocking reload, answered
once that segment or part exists (`400` more than two segments ahead).

### `GET /api/hls/init.mp4`

The fMP4 init segment (`i=` the one an `EXT-X-MAP` names). With
`track=video` or `track=audio`, DASH's per-track init.

### `GET /api/hls/segment.m4s`

An fMP4 segment, `n=<sequence>` (HLS) or `t=<start>` (DASH's `$Time$`),
`track=` as above. With `p=<part>` beside `n=`, that segment's Low-Latency
part: the name the media playlists give a part and its preload hint (D53), a
part about to be complete waited for; `400` without `n=`.

### `GET /api/hls/segment.ts`

An MPEG-TS segment, `n=<sequence>`; with `p=<part>`, its part.

### `GET /api/hls/part.m4s`

A Low-Latency fMP4 part, `n=<segment>&p=<part>`, the same bytes as
`segment.m4s?n=&p=`. The playlists named parts so before D53; the name stays
for links written then. The WebRTC Camera card's Home Assistant proxy forwards
`playlist.m3u8`, `init.mp4`, `segment.m4s` and `segment.ts` alone, so a part
of this name is a `404` through it.

### `GET /api/hls/part.ts`

The same in MPEG-TS.

### `GET /api/hls/manifest.mpd`

A DASH session's manifest again; a reader at the live edge gets it once the
next segment exists.

## Native control API v1

oxrtc's own routes under `/api/v1` (F21C1, D99), beside go2rtc's: the same
credential, cross-site guard and 10 s deadline as the rest of the API. JSON in
`snake_case`, `Cache-Control: no-store`. A failure is MediaMTX's own shape,
`{"status":"error","error":"..."}` (`400` bad parameter, `403` key off, `404`
unknown, `501` not served yet), the message redacted as every other. A list
carries `page_count`, `item_count` and `items`; `?page=` (from 0, default 0)
and `?per_page=` (default 100, **1 to 1,000**: where MediaMTX takes up to
2^31-1, a larger value is refused with `400 per_page is invalid`, never cut,
and a refusal names the parameter, never the value). A page past the end is an
empty `items`, not an error, and an empty list has `page_count` 0, as
MediaMTX's. Streams are listed by name.

### `GET /api/v1/info`

`oxrtc_version`, `go2rtc_api_version`, `started` (RFC 3339), `uptime_seconds`,
`build_target` (`<arch>-<os>`) and `features`: `webrtc`, `snapshots`,
`playback`, `web_ui`, `log`, each whether the binary wired it in (a client asks
before it calls a route that answers `501` without it).

### `GET /api/v1/streams`

Every stream as `GET /api/v1/streams/{name}` shows it, a page at a time.

### `GET /api/v1/streams/{name}`

`name`; `available` (the stream has tracks to read, a slate's included) and
`online` (a source delivers its own media), the two words of `GET /api/streams`:
a camera nobody reads, or one that cannot be reached, is neither, and its
`sources[].state` says which (`idle`, `retrying`, `failed`...); `sources` (`url` redacted, `state`, `error` redacted, `frames`,
`bytes`, `last_frame_age_ms`); `source`, the one delivering now (`type`, its
URL's scheme, and its `index` in `sources`; absent while none runs); `tracks`
as MediaMTX's `tracks2` has them, flat (`kind`, `codec`, `codec_string`,
`clock_rate`, and for video `width`, `height` and, for H.264, `profile` and
`level` in MediaMTX's words, for sound `sample_rate` and `channels`);
`consumers`, counted by kind (`{"webrtc": 2, "rtsp": 1}`); `inbound_bytes`,
`outbound_bytes` and `inbound_frames_in_error` (MediaMTX's `inboundBytes`,
`outboundBytes`, `inboundFramesInError`). `404` for a name that is no stream.

### `POST /api/v1/streams/{name}/restart`

**`api.allow_kick`** (default `true`). Stops the stream's running sources so
that the next demand starts each again: a camera that rebooted is reached
without waiting for its own stall timeout. Its readers keep their place and
resolve against the new run's next keyframe; an alias (`stream:`) restarts
nothing of its own. On a stream a client publishes into, the running source
is that publisher's connection: it is closed, and the client has to publish
again. `200 {"status":"ok"}`, `404`. Neither go2rtc nor MediaMTX
has it.

### `POST /api/v1/streams/{name}/kick`

**`api.allow_kick`.** Ends the stream's consumers, or those of one kind
(`?kind=`). `501` until the sessions registry (F21O1) lands; `404` for an
unknown stream.

### `GET /api/v1/listeners`

The pools of connections the API crate itself bounds: `websocket`, `mp4` (the
`stream.mp4` and `stream.mjpeg` responses) and `hls`, each with `connections`
(now), `limit` and `per_address_limit`. The RTSP, RTMP, SRT and WebRTC
listeners join it when F21O1's listener contract lands.

### `GET /api/v1/limits`

The bounds of the hub and of the API's own pools, `name`, `value` and, for
those the server counts, `used` (`streams`, `websocket_sockets`,
`mp4_responses`, `hls_sessions`, `preloads`, and `output_memory_bytes`, the
budget of queued output of `GET /api`, when one is set). The protocol
listeners' own bounds are in `docs/THREAT_MODEL.md` until they join this list.
Neither go2rtc nor MediaMTX has such a view.

### `GET /api/v1/diagnostics`

The support bundle (F21D4): a zip, stored entries, 8 MiB at most, to attach to
a bug report. It holds `README.txt`, `versions.txt` (oxrtc, the Rust compiler,
FFmpeg's release, the system, the CPU count), `config.yaml` (the effective
configuration, every value with its source), `listeners.json`, `limits.json`,
`sessions.txt` (the readers by kind; their peers only with `?addresses=1`),
`stack.txt` (what `GET /api/stack` says), `panics.txt`, `config-changes.json`
(the last 32 changes made through the configuration routes), `metrics.txt` (the
metrics page, when `metrics:` is on) and `log.txt` (the last 2,000 log lines).
No secret is in it: a key the registry marks secret and every value the server
registered as a secret read `***` in every file, a URL's user information too,
and so is every user name the configuration holds (`***` wherever it stands as a
whole word of three characters or more). **`api.allow_config_read`** (`403`
naming it otherwise): the bundle holds the configuration's shape. One bundle is
made at a time, a second is `429` with `Retry-After`. A file that does not fit
the cap is cut at a line and says so.

### `GET /api/v1/config/streams`

Stream configuration through JSON (F21G3, D189), a stream at a time: the
object of `PUT /api/streams` made readable and guarded. An **object** is
`{"name": ..., "sources": [...]}` plus one key per *option* a stream carries;
today one: `preload`, the medias held open with no viewer, as go2rtc's query
(`"video&audio"`; an empty string holds any track; set, it is asked again until
the camera answers, as the file's `preload:` is, and never waits for it). The
list answers `options` (every key an object may carry, with its meaning) and a
page of objects by name (`page`, `per_page` as `GET /api/v1/streams`), each
with its `etag`. Sources are shown redacted like everywhere (`rtsp://***@host/x`);
a source sent back exactly as it was read keeps its stored credentials, so an
editor that reads, changes one source and writes loses no password. Open to
anyone who is authenticated, as `GET /api/streams` is.

### `GET /api/v1/config/streams/{name}`

The object, with its `ETag` (a strong validator, keyed per server start so that
it shows nothing of a password inside the object, and different the moment a
password changes); `If-None-Match` with the current tag answers `304`. `404` for
a name that is no stream.

### `PUT /api/v1/config/streams/{name}`

**`api.allow_stream_changes`** (default `true`). Makes the object exactly the
body: a key left out is removed (the preload released). `201` with a `Location`
when the stream is new, else `200`; the same body again changes nothing
(`unchanged: true`, no history entry). Answers
`{"status":"ok","change":n,"persisted":bool,"unchanged":bool,"dry_run":bool,"stream":{...}}`
and the new `ETag`. The whole object is checked before anything is touched
(name, source count and each source's scheme and driver, a loop through
`stream:` aliases, each option, the stream limit); a refusal is `400` naming the
key (`source 1: ...`, `preload may only name video, audio and microphone`),
never the value, and changes nothing. Sources of a stream that the hub already
runs and the body keeps are not restarted. Unknown keys are `400`; `etag` is not
a key of a write (the header is the validator). Body at most 256 KiB, `413`
past it; `429` past 30 writes a second from one address.

- **`If-Match: "<tag>"`** (or `*`, any existing stream): `412` when the object
  is not the one the tag names, with the **current** tag in the `ETag` header to
  read again with. Two writers holding the same tag: exactly one `200`, one `412`.
  A missing stream never matches, `*` included.
- **`If-None-Match: *`** creates only: `412` when the stream exists.
- Without either the write is last-wins and the answer carries the new tag
  (go2rtc and MediaMTX are always last-wins).
- **`?dry_run=true`**: validates and answers what would result; changes nothing,
  records nothing.
- **`?persist=true`**: also writes the file, as `PUT /api/streams` does when
  `api.allow_config_write` holds (`403` naming the key when it does not, `409`
  when the server runs without a file); the stream and its preload appear in the
  `streams:` and `preload:` sections, every other line and comment kept. A file
  that refuses the write undoes the change in memory and answers the error.
  Without it the change lives in the running server only, and the answer says
  `"persisted": false`.

### `PATCH /api/v1/config/streams/{name}`

An RFC 7386 merge patch of the object (`application/merge-patch+json` or
`application/json`; another type is `415`): a key set replaces, `null` removes
(`{"preload": null}` releases it), `sources` is an array and replaces whole. A
patch nests at most 16 levels and holds at most 4,096 keys and items. `404` for
a stream that does not exist (a `PATCH` never creates). Everything else is the
`PUT`'s: preconditions, `dry_run`, `persist`, the answer.

### `DELETE /api/v1/config/streams/{name}`

The stream ends with its consumers, its preload is released, and with
`?persist=true` its entry leaves the file. `404` when there is none; `If-Match`
as above.

### `GET /api/v1/config/history`

The last 32 changes made through these routes (a rollback included), newest
first: `n` (never reused), `at`, `who` (the address and the kind of credential,
`basic`, `bearer`, `session` or `none`, never the credential), `action`
(`put`, `patch`, `delete`, `rollback`), `stream`, `keys` (what changed:
`sources`, `preload`), `persisted`, and the object `before` and `after`
(`null` for none), sources redacted. The server keeps the stored form in memory
only, for a rollback; a restart empties the history. For who may read the
configuration (`api.allow_config_read`) or change a stream.

### `POST /api/v1/config/rollback`

`?to=<n>` (`400` without it): the stream that change `n` touched is put back as
it was **just before** that change - a deleted stream is made again with its
sources and preload, a created one removed. Later changes to the same stream are
superseded. It is one more change: validated whole, applied in one turn (a
source that is in both states keeps running, so a bad source's rollback restarts
it once and the stream's readers stay), recorded as a `rollback` (which a later
rollback can undo), and written to the file with `?persist=true`. `?dry_run=true`
and `If-Match` (against the stream's current tag) as the `PUT`'s. `404` names the
bound when `n` is no longer kept; `201` when the rollback makes a stream again.
**`api.allow_stream_changes`**.

### `POST /api/v1/config/validate`

Checks and applies nothing. The body is `{"stream": {"name": ..., "sources":
[...], ...}}` (what a `PUT` would take, for who may change streams) or
`{"config": "<the file's text>"}`, or the file's text itself as
`application/yaml`, `text/yaml` or `text/plain` (held to what `POST /api/config`
would accept now: the parser, an API that still authenticates, the keys the API
may not change; for who may read the configuration). A well-formed request is
`200 {"status":"ok","valid":bool,"errors":[{"message":...}]}`: a form shows the
errors without reading a status. A message names a key, never a value. `400`
for a body that is neither shape. go2rtc's editor checks the YAML in its page;
MediaMTX has no check.

### `GET /api/v1/profile`

oxrtc only; the route exists when `profiling.enabled` is true (`404`
otherwise) and is behind the API's own credential, not the profiler's. A span
profile (or the native sampler's, `profiling.sampler`) of the next `seconds` (1 to `profiling.max_seconds`, 30 without; `400`
above), for a person with `curl`. `format=pprof` (the default) is
`profile.proto`, `format=folded` is collapsed stacks (`a;b;c N`, what
`flamegraph.pl` and speedscope read) and `format=top` is a table of the paths by
own time. One capture at a time, shared with
`/debug/pprof/profile`: a second is `429` with `Retry-After`.

## The profiler

oxrtc only (D152): what `go tool pprof` asks of MediaMTX 1.21.3's
`pprofAddress`, answered from oxrtc's span profiler and its memory accounts.
`profiling.enabled` turns the routes on; they are on the API's listener or on
`profiling.listen`, behind the profiler's own credential (`profiling.token` as
`Authorization: Bearer`, or `profiling.username` and `profiling.password` as
HTTP Basic: the API's credential does not open them), never open by default.
A request without it is `401`. A capture is one at a time (`429` and
`Retry-After` for a second), at most `profiling.max_seconds` (`400` above, and
for a `seconds` that is not a whole number), ends early and cleanly when the
server stops or the client leaves, and is a line of the log with the caller's
address. `go tool pprof -top -seconds=10 http://host:9999/debug/pprof/profile`
and `go tool pprof -top http://host:9999/debug/pprof/heap` read it.

### `GET /debug/pprof/`

An index of what the profiler answers, as Go's.

### `GET /debug/pprof`

The same, without the final slash.

### `GET /debug/pprof/profile`

The CPU profile of `seconds` (default 30, `0` is 30 as in Go): `profile.proto`
(uncompressed, `application/octet-stream`, which `go tool pprof` reads), whose
samples are paths with `busy`/`nanoseconds` (own time) and `count`. By default
(`profiling.sampler: spans`) the paths are span paths
(`hub_publish;hub_fan_out;queue_push`, `api_request:/api/streams`): the
workspace forbids the `unsafe` a CPU sampler needs, so time is attributed to the
spans the code opens at its hot paths, not to a stack the process happens to be
in. With `profiling.sampler: native` (D170; Linux and macOS, a build with
`--features profiling-sampler`) the paths are call stacks sampled at
`profiling.hz`, rooted at the thread's name (`thread:tokio-rt-worker;...`),
so code with no span is in the profile. A server that cannot sample refuses
that setting at its start, so no request is answered `501` in normal use. See
[PROFILING.md](PROFILING.md).

### `GET /debug/pprof/heap`

`inuse_space` from oxrtc's own memory accounts, as `profile.proto`; with
`debug=1`, a text table. Each sample is an owner chain and the bytes it holds:
`stream <name>;gop cache` (`api.gop_cache_mib`), `stream <name>;consumer
queues` (the frames waiting for the readers), `api.output_memory;held outside
queues` (the HLS windows), `api.log ring`, `api.stills cache`, and
`process;unattributed` (the resident memory no account claims, so that the
total is the process's resident size). A Go heap profile says which allocation
site holds the memory; this one says which budget does. An account that holds
nothing is not listed.

### `GET /debug/pprof/threadcreate`

The process's threads by name, as text (`threadcreate profile: total N`, then
`count name`). Linux only; elsewhere `501`.

### `GET /debug/pprof/cmdline`

The program's name, never its arguments (they may carry a password; Go and
MediaMTX answer the whole command line).

### `GET /debug/pprof/symbol`

`num_symbols: 0`: the profiles name spans, there is no address to look up.

### `GET /debug/pprof/allocs`

`404` with what oxrtc has instead (`heap`): it has no allocator profile.

### `GET /debug/pprof/goroutine`

`404` with what oxrtc has instead (`threadcreate`): it has no goroutines.

### `GET /debug/pprof/block`

`404` with what oxrtc has instead (`profile`): it has no lock profile.

### `GET /debug/pprof/mutex`

`404`, as `block`.

### `GET /debug/pprof/trace`

`404` with what oxrtc has instead (`profile?seconds=N`): it has no execution trace.
## The metrics page

oxrtc only (D166): MediaMTX 1.21.3's `metrics: yes` page, with its names and
labels, and oxrtc's own families beside them. go2rtc 1.9.15 has no such route
(`GET /metrics` answers `404`). `metrics.enabled` turns it on; it is on the
API's listener at `metrics.path` or on `metrics.listen`, behind its own
credential (`metrics.token` as `Authorization: Bearer`, or `metrics.username`
and `metrics.password` as HTTP Basic), never open by default. On the API's
listener the API's own credential reads it too; the page's credential opens
no other route. A request without a credential the page accepts is `401`, and
from one address group a fifth wrong one in a minute is `429` with
`Retry-After`.

### `GET /metrics`

The page, as Prometheus text 0.0.4 (`text/plain; version=0.0.4`) or, when the
`Accept` header prefers it, OpenMetrics 1.0.0 (`application/openmetrics-text`,
ending in `# EOF`), gzip when `Accept-Encoding` allows and `metrics.gzip` is
on. Concurrent scrapes share the page made within `metrics.cache_ms`.

* MediaMTX's families when `metrics.compat` is on (`paths`, `paths_readers`,
  `paths_inbound_bytes`, `paths_outbound_bytes`, `rtsp_sessions`,
  `webrtc_sessions`...), with MediaMTX's labels and its `type=` and
  `path=`/`rtsp_session=`/... filters; a filtered page holds those families
  alone. The per-session rows follow `metrics.sessions`.
* oxrtc's own, in the `oxrtc_` namespace: `oxrtc_streams`,
  `oxrtc_stream_ready`, `oxrtc_source_state` (a state-set gauge),
  `oxrtc_source_{frames,bytes,rejected_frames,failures}_total`,
  `oxrtc_source_last_frame_age_seconds`, `oxrtc_stream_consumers{stream,kind}`,
  `oxrtc_consumers{kind}`, `oxrtc_stream_delivered_{bytes,frames}_total`,
  `oxrtc_stream_dropped_frames_total`, `oxrtc_limit{limit}`,
  `oxrtc_output_memory_*`, `oxrtc_api_requests_total{route,code}` and
  `oxrtc_api_request_duration_seconds{route}` (by route template, never the
  path a client sent), `oxrtc_api_requests_in_flight`, `oxrtc_api_slots_used`
  and `oxrtc_api_slots_max{kind}`, `oxrtc_api_web_sessions`, `oxrtc_build_info`,
  `oxrtc_log_messages_total{level}` (the events the log's levels let through,
  counted whatever the ring's size and a `DELETE /api/log`),
  `oxrtc_panics_total` (a non-zero value is a bug) and `oxrtc_tasks{kind}` (the
  long-lived tasks `GET /api/stack` lists),
  `oxrtc_start_time_seconds`, and `oxrtc_metrics_series_dropped` and
  `oxrtc_metrics_series_rejected` for what the page left out.
* The delivered and outbound counts are summed from the consumers present at
  each scrape, so they only grow: a reader that connects and leaves between
  two scrapes is not counted.

A query that is longer than 4,096 bytes, or has more than 64 pairs, or a
filter value over 256 bytes, is `400`. A page of another origin may read it
when `metrics.origin` lists it (the preflight is `204` without a credential).

## Runtime paths in MediaMTX's notation

`GET /api/paths` answers what MediaMTX 1.21.3's `GET /v3/paths/list` and `/v3/paths/get/<name>` answer, for the
streams of this server (N-PATHS-REGEX PA1, D148): the same keys, the same types, the same words where both servers have
the thing. The notation is MediaMTX's camelCase on purpose (it is the notation of the file's `paths:` too, and a client
written for MediaMTX reads these keys); every other route of this API is snake_case. The same credential, cross-site
guard and 10 s deadline as the rest, `Cache-Control: no-store`.

### `GET /api/paths`

`?itemsPerPage=` (default 100, **1 to 1,000**: MediaMTX takes up to 2^31-1, a larger value is refused with `400 items per page is over 1000`, never cut) and `?page=` (from 0) answer `{"itemCount", "pageCount", "items"}`,
the paths by name, only the paths of the page being read from the hub; `pageCount` is 0 for no path at all and a page past
the end is an empty `items`, not an error. Both numbers are read as Go's `strconv.ParseUint(s, 10, 31)` reads them, and a
refusal is its words, `400 {"status":"error","error":"strconv.ParseUint: parsing \"abc\": invalid syntax"}` (or `value
out of range`; a sign, a space and an underscore are syntax errors), the quoted value cut at 64 characters. An empty value
is the default. `?name=live/cam` answers that one path (`itemsPerPage` and `page` are ignored), `404
{"status":"error","error":"path not found"}` for a name no stream has.

An item has, always and in this order: `name`; `confName` (the entry of the file the name resolves to: the name itself
until the path table resolves patterns); `ready`, `readyTime` (deprecated twins of `available`); `available` (a source
delivers tracks now) and `availableTime`; `online` (a source is attached: configured, even one nobody has asked to start,
or a publisher that holds the path; so a camera nobody watches is `online: true, available: false`, as on MediaMTX) and
`onlineTime`; `source` (`{"type","id"}` or `null`); `tracks` (deprecated: the codec labels) and `tracks2` (`codec` and
`codecProps` by codec: H.264 and H.265 `width`, `height`, `profile`, `level`; AV1 `width`, `height`, `profile`, `level`,
`tier`; VP9 `profile`; Opus `channelCount`; MPEG-4 Audio and AC-3 `sampleRate`, `channelCount`; G.711 `muLaw`,
`sampleRate`, `channelCount`; LPCM `bitDepth`, `sampleRate`, `channelCount`; `null` for a codec MediaMTX shows nothing of);
`readers` (`{"type","id"}`, by type then id); `inboundBytes`, `outboundBytes`, `inboundFramesInError` and the deprecated
`bytesReceived`, `bytesSent`. A path with no track has `[]`, a time that is not known is `null`. **The three times are
`null` for now**: the hub does not date its states (ROADMAP, PC6).

`source.type` and the readers' `type` are MediaMTX's words where it has the thing (`rtspSource`, `rtmpSource`,
`hlsSource`, `srtSource`, `webRTCSource`, `rtspSession`, `rtmpConn`, `srtConn`, `webRTCSession`, `hlsSession`), and
`<scheme>Source` or `<kind>Session` for what only oxrtc has (`ffmpegSource`, `onvifSource`, `mp4Session`,
`mjpegSession`). The server's own readers (a probe, a preload, a keep-alive, a talk line) are hidden, as MediaMTX hides
its `hidden` type. A reader's id is a version 4 UUID, the same for the same reader. A source's URL is in no part of the
answer: nothing here carries a credential.

## Path configuration in MediaMTX's notation

`/api/paths/config` and `/api/paths/defaults` read and change the entries of the file's `paths:` and `pathDefaults:`
with the semantics and the words of MediaMTX 1.21.3's `/v3/config/paths/*` and `/v3/config/pathdefaults/*` (N-PATHS-REGEX
PA2), measured on the binary: the same keys (camelCase, the notation of the file), the same JSON types, the same status
codes, the same error words where both servers have the rule. The same credential, cross-site guard and 10 s deadline
as every route, `Cache-Control: no-store`.

### `GET /api/paths/config`

`{"itemCount", "pageCount", "items"}` (`?itemsPerPage=` 1 to 1,000 and `?page=` as `GET /api/paths`): the entries by name, every key with its value in force
(the entry's, else `pathDefaults:`'s, else MediaMTX's default). `?name=N` answers that one entry by its literal name (`~^cam(\d+)$` as written), `404
path configuration not found` for a name that is not an entry. MediaMTX: `GET /v3/config/paths/list` and `get/<name>`.

### `POST /api/paths/config`

`?name=N`: add an entry; the body holds the keys given, the rest comes from `pathDefaults:`; `400 path already exists`. MediaMTX: `POST /v3/config/paths/add/<name>`.

### `PATCH /api/paths/config`

`?name=N`: merge the keys given into the entry; `404 path not found`. MediaMTX: `PATCH /v3/config/paths/patch/<name>`.

### `PUT /api/paths/config`

`?name=N`: replace the entry with the keys given and the defaults for the rest; creates it when it is not there. MediaMTX: `POST /v3/config/paths/replace/<name>`.

### `DELETE /api/paths/config`

`?name=N`: remove the entry; a second delete is `404 path not found`. MediaMTX: `DELETE /v3/config/paths/delete/<name>`.

### `GET /api/paths/defaults`

`pathDefaults:` with MediaMTX's own for what the file leaves out. MediaMTX: `GET /v3/config/pathdefaults/get`.

### `PATCH /api/paths/defaults`

Merge the keys given into `pathDefaults:`; every entry is checked against the new defaults. MediaMTX: `PATCH /v3/config/pathdefaults/patch`.

An answer to a change is `{"status":"ok"}` or `{"status":"error","error":"..."}`.

### `GET /api/paths/resolve`

oxrtc's own, with no counterpart in MediaMTX (which answers "why does my camera not appear" only in its log, once, when a
client asks): a dry run of the path table (N-PATHS-REGEX PA3). `?name=live/abc` is the name a client would ask for and
`?query=a=b` the query a reader would send (what `$MTX_QUERY` expands to); both at most 1,024 bytes. It creates nothing,
connects to nothing and starts nothing, and answers `200` also for a name that would be refused:

```json
{"name": "cam7", "accepted": true, "kind": "pattern", "conf_name": "~^cam(\\d+)$", "captures": ["7"],
 "source": "pull", "templates": ["rtsp://***@10.0.0.9/camera/$G1"], "sources": ["rtsp://***@10.0.0.9/camera/7"],
 "redirect": null,
 "settings": {"max_readers": 3, "on_demand": true, "start_timeout_ms": 10000, "close_after_ms": 10000,
              "override_publisher": true, "use_absolute_timestamp": false, "max_dynamic": 0, "fallback": null},
 "unserved": [{"key": "maxReaders", "family": "general"}], "live": false, "reason": null,
 "notes": ["the keys listed as unserved are read and checked, and not applied to the stream yet"]}
```

`kind` is `plain` (an entry of that exact name), `pattern`, `all_others`, `stream` (a stream of `streams:` or made through
the API that no entry covers) or `none`. `source` is `publisher`, `pull` or `redirect`. `unserved` lists the keys the entry
sets that this build reads, checks and does not apply to the stream yet. `reason` is `null` for an accepted name, else
`{"code", "message"}` with the code `bad_name` (not a name a client may ask for), `no_entry`, `bad_source` (the template
cannot be expanded for this name, or the hub refuses the source: the check `PUT /api/streams` ends in), `cap_reached`
(the hub holds `max_streams` streams, or `api.max_dynamic_streams` made from paths, or the entry its `maxDynamic`),
`redirect_not_served` (a redirect entry: no protocol answers a redirect yet) or `table_invalid` (the file's section cannot be turned into a table). A
credential in a source, a template or a redirect is shown as `***`. The keys are snake_case, as the rest of the native
API: only MediaMTX's runtime path object keeps its camelCase. `400` for no name or a name or a query over 1,024 bytes, `429`
past 64 questions a minute from one address, `501` when the build holds no path table. The route is read-only, so it needs
no `api.allow_*` switch; the web interface's paths page (`/paths.html`) calls it.

### `GET /api/paths/table`

oxrtc's own: the table the dry run reads, in the order a lookup tries it, for the web interface's paths page. `entries` lists
each entry as `{position, conf_name, kind, source, templates, families, settings}` (`kind` is `plain`, `pattern` or `all_others`;
the exact names first, then the patterns in the byte order of their text, then `all_others`; `templates` are redacted;
`families` names the families of the keys the entry sets that this build does not apply yet; `settings` is the dry run's).
`live` places the hub's streams in it, `{name, conf_name, kind, captures}`, at most 500 by name (`live_count` is how many
the hub holds; a stream no entry covers has `conf_name: null`). `422` when the file's section cannot be turned into a table,
`501` when the build holds no path table.

- **Switch.** A change answers `403` unless the file sets `api.allow_path_changes: true` (default `false`); a read never needs it.
  The body must be sent as `Content-Type: application/json` (`415` otherwise: MediaMTX does not ask, a cross-site form
  could send the same bytes), is at most 64 KiB, and a caller makes at most 20 changes a minute (`429`).
  `501` where the build holds no path table.
- **Keys.** The body is a JSON object of keys of the table in [PATHS.md](PATHS.md). An unknown key is `400 json: unknown field "x"`
  and a value of another JSON type is Go's words (`json: cannot unmarshal string into Go value of type bool`); the value is
  then read by the file's own parser, which names the key and never quotes the value. `null` and `name` give nothing. The
  durations are written as Go prints them with a day unit (`10s`, `1h0m0s`, `2d`, zero is the empty string) and the sizes as
  MediaMTX does (`50M`, `1.5G`, `0B`).
- **What a change may not do.** The hooks (`runOn*`), `recordPath`, `alwaysAvailableFile`, `rpiCameraTuningFile` and the `forward`
  destinations are the file's: a change that gives one another value than the one in force is `403` naming the key (sending an
  entry back as it was read passes; deleting an entry passes). Every source of the result goes through the check of `PUT /api/streams`
  (an unsupported scheme, a URL that does not parse, a `$G3` the pattern has no group for: `400`, the source redacted).
- **Names.** An entry is a name (`cam1`, `live/cam1`) or a pattern (`~^cam(\d+)$`); `all`, `all_others` and `~^.*$` are one
  entry, listed as `all_others`. A bad name is `400 invalid path name 'a b': ...` in MediaMTX's words; at most 1024 entries.
- **Checked as the file is.** The result of a change is checked with every rule of the file (`source` with
  `sourceRedirect`, `sourceOnDemand` against a publisher, `recordPath`, ...), for every entry (a change of the defaults can
  break an entry), and **a change that fails changes nothing**: MediaMTX 1.21.3 keeps a failed patch in its running
  configuration and refuses every later change with the same error (measured), oxrtc answers the next one.
- **Secrets.** A passphrase, a bearer token and a credential read `<redacted>`; a `source`, a forward destination and a
  list of sources read as the rest of the API shows them (`***` for the user information and secret query values). MediaMTX
  1.21.3 returns all of these as they are (measured), so this is a difference on purpose. A `PATCH` or `PUT` that sends a
  value back as it was shown keeps the old secret, so an editor can read, change one key and write back the whole object;
  the word `<redacted>` with no secret behind it is refused.
- **What a change does** (D250). It is applied to the running server before the answer: a name or a pattern added
  plays at the next request, a deleted one stops being found and the streams made from it end, a plain entry with a
  source is a stream like one of the file's (held when `sourceOnDemand` is false), repointed without dropping its
  readers and removed with its entry. A stream of `streams:` or of `PUT /api/streams` is never touched, and an entry
  that gives a source to a name `streams:` gives one is `400`, as at start. Not yet: the other settings of an entry
  (`maxReaders`, hooks, recording) on a stream that exists or is made later (PC4 and the family lanes); and the change
  **is not written to the file** (PF5), so a restart reads the file again.

## MediaMTX's control API under /v3

`/v3` (F21C3, D177) is MediaMTX 1.21.3's control API, runtime side, on this API's listener: a script, an exporter, a
dashboard or an add-on written for MediaMTX's `apiAddress` reaches oxrtc by changing a port. The same credential,
cross-site guard and 10 s deadline as every route here (a refusal carries `WWW-Authenticate: Basic`, as MediaMTX
sends it); MediaMTX's camelCase JSON and error shape `{"status":"error","error":"..."}`, `Cache-Control: no-store`;
only `GET` is bound. `api.v3: false` leaves every route out (`404`). A list is `{"itemCount", "pageCount", "items"}`
with `?page=` (from 0) and `?itemsPerPage=` (default 100, **1 to 1,000**: MediaMTX takes up to 2^31-1), both read as
Go's `strconv.ParseUint(s, 10, 31)` reads them, so a refusal is its words (`strconv.ParseUint: parsing "abc": invalid
syntax`, `invalid items per page`), the quoted value cut at 64 characters. The item of a path is `GET /api/paths`'s,
field for field (that section says which keys), because it is the same function.

The session and connection kinds MediaMTX registers when its server runs (`/v3/rtsp/sessions`, `/v3/rtmp/conns`,
`/v3/srt/conns`, `/v3/webrtc/sessions`, `/v3/hls/muxers` and their deprecated one-word aliases) are bound when a
source of the kind exists here, and are `404` until then, as on MediaMTX; `docs/COMPATIBILITY.md` ("MediaMTX control API:
route by route") says which and why. MediaMTX's own `api/openapi.yaml` describes these routes; oxrtc's `openapi.yaml`
does not list them.

### `GET /v3/info`

`{"version", "started"}`: oxrtc's release and the RFC 3339 time the process started.

### `GET /v3/paths/list`

A page of every path by name, `GET /api/paths`'s items. `?name=` is ignored, as MediaMTX ignores it.

### `GET /v3/paths/get/{*name}`

One path; the name keeps its slashes (`/v3/paths/get/live/cam`) and takes `%2F`. `404 path not found` for a name no
stream has, `400 invalid name` for an empty one.

### `GET /v3/paths/get/`

`400 invalid name`: MediaMTX's wildcard keeps its slash, and a name shorter than two bytes is refused.

### `GET /v3/paths/forward-dests/list`

`?path=` (required: `400 invalid path`, `404 path not found`) answers the forward destinations of the path as `{"itemCount":
0, "pageCount": 0, "items": []}` until the forwarding lane (F25) registers its destinations.

### `GET /v3/paths/forward-dests/get`

`?path=&id=`: the identifier is read first, as Go's `uuid.Parse` reads it (`400 invalid UUID length: 3`, `400 invalid
UUID format`, `400 invalid urn prefix: "urn:uuix:"`), then the path, then the destination (`404 forward destination not
found`, the only answer until F25 registers any).

### `GET /v3/paths/forward/list`

The deprecated spelling of `forward-dests/list`.

### `GET /v3/paths/forward/get`

The deprecated spelling of `forward-dests/get`.

### `GET /v3/paths/static-sources/get/{*name}`

The source the file configures for the path, as `{"created", "state", "lastError", "type", "typeSpecific"}`: `state`
`idle`, `running` or `error`; `type` MediaMTX's word (`rtspSource`, `rtmpSource`, ...; `<scheme>Source` for a source only
oxrtc has); `typeSpecific` carries `inboundBytes`, the one counter the hub keeps (MediaMTX adds RTP packets, losses and
jitter); `created` is when this server started until the hub dates a source. `404 path not found`, and `404 path has no
static source` for a path only a publisher feeds.

### `GET /v3/paths/static-sources/get/`

`400 invalid name`.

## Hooks

oxrtc's own routes, beside MediaMTX's `runOn*` commands, for the webhook
engine of F23: what each endpoint of the `hooks:` section has sent, what it
could not, and a way to try one. The same credential (loopback included),
cross-site guard and 10 s deadline as the rest of the API; plain-text
failures as go2rtc's routes; JSON in `snake_case` with `Cache-Control:
no-store`. An endpoint's URL is a secret in its path (Slack, Discord, ntfy
and Telegram carry a token there), so every answer shows it as scheme, host
and port with `/...` for the rest, never the path, the query or the user
information; a receiver's answer is shown cleaned, 1 KiB at most; no header
value or signing secret is ever in an answer. A server with no `hooks:`
section answers `GET /api/hooks` with `"enabled": false` and the others `501
hooks are not enabled`. An unknown endpoint is `404 endpoint not found`
(never the name asked for), a name over 256 bytes or with a control character
`400`.

### `GET /api/hooks`

`{"enabled", "endpoints": [...], "totals": {...}}`. Per endpoint: `name`,
`url` (redacted as above), `events`, `streams`, `state` (`ok`, or `suspect`
once it has failed five times in a row and is tried one request at a time),
`queue_depth`, `outcomes` and `drops` (counts by the engine's words: a drop
is `full`, `expired`, `shutdown`, `rate` or `flushed`), `last_success_ms` and
`last_failure_ms` (Unix milliseconds), `last_status`, `last_error_class` (a
class such as `timeout`, never the receiver's words), `latency_p50_ms` and
`latency_p99_ms`. `totals`: `events`, `queued`, `in_flight`, `outcomes`,
`drops`.

### `GET /api/hooks/deliveries`

The engine's ring of deliveries, newest first: `id` (the event id, the same
on each retry), `endpoint`, `event`, `stream`, `seq`, `time_ms`, `attempts`,
`outcome`, `status`, `error_class`, `latency_ms`, `excerpt`. `?endpoint=`
keeps one endpoint's, `?limit=` is **1 to 200** (default 50; `400` outside
it, never cut).

### `GET /api/hooks/catalog`

Every kind of event: `name`, `mediamtx` (the `runOn*` hook it replaces, or
null), `variables` (what a template may read), `fired_by`, and `fired`,
which is `false` while nothing in this build emits it (its lane has not
landed): such an event can be listed in a rule and works the day it is.

### `POST /api/hooks/test`

**`api.allow_hooks_test`** (default `false`; `403` otherwise). `?endpoint=`
(required, a configured one: `400` without, `404` unknown), `?event=` (an
event of the catalogue, `400` otherwise) and `?stream=`. Sends one synthetic
event, with `data.test: true`, to that endpoint only, and answers `{"id",
"outcome", "status", "error_class", "latency_ms"}`: a receiver that refuses
is a `200` saying so. At most one a second and 8 under way, in all (`429`).

### `POST /api/hooks/flush`

**`api.allow_kick`** (`403` otherwise: it drops events the operator may want).
`?endpoint=` for one endpoint's queue, none for every one. The events are
never delivered and are counted as `flushed`; answers `{"dropped": N}`.

## FFmpeg: what this server's FFmpeg is and what it can read

Four read-only routes (F16 FFAPI1, FFAPI2) behind the same credential as
the rest of the API, loopback included. Three of them are go2rtc's `{"sources":
[{"name", "info", "url"}]}` shape, so the web interface's table code serves
them all; an empty list is go2rtc's `404 no sources`. A probe starts FFmpeg or
walks a disk, so a caller is bounded: **one probe of each kind at a time** (a
second caller gets `503 a probe is running, try again` and `Retry-After: 5`),
a deadline per kind (`504 the probe took too long`), and every text a probe
returns is redacted, stripped of control characters and cut to 1 KiB, at most
1000 rows. A server whose binary has no probes answers `501`.

### `GET /api/ffmpeg/devices`

The machine's cameras and microphones. **`ffmpeg.allow_devices`** (default
`false`; `403 disabled by configuration: set ffmpeg.allow_devices: true in the
file` otherwise, which go2rtc has no key for: a list of the hardware is not for
every credential holder). With the key on and no enumerator in this build the
list is empty: `404 no sources` (the enumeration is F16 FFIN6 and FFIN7's).

### `GET /api/ffmpeg/hardware`

The encoder table: `name` `OK` or `ERROR` and `url` `ffmpeg:...#video=h264#hardware=cuda`
as go2rtc's, and oxrtc's `info` (the encoder tried and how long its second of
video took, or FFmpeg's first error line). The probe is `oxrtc-ffmpeg`'s
(FFHW1): two processes at a time, 20 s each, and the answer is **kept 5
minutes** (go2rtc probes on every call). `?refresh=1` asks again, honoured at
most once every 10 s (a faster one reads the last answer). Deadline 55 s.

### `GET /api/ffmpeg/files`

oxrtc only. The media files under **`ffmpeg.allow_files`** (a list of absolute
directories and files; empty by default: `403 disabled by configuration: set
ffmpeg.allow_files in the file`): `mp4 mkv mov avi ts m4v webm mp3 wav flac ogg
opus aac m3u8`, three directories down, 1000 files, a walk of 2 s, sorted by
name. `name` is the path below its root, `info` is `12.3 MiB, 2026-11-30 14:02`
(UTC) and `url` is `ffmpeg:/media/clip.mp4`. A link is followed only when its
target is under the same root; a name with a control character or a `#` (which
would end the source) is not listed; nothing is read from a file.

### `GET /api/ffmpeg`

oxrtc only. What this FFmpeg is, from the capability probe (F16 FFIN2), so that
a page or a support request shows why `#video=h264` is refused or `drawtext`
fails: `{"version", "libavformat", "encoders", "filters": {"drawtext", "flite",
"lavfi"}, "indevs", "allow": {"files", "devices", "screen", "listen"},
"processes": {"running", "max"}, "hardware", "inputs": {"files", "virtual",
"drawtext"}}`. `encoders` are the transcode and hardware ones that are present;
`allow.files` is the number of roots; `hardware` is `off`, there being no key yet
that puts a hardware engine on every transcode (`#hardware` on a source works
without it). `inputs` says which of `ffmpeg:<file>`, `ffmpeg:virtual?...` and
`#drawtext` this build reads, by planning one of each without running it (`files`
is false with no root): the add page offers only those. FFmpeg that did not
answer is `version: null` with empty lists. Deadline 30 s.

### `POST /api/ffmpeg`

**`api.allow_talk`** (default `true`; `403` naming the key otherwise). F12C2.
A file, a live URL, another stream of this server or a phrase is played on the
speaker of a stream whose source has one (an RTSP camera with an ONVIF
backchannel, once F12A3 is in; every speaker is opened on demand and never
disturbs the session that reads the camera). Three spellings of the same
request:

- `POST /api/ffmpeg?dst=<stream>&file=<path or URL>` (a file or any input played at
  its own rate), `&live=<URL>` (or oxrtc's `&url=`; played as it comes),
  `&text=<phrase>[&voice=<voice>][&lang=<tag>]`, with oxrtc's `&volume=0..4`, `&loop=1`
  (a file again and again, until the longest duration) and `&duration=<s>`.
  go2rtc's statuses: `404` for a `dst` that is no stream, `400` for none of
  `file`, `live` and `text` (read in that order, an empty value is absent) or an
  input that is refused, `500` for a failure, `405` for a method other than
  `GET` (the facts, above) and `POST`; `200` with **no body** once the sound plays.
- `POST /api/streams?dst=<stream>&src=<source>` where `src` is `ffmpeg:<input>#audio=pcma#input=file`
  (go2rtc's spelling: `#audio=` takes any value, the codec is always the speaker's;
  `#input=file` plays at the sound's own rate, `#input=live` as it comes), a URL, a
  file, the name of another stream of this server (the sound of one camera on
  another's speaker: it is read through this server's own RTSP address, `500` when
  there is no RTSP server) or `ffmpeg:tts?text=..&voice=..&lang=..`. Any other `#` option,
  or `#input=` word, is `400`: nothing a request says reaches FFmpeg as an option.
- `DELETE /api/talk?dst=<stream>` stops it (see below); so does an empty `src`.

A new sound on a speaker **replaces** the one playing (go2rtc's play stops the
previous one; `talk.takeover: refuse` answers `503` to the newer instead).
Nothing reaches the speaker after the stop (the line is closed before the
answer; the player's FFmpeg is killed within a second).

**What may be played** (`talk.*`): a URL (`http`, `https`, `rtsp`, `rtsps`) when `talk.allow_urls`
holds, a private, loopback or link-local address only while `talk.allow_private_urls`
holds (`403` naming the key), and a local file only inside `talk.media_dirs`
(canonicalised: no link or `..` leaves it; **none by default**, `403` naming the key,
where go2rtc reads any file of the host; `talk.go2rtc_input_policy: true` restores
that and says so in its name). No other protocol is played (`concat:`, `pipe:`, `lavfi`,
`data:` and the others are `400`).

**Speech** (F12C3, D262). `text=` is said by the engine of `talk.tts` (see
CONFIGURATION.md): FFmpeg's `flite` filter where this FFmpeg has it, else the
operator's HTTP engine, else `500` `streams: this FFmpeg has no flite filter; set
talk.tts.url`. A phrase is 1 to 1000 characters and **any** character a person
writes is spoken: an apostrophe, quotes, `&`, `%`, `$` (go2rtc refuses the last
five); a control character other than a line break or a tab is `400`, as is a
`voice=` that is not a token or (for `flite`) not one of its voices, and a `lang=`
that is not a language tag or (for `flite`) not English. The request chooses the
text, the voice and the language only: the engine, its address and its headers
are the file's. The last 16 phrases (2 MiB) are kept, so the same announcement
plays at once. `503` when every FFmpeg slot is taken, `500` when the engine
fails, answers no audio or takes more than 15 s.

**What the speaker is given.** The sound is made in the first codec the camera's
speaker takes among G.711 A-law, mu-law and linear 16-bit, at its clock rate
(`pcma/8000` for most), so no converter is needed; a speaker that takes only another
codec (Opus, AAC, G.722, G.726) is reached through the hub's converter when one is
installed (F12A2), and answers `500` `streams: codecs not matched: audio:pcma/8000,... =>
audio:opus/48000/2` when not. A stream with no speaker answers `500` `streams: <stream>:
no speaker`. A player that refuses answers its own status: `403` (the policy), `404` (no
such file), `400` (not playable), `503` with `Retry-After` (the player's processes are in
use), `500` (FFmpeg missing or failed). `503` too when `talk.max_lines` lines are open.

### `DELETE /api/talk`

**`api.allow_talk`, oxrtc only.** `?dst=<stream>` stops what plays on that stream's
speaker: `200`, also when nothing played (the call asks that nothing plays), `404` for a
`dst` that is no stream, `400` without one. Nothing reaches the speaker after the answer.

### `GET /api/talk`

**oxrtc only.** The sounds playing, oldest first, `?dst=<stream>` for one stream's:
`[{"id", "stream", "source", "origin", "input", "input_format", "speaker_format",
"state", "seconds", "packets_in", "bytes_in", "packets", "bytes", "dropped",
"concealed", "late", "level", "queue", "queue_bytes", "remote"}]`. `origin` is `file`,
`live`, `stream` or `text`; `input` is what is played with its credentials hidden;
`state` is `opening`, `open`, `idle` (no frame for `talk.idle_seconds`: the speaker's
session is closed and the next frame opens it again) or `ended`; `packets` and
`bytes` reached the speaker's session, `dropped` were lost to the line's bound
(`talk.queue_kib`, `talk.queue_ms`). A line is also a consumer of its stream in
`GET /api/streams`, of kind `talk/api`. It always answers, whatever `api.allow_talk` says.
## ONVIF device

oxrtc is an ONVIF device on `/onvif/` (F18, D199): the Device service in this
release, Media, Events and PTZ in the steps that follow. The routes are **outside
the API's credential**: an ONVIF client (Home Assistant, ONVIF Device Manager, an
NVR) sends WS-Security or HTTP Digest, never the API's Bearer or Basic, so the
device carries a credential of its own (`onvif.username` and `onvif.password`,
else `api.username` and `api.password`) and checks it itself. go2rtc's `/onvif/`
sits behind the API's middleware and, with `api.username` set, is out of reach of
every real ONVIF client except from loopback, where it trusts anyone (measured on
1.9.15).

Any ONE of these is accepted: WS-Security `UsernameToken` with `PasswordDigest`
(no nonce taken twice, `Created` within 300 s of the device's clock), `PasswordText` when
`onvif.allow_password_text` is on (the default), HTTP Digest (RFC 7616: MD5 and
SHA-256, `qop=auth`, nonces bound to the client address and aged 300 s, no `nc`
taken twice, so that requests of one nonce may overtake each other within the
newest 64) or HTTP Basic. The operations ONVIF's Core specification lets a client
call before it has authenticated answer with no credential: `GetSystemDateAndTime`,
`GetServices`, `GetCapabilities`, `GetWsdlUrl` and every service's
`GetServiceCapabilities`. Everything else - `GetDeviceInformation`, `GetScopes`,
`GetUsers`, and later `GetProfiles`, which go2rtc answers to anyone with every
stream's name - needs it.

A request with no credential is `401` with `WWW-Authenticate` offering Digest
(MD5 first, then SHA-256: a client signs with the first challenge it reads, and the Windows build of curl cannot sign with SHA-256) and, with Basic on, Basic, and a `ter:NotAuthorized` SOAP fault.
A wrong WS-Security token is the SOAP fault `wsse:FailedAuthentication` (`400`, the
SOAP binding's Sender), the same whichever part was wrong; a wrong HTTP credential
is `401`. Ten failed attempts from one address (an IPv6 peer by its /64) in 60 s
are answered `429` with `Retry-After` for 60 s, the right credential included. A
browser page of another server is refused with `403` when it posts here: on the
API's port by the API's own cross-site rule (`api.origin`), on `onvif.listen`
whenever `Origin` is not the request's `Host` (no ONVIF client sends one). Under
`api.base_path` the routes and the advertised addresses carry it. A
request is answered in the SOAP version it came in (1.1 `text/xml`, 1.2
`application/soap+xml`); the body is at most 64 KiB (`413`); an unknown operation or
service is a `ter:ActionNotSupported` SOAP fault; a `GET` says what the endpoint is
and any other method but `HEAD` and `POST` is `405`. The operation is chosen by the
body, not the path: every sub-URL of `/onvif/` answers, and the services are
advertised at `/onvif/device_service`. The addresses in an answer use the `Host` the
caller used when it is a plain `host[:port]` (anything else is not written into the
XML), or `onvif.host`.

`onvif.listen` serves the same routes on a port of their own (64 connections, 16 per
address, 5 s for a request's head, 20 s for a request, 60 s of keep-alive), so that
a camera network can reach the device and not the API.

### `POST /onvif`

The device's SOAP endpoint, as above.

### `POST /onvif/`

The same, with the trailing slash go2rtc's address has.

### `POST /onvif/{*name}`

The same under any path: `/onvif/device_service`, `/onvif/media_service`,
`/onvif/x/y/z`.

## Web interface

oxrtc's own pages, embedded in the binary, at go2rtc's page names, behind the
API's credential (the browser's kept Basic credential, or the session of the
login page where the token or the user name and password is typed once, D58),
`GET` and `HEAD` only, with a Content-Security-Policy that
allows this server's own scripts and nothing else and frames of this
server's own pages and of the sites `api.frame_ancestors` lists (D59),
`X-Frame-Options: SAMEORIGIN`, `X-Content-Type-Options: nosniff` and an
`ETag`. `api.web_ui: false` answers `404` for each.

| Path | What |
|---|---|
| `/`, `/index.html` | the streams, each source's state, codecs and error, and each viewer, live |
| `/stream.html` | the player: `?src=<name>[&mode=webrtc,mse,hls,mjpeg]`, WebRTC, then MSE, then HLS, then MJPEG by what the browser can do, or the mode asked (go2rtc's query) |
| `/links.html` | every address of a stream (`?src=`), each with a copy button; go2rtc's "WebRTC Magic" radio buttons and the `webrtc.html` link each makes; for a stream with a `publisher:` source also the publish page, the WHIP address and the FFmpeg and GStreamer commands |
| `/add.html` | add or edit a stream (`PUT /api/streams`), absent when `api.allow_stream_changes` is off; a "Publisher stream" button sets the one source `publisher:` |
| `/config.html` | the configuration file, read and, under `api.allow_config_write`, checked by oxrtc's parser and saved |
| `/log.html` | the log, by level and words |
| `/net.html` | each stream's sources and viewers, drawn |
| `/hooks.html` | the web hooks (F23 HKB2): four tabs, each linkable by its `#fragment`: Endpoints (state `ok` or `suspect`, queue, outcomes and drops by word, last success and failure, last error class and HTTP status, latency p50 and p99; a Drop button where something waits, behind `api.allow_kick`), Deliveries (the engine's ring, filtered by endpoint, event and outcome, the receiver's answer opened on demand), Catalogue (every event with the MediaMTX hook it replaces, its variables, what fires it, "not yet fired" where nothing in this build does) and Test (one synthetic event to one endpoint, offered only where `GET /api`'s `allow.hooks_test` is true); a server with no `hooks:` section says so and shows a sample section. It reads only the five `/api/hooks` routes of this server |
| `/paths.html` | the paths page (N-PATHS-REGEX PA3, D219): the entries of `paths:` in the order a lookup tries them (`GET /api/paths/table`, redrawn only when it changed so the keyboard keeps its place) with the kind, the source templates (redacted), the settings and the families set and not applied yet; the live streams with their entry and captures; a box that asks the dry run (`GET /api/paths/resolve`) and explains a refusal; add, edit and delete of an entry through `/api/paths/config` when `allow.path_changes` shows it (a source shown redacted keeps its secret when left as it is; other keys as JSON). Text by `textContent` only; `404` when `api.web_ui` is false |
| `/recordings.html` | the recordings (F19B3): `?src=<stream>&day=YYYY-MM-DD`; a picker of the streams that have recordings (from `GET /api/recordings`, with the live "recording" mark), a timeline of the local day built from `GET /api/recordings/list` (a bar a span, gaps left empty, a now marker, the wheel and the buttons zoom, the arrow keys move the cursor), a click plays from that time through `GET /api/recordings/get` (a click in a gap plays from the next span; at the end of a span it goes on to the next), a drag chooses a clip with two handles (keys move them) and Download asks `get` with `filename=`; the stream and day stay in the address. It reads only this server's `/api/recordings` routes, builds every element by `textContent`, and plays the fragmented MP4 in a `<video>` (the browser's own `canPlayType` says whether it can) |
| `/publish.html` | the browser as a camera: `?dst=<stream>[&compact=1]`; a camera, a microphone, a screen (with its sound, mixed with the microphone if asked) published by WHIP to `POST /api/webrtc?dst=` of this server only (no other address can be given), with the codec, a bit rate cap and the numbers of the session, a source switched while it publishes (no new offer), Mute picture and Mute sound, and a self-test of the browser to copy; the only page whose `Permissions-Policy` grants `camera`, `microphone` and `display-capture` (to itself), and whose policy names `mediastream:` for media; a page of another site that frames it delegates them with `allow="camera; microphone; display-capture"` once `api.frame_ancestors` lets it in |
| `/webrtc.html` | go2rtc's "WebRTC Magic" page under its name: `?src=<stream>&media=video+audio` watches (`video`, `audio`), `?dst=<stream>&media=camera+microphone` (or `display+speaker`, `camera`, `microphone`, `display`) sends the browser's camera, microphone or screen; the query goes to `/api/ws` as it is (`webrtc/offer`, `webrtc/candidate`, `webrtc/answer`); a muted autoplay `<video>` fills the window; no STUN server named; with a microphone and a received picture (`video+audio+microphone`, two-way audio) both go over one connection, and a refused or unavailable microphone is said on the page while the watching goes on; a camera or screen on a page the browser calls insecure gets the explanation with its two ways out. Same `Permissions-Policy` as `/publish.html` |
| `/login.html` | the login: the token, or the user name and password, typed once for a session the browser keeps (`?next=` a page to go back to); read without a credential, as its script, the style sheet and the icon |
| `/ui/style.css`, `/ui/icon.svg`, `/ui/logo-light.svg`, `/ui/logo-dark.svg` | the style sheet, the icon and the header's logo |
| `/ui/login.js`, `/ui/common.js`, `/ui/streams.js`, `/ui/session.js`, `/ui/player.js`, `/ui/talk_parts.js`, `/ui/talk.js`, `/ui/hls.js`, `/ui/links.js`, `/ui/add_finders.js`, `/ui/add_virtual.js`, `/ui/add.js`, `/ui/config.js`, `/ui/log.js`, `/ui/net.js`, `/ui/hooks.js`, `/ui/paths.js`, `/ui/recordings_parts.js`, `/ui/recordings_timeline.js`, `/ui/recordings.js`, `/ui/recordings.css`, `/ui/whip_parts.js`, `/ui/whip.js`, `/ui/publish.js`, `/ui/publish_capture.js`, `/ui/selftest.js`, `/ui/webrtc_parts.js`, `/ui/webrtc.js`, `/ui/webrtc.css` | their scripts and style sheet |

## go2rtc's routes not served here

| go2rtc route | Here |
|---|---|
| `POST /api/streams?dst=<stream>` (a source played to a camera), `POST /api/ffmpeg` | served (F12C2, `POST /api/ffmpeg` above), `text=` spoken by `talk.tts` (F12C3) |
| `/api/stream.flv`, `.ascii` | `404` (M6; `stream.ts` is F14 TSOUT2's, `stream.y4m` P7's) |
| publishing into a stream: WHIP, `POST /api/stream.mjpeg`, `.flv`, `.ts` | not served (M6) |
| `/api/onvif`, `/api/hass`, `/api/homekit`, `/api/discovery/...` | `404` (M6, M8) |
| `/api/ffmpeg/devices`, `/api/ffmpeg/hardware` | served (F16 FFAPI1, above); the devices list is empty until FFIN6 and FFIN7 |
| go2rtc's `video-rtc.js`, `video-stream.js`, `webrtc.html`, `hls.html` | not served: oxrtc's own player is `/stream.html` |
