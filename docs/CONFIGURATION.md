# Configuration

oxrtc reads one YAML file, named on the command line:

    oxrtc -c oxrtc.yaml             # go2rtc's flag; -config, --config, -c=FILE and --config=FILE work too
    oxrtc                           # no flag: OXRTC_CONFIG, else oxrtc.yaml (see below), else go2rtc.yaml of the working directory
    oxrtc -v                        # "oxrtc version 0.3.0 linux/arm64", go2rtc's line with this name; --version too
    oxrtc --validate-conf oxrtc.yaml   # says whether the sources would start, starts nothing: exit 0 or 1 (--check too)
    oxrtc --print-config oxrtc.yaml    # the configuration that would run, secrets hidden, each value with its source
    oxrtc --schema                  # the JSON Schema of the file (draft-07) on standard output, see "Editor support"
    oxrtc -d -c oxrtc.yaml          # in the background, prints "Running in daemon mode with PID: N" (Linux and Windows)
    oxrtc auth hash                 # a password typed twice (or read from standard input) in, the pass: line to paste out
    oxrtc auth check -c oxrtc.yaml --action read --ip 192.168.1.5 --protocol rtsp --path cam1   # what that request would get

On Windows `-d` is oxrtc's own (go2rtc refuses it): the server runs detached from the
console, in a process group of its own, and writes no log (`oxrtc service` is the way
to run it for good). The daemon inherits the parent's handles, so a script that
reads the output of `oxrtc -d` through a pipe waits for the daemon to end: redirect it
(`oxrtc -d -c f.yaml > NUL`) or read the PID some other way.

On both systems `-d` reads the configuration before it detaches, as `--validate-conf` does: one a start would
refuse is `ERR: ...` on standard error and exit 1 in the terminal that asked, where go2rtc prints a PID and exits 0
whatever its background run does with the file.

`-c` may be given up to 16 times, as in go2rtc: each is a file, a text that
starts with `{` (YAML or JSON), or `key.sub=value` (`-c log.level=debug`, 2 to 8
keys). A key may be quoted to hold a dot of its own: `-c streams."cam.1"=rtsp://h/x`
sets the stream named `cam.1`, which a bare `streams.cam.1` could not spell (it
would read as the two keys `cam` and `1`). The pieces are merged in order the way
`PATCH /api/config` merges (maps key by key, anything else, lists included,
replaced by the later one) and read as one document; the first file is the one
`/api/config` and the streams routes read and write. A usage error, and no `-c`
with no file found by the search below, exit 2. Checking the sources, printing
what they make and refusing what a go2rtc file would ignore are in "Checking,
printing and strict" below.

`oxrtc auth hash [--algo argon2id|bcrypt|sha256|ha1|ha1-sha256] [--user NAME]
[--m KIB --t N --p N] [--cost N]` makes the line a user's password is kept as
(F20, D139): the password is asked for twice at the terminal without echo, or
read as one line from standard input when it is not a terminal (`echo hunter2 |
oxrtc auth hash`), never from an argument, which a process list and a shell
history keep. The default is Argon2id at m=19456 (19 MiB) t=2 p=1, OWASP's
floor; `--algo bcrypt` is cost 12 (`--cost`); `--algo sha256` is MediaMTX's
unsalted `sha256:<base64>`, for a file MediaMTX also reads; `ha1` and
`ha1-sha256` need `--user` and make the Digest key of `user:oxrtc:password`,
which lets RTSP Digest work without the password being kept. Without `--user`
it prints the bare line (`argon2:$argon2id$v=19$m=19456,t=2,p=1$...`); with
`--user` it prints the whole `- user: "NAME"` / `pass: "..."` entry. A line is
refused above 64 MiB, ten passes, eight lanes or bcrypt cost 14, the bounds a
file is read with. What `pass:` takes: a password (any characters but control
ones, at most 1024 bytes; `plain:` in front says "literally", for a password
that starts like one of the forms below), `sha256:<base64>`,
`argon2:<PHC>` or a bare `$argon2id$...` / `$argon2i$...` (argon2d is refused),
`bcrypt:$2y$...` or a bare `$2a$`, `$2b$`, `$2y$`, `ha1:<32 hex>`,
`ha1-sha256:<64 hex>`, and `file:<path>` (the line read from a file once, a
trailing newline trimmed, at most 1 KiB: a Docker or Kubernetes secret). The
users section that reads these lines arrives with F20A3; until then the
engine's `oxrtc_auth::Secret` is what the later steps build on.

`oxrtc auth check -c FILE --action ACTION --ip ADDRESS --protocol PROTOCOL
[--path STREAM] [--user NAME --password-stdin] [--query RAW] [--user-agent TEXT]`
(F20A3, D198) asks the
permission model what one request would get, with the users the file makes: the
`auth:` section (or MediaMTX's `authMethod`, `authInternalUsers`... at the top
of the file, which are the keys they name), the legacy keys `api.username` /
`api.password`, `api.token`, `api.allow_unauthenticated`, `rtsp.username` /
`rtsp.password` and `rtsp.local_auth: false` read as the users they stand for,
and the refusals of a start (an anonymous user holding more than `read` and
`playback` without `auth.allow_anonymous`, a name used twice, no user able to
do `api`, a regular expression that does not compile, a hash above the memory
bound). It prints `allow: user NAME permission N` (N counts the roles' entries
first, from 0) or `deny: ...` and never a secret: exit 0 for allow, 1 for deny,
2 when the file or the flags are refused (the message names the key, never the
value). The password is one line of standard input, never an argument. Today
only this command reads the `auth:` section: the listeners are wired to it in
F20A5, and the section's keys are documented here when the server reads them.

With `auth.method: http` the command posts the question to the backend itself,
as a listener will (F20X4, D260), and prints the backend's answer; `--query` and
`--user-agent` set those two fields of the payload, and a password given with no
`--user` is sent as a bearer token. `auth.http` takes `url` (`http` or `https`,
no user in it), `fingerprint` (the SHA-256 of the backend's certificate, hex,
colons allowed, `https` only), `exclude` (a list of `{action, path}` let through
without asking), `headers` (a mapping sent with each question), `timeout_ms`
(10000, 100 to 60000), `max_in_flight` (32, 1 to 256), `cache_ttl_ms` and
`deny_cache_ttl_ms` (0, at most 3600000: every request asks),
`ask_without_credentials` (true) and `extended` (false). MediaMTX's
`authHTTPAddress`, `authHTTPFingerprint` and `authHTTPExclude` are read as
`url`, `fingerprint` and `exclude`.

With no `-c` at all, the files are those `OXRTC_CONFIG` names (separated as `PATH`
is: `;` on Windows, `:` elsewhere; at most 16, an empty entry skipped), else the
first `oxrtc.yaml` that exists in the working directory, beside the executable
(a service or a double click has no useful working directory), then on Linux in
`/usr/local/etc`, `/usr/etc` and `/etc/oxrtc` (MediaMTX's three places, in its order), else
`go2rtc.yaml` of the working directory, so that a go2rtc directory runs
unchanged. Nothing found is exit 2 and the message lists every place looked in
(MediaMTX runs on its defaults then; oxrtc cannot, its API needs a credential).
Any `-c` replaces the search and `OXRTC_CONFIG` both.

A `-c` that names a file which does not exist is a warning (`config: source 2
(/etc/x.yaml) does not exist, skipped`) and the file is skipped, as go2rtc skips
it: a container started from `-c api.token=...` has no file. When nothing at all
was read - every source is a missing file - the first missing path is the error,
since a start from no configuration would only complain of a credential. A file
that exists and does not parse is an error that says which source it is
(`source 2 (/etc/x.yaml): ...`), never the value of a key.

The file is go2rtc's format: a file written for go2rtc 1.9.15 runs unchanged
as far as its keys are listed here, and go2rtc, which ignores keys it does not
know, still reads a file that carries oxrtc's own. Every key of the file is in
the tables below, with its type, its default, what it takes and what it does;
the test `apps/oxrtc/tests/docs_configuration.rs` probes the parser for every
key it accepts and fails when one is missing here, or listed here and gone
from the parser, and parses every example of this page.

## How the file is read

- **At most 1 MiB.** A larger file, a file that is not YAML, or a value of the
  wrong shape stops the start with exit code 1 and a line that names the key
  (`invalid configuration: webrtc.max_sessions: expected a whole number of at
  least 1`), never the value: a value may hold a camera's password.
- **An unknown key is warned about and ignored** (`config: unknown key
  api.static_dir ignored`), so a go2rtc file with sections oxrtc does not have
  starts, and says what it left out.
- **A key with an empty value is its default** (`max_sessions:` alone).
- **Lists** are written either way: `["a", "b"]` (flow style, what openIVR
  and Home Assistant write) or one `- item` per line. A single string is a
  list of one.
- **Numbers** are whole numbers. `_mib` keys count mebibytes, `_seconds`
  keys seconds, `_ms` keys milliseconds. A size in MiB is at most 4096, a
  time in seconds at most 3600, unless the table says otherwise.
- **Addresses** (`listen`) are `":port"` (every interface), `"ip:port"`,
  `"[ipv6]:port"` or `"localhost:port"`. An empty `listen` is refused:
  go2rtc turns that listener off, oxrtc needs all three (the transcoders
  publish into the RTSP server, a viewer's media goes through the WebRTC port).
- **The file is read at start,** again by `POST /api/restart` (every
  listener restarted in the same process) and again by `POST /api/reload`
  or SIGHUP, without stopping anything a change does not touch ("Reloading"
  below), and again by itself whenever it changes (`app.watch`, on by default:
  the watcher polls, `app:` below). A stream added or changed
  through the API lives in the running server only, unless
  `api.allow_config_write` lets the API write the file (see
  [API.md](API.md)).
- **Per-address limits** count an IPv4 peer by its address, a global or
  unique-local IPv6 peer by its `/64` (the viewers of one IPv6 subnet share
  one bound) and a link-local one by its own address. Loopback is counted like
  any address. A per-address limit is effective up to its listener's total.

## Substitution: `${NAME}` and `${NAME:default}`

In the text of a FILE (not an inline `-c '{...}'` and not a `-c key=value`,
as in go2rtc) every `${NAME}` is replaced by the value of `NAME`, and
`${NAME:default}` by `default` when `NAME` has none. This is how a camera's
password stays out of the file:

```yaml
streams:
  garden: rtsp://${CAM_USER:admin}:${CAM_PASS}@192.168.1.20/stream1
api:
  token: ${API_TOKEN}
```

Where a name is looked up, in this order (go2rtc's order, read in its code:
its README lists another):

1. the `env:` section of the files read so far, this one included
   ([`env:`](#env---values-for-name) below);
2. the file `NAME` of `$CREDENTIALS_DIRECTORY` (systemd's `LoadCredential=` and
   `SetCredential=`; a Docker or Kubernetes secrets directory works the same
   when the variable names it), its text trimmed;
3. the process environment.

The grammar is go2rtc's: the expression is `${` to the first `}` with no `{`
inside; the first `:` at the second character or later splits the name from the
default, which runs to the `}` and may hold `:` and `-`. So `${A:-b}` has the
default `-b` (a shell user's trap, the same in go2rtc). An empty value that is
set is used as it is, an unset name with no default stays as written.

What oxrtc does that go2rtc does not, each on purpose:

- **A value cannot change the file's structure.** go2rtc pastes the value into
  the text, so a password holding ` #` ends the line there, a `: ` makes a key
  and a `}` closes a flow map. oxrtc writes the value as the scalar it stands
  in: as it is when nothing in it could change the structure, else the whole
  scalar single-quoted (`rtsp://u:${PASS}@host` with `PASS=a #b` is read as
  `rtsp://u:a #b@host`); in `"..."` escaped; in `'...'` with `'` doubled; in a
  block scalar as it is, a line break indented. A line break (or any control
  character but a tab) is refused anywhere it cannot be written down, with the
  line number. A number or a boolean that stood alone stays typed
  (`port: ${PORT:8080}` is a number). A comment is never substituted.
- **A name is checked.** 1 to 128 of `A-Za-z0-9_.-`, never `.` or `..`:
  go2rtc joins `../../x` into the credentials path. Another name stays as
  written, with a warning. A credential is a regular file of at most 64 KiB
  inside the directory (a link that stays in it is followed, as Kubernetes
  mounts need; one that leaves it is not) and UTF-8 text.
- **An unset name with no default is said:** `config: ${G2PASS} is not set and
  has no default, line 9` (the name and the line, never a value).
- **Nothing is expanded twice** (a value that holds `${` stays text), and a
  file holds at most 4096 expressions and expands to at most 16 MiB.
- **Every substituted value is a secret**: it is hidden (`***`) in the log, in
  an error, in a listing - wherever it stands, not only as a URL's password.
  At most 512 values are kept; one more is said, not dropped silently.
- **The file on disk keeps its placeholders.** `GET /api/config` shows the
  text as written, a write by the API (`allow_config_write`) writes the
  placeholders back, and `--validate-conf` and the write-time check expand with the
  environment of the process that runs them.

A plain scalar that runs over several lines is read one line at a time: an
expression in its second line whose value needs quoting makes a file that does
not parse (an error, never another structure). Put such a value on one line or
in quotes.

## Environment variables: `OXRTC_<SECTION>_<KEY>`

Every key can be set from the environment, the way MediaMTX's `MTX_*` variables
do (a Docker `-e` or a Compose `environment:` list). The name is `OXRTC_`, then
the key's path in capitals with `.` turned into `_`: `OXRTC_API_LISTEN` is
`api.listen`, `OXRTC_WEBRTC_MAX_SESSIONS` is `webrtc.max_sessions`. A key's own
underscores are not ambiguous: the name is matched against the key registry,
which knows every key (`OXRTC_API_MAX_CONNECTIONS_PER_IP` is
`api.max_connections_per_ip`). The case of the name does not matter.

**The environment is read last and beats every other source:** the files, an
inline `-c '{...}'`, a `-c key=value` and `--strict` (go2rtc has no such
override; MediaMTX's order is the same, a Docker `-e` beats the file in the
image). A configuration made only of `OXRTC_*` variables is enough for a start
that has a configuration to read at all (`OXRTC_API_USERNAME`,
`OXRTC_API_PASSWORD`, `OXRTC_STREAMS_CAM`). `oxrtc --print-config` shows each
value set this way as `# source N: env OXRTC_API_LISTEN`.

| Key's kind | Written as | Example |
| --- | --- | --- |
| a boolean | `yes`, `no`, `true`, `false`, `on`, `off`, `1`, `0`, in any case | `OXRTC_APP_STRICT=yes` |
| a count, milliseconds, seconds, MiB or KiB | a whole number in the key's range | `OXRTC_WEBRTC_MAX_SESSIONS=64` |
| a name from a fixed set | the name, in any case | `OXRTC_LOG_LEVEL=debug` |
| text, an address, a URL, a path | as it is | `OXRTC_API_LISTEN=127.0.0.1:1984` |
| a list of text | separated by commas; an empty value is an empty list | `OXRTC_WEBRTC_CANDIDATES=192.168.1.20,203.0.113.5:8555` |
| a pair of UDP ports (`webrtc.pull_udp_ports`, `rtsp.client.udp_ports`) | `first-last`, `first,last` or `[first, last]` | `OXRTC_WEBRTC_PULL_UDP_PORTS=40000,41000` |
| `api.origin`, `api.frame_ancestors` | `*`, an origin, or origins separated by commas | `OXRTC_API_ORIGIN=https://a.example,https://b.example` |
| a list of maps (`webrtc.ice_servers`) | by index, one variable per field | `OXRTC_WEBRTC_ICE_SERVERS_0_URLS=turn:t.example.net:3478`, `OXRTC_WEBRTC_ICE_SERVERS_0_USERNAME`, `OXRTC_WEBRTC_ICE_SERVERS_0_CREDENTIAL` |
| a value of several shapes (`always_available.streams`, `.text`) | the text, or a list or a map written between brackets | `OXRTC_ALWAYS_AVAILABLE_STREAMS=[garden, porch]` |

An empty value of any other kind leaves the key at its default.

**Maps by name.** `streams`, `publish`, `preload`, `ffmpeg` (the templates), `log`
(the modules), `hass.entities`, `vendors` and `env` take the name after the
section: `OXRTC_STREAMS_GARDEN=rtsp://...` is the stream `garden`,
`OXRTC_LOG_RTSP=debug` the module `rtsp`, `OXRTC_FFMPEG_MJPEG=...` the template
`mjpeg`, `OXRTC_VENDORS_ACME_BASE_URL=...` the vendor `acme`. **The name is
lower case** (MediaMTX's rule; the exception is `env:`, whose names keep their
capitals): a name that holds a capital letter, a `-` or a `.` is given with `-c`
or a file. A key with a second name inside it (the headers of a hook endpoint,
`hooks.endpoints.<name>.headers.<header>`: a header's name holds a `-`) has no
variable either. A fixed key beats a name (`OXRTC_LOG_LEVEL` is `log.level`, never a
module `level`). A stream's several sources are `OXRTC_STREAMS_GARDEN_0`,
`OXRTC_STREAMS_GARDEN_1`, up to `_7`; a comma never splits a source (an FFmpeg
source holds commas). A digit pair or a digit of 8 or more ends a name instead
(`OXRTC_STREAMS_CAM_12` is the stream `cam_12`).

**Paths.** The keys of a path are `OXRTC_PATHS_<NAME>_<KEY>` and the defaults
`OXRTC_PATHDEFAULTS_<KEY>`, with MediaMTX's key in capitals (`SOURCEONDEMAND`)
or in snake case (`SOURCE_ON_DEMAND`): `OXRTC_PATHS_CAM2_SOURCE=rtsp://...`. A
list of numbers or networks is comma separated; the lists of maps
(`forward`, `alwaysAvailableTracks`) and a path named by a regular expression
(`~^cam`) cannot be written in a name and are given in a file.

**What is not a key.** `OXRTC_CONFIG` (where the files are), `OXRTC_CONFKEY`,
`OXRTC_FFMPEG`, `OXRTC_FFPROBE`, `OXRTC_GO2RTC`, `OXRTC_MEDIAMTX`, the
`OXRTC_BENCH_*` and `OXRTC_REAL_*` variables of the benchmark and the proofs, and
the daemon's own marker are left alone.

**Errors of the variable itself name it and never its value**
(`OXRTC_WEBRTC_MAX_SESSIONS: expected a whole number of at least 1`) and stop
the start with exit code 1. A value that reads as a number or a word but that the
key's own check then refuses is reported as a file's would be, by the key
(`api.listen: ... is not an address`), and may show that value: only a credential is
hidden (below). Two variables that set one key (`OXRTC_API_LISTEN`
and `oxrtc_api_listen`, or a stream given both plainly and by index) are an
error that names both. A variable that matches no key is a warning that names
it (MediaMTX ignores it silently), so a typo is found at once, and an error
under `app.strict`. A value of a credential key is hidden from every log like a
password read from a file. A variable holds at most 64 KiB, and at most 4096
`OXRTC_*` variables are read.

## Checking, printing and strict

    oxrtc --validate-conf [SOURCE...]    # MediaMTX's flag; --check is the same
    oxrtc --print-config [SOURCE...]
    oxrtc --strict ...                   # with either, or with a run

The sources follow the flag as `-c` would give them (a file, a `{...}` text, a
`key.sub=value`), or are the default ones when none is given; `-c` works too.

**`--validate-conf`** reads the configuration the way a start does - every
source, `${NAME}`, the merge, the parser - and then does what a start checks
before it binds: the API has a credential (or `api.allow_unauthenticated`), the
profiler's has its own, every `listen` is an address, the certificates and the
`always_available` slate files read, and every stream's sources are specs. It
binds nothing and starts nothing. It prints `configuration source N: <file,
inline or key>` for each source, one `warning: ...` per warning, then
`configuration is valid` and exits 0; or, on standard error, `ERR: <error>` and
exit 1 (MediaMTX's two lines). An error names the key and never its value. A
stream that a start would refuse and skip (a name or a source that is not
valid) is a warning, since the start goes on without it, and an error under
strict.

**`--print-config`** prints the effective configuration as YAML on standard
output: the sources merged, `${NAME}` replaced, the defaults of keys nobody
set filled in, and after every value the source it came from:

```yaml
api:
  listen: 127.0.0.1:1984  # source 1: /etc/oxrtc/oxrtc.yaml
  token: '***'  # source 2: api.token
  max_streams: 512  # default
log:
  level: debug  # source 3: inline
```

A source is its number in the order given (the first is 1), then its file, `inline`
or the key of a `key.sub=value`; a list is one value, from the last source that
wrote it. Warnings go to standard error, so the output is YAML and nothing else.
**It never prints a secret:** every key the registry marks secret
(`api.password`, `api.token`, `rtsp.password`, `webrtc.ice_servers[]`'s `username`
and `credential`, the TLS keys, `hass.token`, `profiling.token`, `profiling.password`), every `paths:` / `pathDefaults:` key the path table
marks secret or credential (`readUser`, `readPass`, `publishUser`, `publishPass`,
`srtReadPassphrase`, `srtPublishPassphrase`, `whepBearerToken`), the value of a web hook header
whose name says it carries a credential (`Authorization`, `Cookie`, `X-Api-Key`, ...), every value of the
`env:` section, the user information and secret query values of every stream
and push URL, and every value the process holds as a secret (a substituted
`${NAME}`) are written `***`. The text is a source that can be fed back, and
`***` is not a credential: a load that meets it where one belongs
(`api.password: '***'`, `rtsp://***@host/x`) is an error that says the mask came
from `--print-config`, rather than a server nobody can sign in to.

**Strict.** `app.strict: true` or `--strict` turns the two warnings that say a
file holds something the server did not read - `unknown key api.bogus ignored`
and `${NAME} is not set and has no default` - into one error that lists them
(five, then a count). It is off by default because go2rtc ignores a section it
does not know, and a go2rtc file with sections oxrtc lacks must run. MediaMTX
refuses an unknown key always. `--strict` is `app.strict=true` as the LAST
source, so it beats a file that says `false`; it applies to a run, to
`--validate-conf` and to every reload of that run. The day strict becomes the
default is the owner's.

## Reloading

`POST /api/reload[?check]` (`api.allow_reload`, off by default) and SIGHUP on
Unix read the configuration again - every `-c` piece, merged as a start
merges them - and apply what changed, per key path, without stopping
anything a change does not touch (go2rtc has neither: its "restart" is
`syscall.Exec`, unsupported on Windows; MediaMTX's `applyConf` recreates
every stream path on almost any change - a log level included, measured by
the plan of this gap). `GET /api/reload` answers the most recent report
without starting one (`?history`: the last 16); `GET /api` carries it as
`reload` where the API lets a client reload. The watcher (`app.watch`, below)
reloads by itself when the file changes; the live core, FFmpeg, RTSP and
WebRTC settings and listener rebinding are later steps of this same gap
(`docs/plans/handoff-2026-11-15/oxrtc-programme/PLAN-F22-CONFIG.md`,
`F22RL4` to `F22RL7`).

What a reload applies today, and what waits:

| Keys | Class | What happens |
|---|---|---|
| `streams.*` | applied | the file's delta, below |
| `log.*` | applied | the logger's levels, format, time and sinks change at once; a level, a module, a format, a time or a destination the logger does not know, or a file it cannot open, is refused (a start would warn and use the default) and what runs stays |
| `api.max_streams`, `api.max_consumers_per_stream`, `api.idle_grace_ms`, `api.transcode_idle_grace_ms`, `api.gop_cache_mib`, `webrtc.queue_max_mib`, `webrtc.queue_max_seconds`, `rtsp.queue_max_mib`, `rtsp.queue_max_seconds` | applied | the hub's limits change while it runs (D147): a raised limit admits the next stream, consumer or queue, a lowered one refuses the next and never cuts what is held; a shorter idle grace is read at a source's next idle check; a keyframe cache made smaller drops a cached group that no longer fits at once. No viewer or reader notices |
| `api.username`, `api.password`, `api.token`, `api.allow_unauthenticated`, `api.local_auth`, `api.allow_stream_changes`, `api.allow_config_read`, `api.allow_config_write`, `api.allow_restart`, `api.allow_exit`, `api.allow_reload`, `api.allow_kick`, `api.allow_hooks_test`, `api.allow_path_changes`, `api.allow_talk`, `api.allow_ingest`, `api.origin`, `api.frame_ancestors`, `api.reported_version`, `api.web_ui` | applied | the API's settings are swapped as one (D187): the next request reads the new credential, permissions and origin policy from ONE snapshot taken at its top, so no request sees half of a change. A candidate that leaves the API with no credential and no `api.allow_unauthenticated`, or with half of a Basic pair, is refused and the old settings stay. A changed credential ends every web login session (the next request of the old cookie is `401`, the login page takes the new token); a WebSocket or WHEP session that is open keeps playing, it was granted when it began. A reload that keeps `api.allow_unauthenticated: true` warns again, as a start does. The ONVIF device at `/onvif/` that has no `onvif.username` is guarded by the API's Basic pair and follows it: a rotated `api.password` stops opening it at once (a file that would leave a served device with no credential behind an API that has one is refused; `onvif.username` and `onvif.password` themselves wait for a restart). `api.local_auth` has no effect to move (loopback callers are always authenticated, D7). MediaMTX applies `authInternalUsers` live and closes its API listener for `apiAllowOrigins`; oxrtc applies every one live |
| every other key | **pending restart** | named in `pending_restart` of every report, never half applied, until the file says again what the server started with; `POST /api/restart` applies them |

A report:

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
  "sources": [{ "path": "/etc/oxrtc/oxrtc.yaml", "changed": true }]
}
```

- Key paths are dotted mapping keys; a list is one leaf (`streams.garden`
  changes when any of its sources does). A report never carries a value.
- `streams:` is file to file, never running to file: a name added or whose
  sources changed is upserted (`PUT /api/streams`'s own `Hub::upsert`: the
  same entry again changes nothing, so a stream the API already moved to
  the file's value is untouched, and the stream's consumers go on); a name
  gone from the file, that the file held before, is removed; a stream the
  API added and the file never held is never touched; a stream the API
  replaced is not put back unless the file's own entry changes.
- A part refused (a source no driver takes, a name that is not one, a
  limit, an alias cycle) is named in `failed` with its key and a redacted
  reason; the others still take effect, and the refused one is tried again
  at the next reload, whether or not the file changed again, until it
  succeeds. `ok` is `false` while anything is in `failed`.
- A file that cannot be read or parsed, that would leave the API with no
  credential, or that a start would refuse (a listen address that is none, a
  certificate that does not load, a transport this build does not do yet)
  changes **nothing**: `failed` names `load`, the running server goes on
  exactly as it was (MediaMTX exits on a garbage save, measured by the plan
  of this gap; go2rtc never reads its file again).
- `?check` runs everything but the commit: `applied` then lists what would
  be, and a later real reload sees the whole change.
- At most one reload runs at a time (a second while one is in flight is
  `409`) and at most one per `app.reload_min_interval_ms` (`429` with
  `Retry-After`). SIGHUP and the route share one task: they never run
  together.
- The log has one line per reload, key paths only: `reload (api): applied
  [streams.garden] pending restart [api.listen] in 4 ms`.

## Editor support: the JSON Schema

The keys of this page are also data (the key registry, `crates/api/src/config/keys/`), and a
JSON Schema (draft-07, go2rtc's draft and the one every YAML language server reads) is made
from it: one property per key with its type, default, range, summary and, for an address, its
pattern; the maps (`streams`, `ffmpeg`, `log` modules, `env`, `vendors`, `paths`) with their
value's schema; and `additionalProperties: false` at the top and in every section, so that a
typo is a red line. The go2rtc keys oxrtc does not serve (the table at the end of this page) are in
it too, marked `deprecated` with the hint as their description: a go2rtc file never lights up
red for a key go2rtc itself accepts.

Name it in the first line of the file, and VS Code (the Red Hat YAML extension), Neovim and
Helix check the file as it is typed, hover each key's summary and complete the keys of a section:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/iyotee/oxrtc/main/docs/oxrtc.schema.json
api:
  listen: 127.0.0.1:1984
```

Three ways to get it, the same bytes each time:

| From | Where |
|---|---|
| the repository | `docs/oxrtc.schema.json`, the file the comment above names; a test (`the_committed_schema_is_current`) holds it to the generator, and `OXRTC_BLESS_SCHEMA=1 cargo test -p oxrtc --test config_schema` rewrites it, never silently |
| the binary | `oxrtc --schema` |
| a running server | `GET /schema.json` (go2rtc's path, whose own schema its web page loads from there) and `GET /api/schema.json`, behind the API's credential like every route: the schema holds no secret, but the API is never open by default. An editor that cannot send a credential uses the file |

For a file next to a running server, `# yaml-language-server: $schema=http://127.0.0.1:1984/schema.json`
works in an editor that can reach it with the credential. The schema is about 90 KB (go2rtc's is
19 KB: it holds no ranges, defaults or summaries), static text, the same for every caller.

What the schema does not know: a value an environment variable fills in (`${NAME}`, see above) is
text to an editor, so a `max_streams: ${LIMIT}` is flagged; and a rule between two keys (`api.username`
with `api.password`; `api.tls_listen` with its certificate) is the server's, said by `--validate-conf`.

## A complete file

The smallest file that starts is a credential for the API (oxrtc refuses to
start with an API anyone can call, unless the file says so); everything else
has a default. A typical one:

```yaml
api:
  listen: "127.0.0.1:1984"   # the API and the web interface, on this machine only
  username: "admin"
  password: "change-me"
rtsp:
  listen: "127.0.0.1:8554"   # the RTSP server, for recorders on this machine
webrtc:
  listen: ":8555"            # WebRTC media, UDP and TCP, on every interface
  candidates: ["192.168.1.20"]
streams:
  garden: "rtsp://user:pass@192.168.1.100:554/stream1"
  garden_h264:
    - "rtsp://127.0.0.1:8554/garden?video"
    - "ffmpeg:garden#video=h264#width=1280#height=720"
log:
  level: info
```

## `api:` - the HTTP API and the web interface

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `api.listen` | address | `127.0.0.1:1984` | an address | where the HTTP API, the web interface, MP4, MJPEG, HLS and DASH are served. go2rtc's default is `:1984` (every interface) |
| `api.username` | string | none | with `api.password`; both or neither | HTTP Basic user name every request must give, loopback included (go2rtc trusts loopback by default) |
| `api.password` | string | none | with `api.username` | HTTP Basic password |
| `api.token` | string | none | any | a bearer token (`Authorization: Bearer <token>`) taken besides Basic, for programs; in a browser, typed once on the web interface's login page (`login.html`), which opens a session cookie the pages carry (D58) |
| `api.allow_unauthenticated` | true/false | `false` | | without any credential above, the server refuses to start; `true` starts it with an API anyone who reaches `api.listen` controls, and says so in the log at every start |
| `api.local_auth` | true/false | `true` | | go2rtc's switch to authenticate loopback callers too. oxrtc always does: `true` is accepted, `false` is warned about and not followed |
| `api.origin` | string or list | none | empty, `*`, an origin `scheme://host[:port]`, a list of origins (32 at most, 300 bytes each), or any other text | which web pages may open `/api/ws`, change the server (any method but `GET`, `HEAD`, `OPTIONS`) and read the API: empty, a page of the request's own `Host` (any port when the `Host` names none, as behind a reverse proxy); `*`, any page, the credential then being the only guard, and every answer carries `Access-Control-Allow-Origin: *` so that such a page can read the API (a CORS preflight answered `204` without a credential, D54; a WHEP answer's `Location`, `Accept-Patch` and `ETag` exposed and `If-Match` allowed, D55); an origin or a list of them (`[http://nvr.lan:8123, "https://*.example.org"]`, as MediaMTX's `apiAllowOrigins`, D59), the server's own pages and the pages of those origins, each given what `*` gives every page with its own origin echoed in `Access-Control-Allow-Origin`, every answer saying `Vary: Origin`, a page of another origin nothing (`*.` before a host names it and every name under it; a host of `*` alone is any host on that scheme and port, and a `*` within a name of the host (`http://192.168.1.*:8123`, `http://cam*.lan`) any characters of that name only, where MediaMTX's `*` also crosses dots; a host name may hold `_` (a container's name); a port left out is the scheme's default; no path, user or query, checked when the file is read; `*` in the list is `*`); any other text, a page of exactly the request's `Host` (go2rtc's). Never on `/api/config`, whose file no page of another origin reads (D56), and never the web interface's session (D58). A program that sends no `Origin` (openIVR, Home Assistant, curl) is never refused for it. The API cannot change it (`/api/config`). go2rtc's key and rule, extended to every change and to a list (see [SECURITY.md](SECURITY.md)) |
| `api.frame_ancestors` | origin or list | none | an origin `scheme://host[:port]` whose host a policy can name (letters, digits and `-`; `*.` before it or `*` alone; no IPv6 address, no `_`, no other `*`: a browser ignores such a source), a list of them (32 at most, 300 bytes each), or `*` | the sites whose pages may frame the web interface's pages (`<iframe>`: a Home Assistant Webpage card, a dashboard on another port): none, this server's own pages only (`frame-ancestors 'self'`); listed, the Content-Security-Policy's `frame-ancestors` names them besides (`*.` before a host: it and every name under it); `*`, any site, as go2rtc and MediaMTX let any site frame theirs. `X-Frame-Options: SAMEORIGIN` stays for a browser that reads only it (D59). The session cookie of the login page is `SameSite=Strict`: a frame of another site (another domain; another port of the same host is the same site) gets no session, and the login page says so - such a frame plays with a Basic credential the browser holds or a server without one. The API cannot change it (`/api/config`) |
| `api.max_connections` | count | `256` | 1 and up | (**oxrtc only**, D83) API connections held at once, every address together; one more waits to be accepted, and the oldest connection that has sent nothing is let go for it. go2rtc and MediaMTX have no such bound: raise it for hundreds of HLS or Motion JPEG readers |
| `api.max_connections_per_ip` | count | `128` | 1 and up; effective up to `api.max_connections` | API connections one address keeps open; more are closed when accepted. Behind `api.trusted_proxies` a proxy's own connections are counted in the total alone: the clients behind it are held to the routes' per-address bounds, each under its own address (D62) |
| `api.tls_listen` | address | none | an address | HTTPS (go2rtc's key): the same API, web interface, WHEP, `/api/ws` (`wss`), MP4, MJPEG, HLS and DASH served over TLS on this address, beside `api.listen` (an empty `api.listen` with this or `api.unix_listen` set serves no plain port). Needs `api.tls_cert` and `api.tls_key`; HTTP/1.1 only; a handshake that takes more than 5 s is cut; a plain HTTP request sent to this port is answered `400` and closed (Go servers' words); the connection bounds are the plain listener's. A web login's cookie is `Secure` on it (D62) |
| `api.tls_cert` | PEM or path | none | with `api.tls_listen` | the certificate chain, as go2rtc reads it: the PEM text itself, or the path of a file holding it. A bad one stops the start and the message names the key; neither the certificate nor the key is ever logged |
| `api.tls_key` | PEM or path | none | with `api.tls_listen` | the private key (PKCS#8, PKCS#1 or SEC1), PEM text or a path; it must be the certificate's, or the start is refused naming both keys |
| `api.unix_listen` | path | none | a path | a Unix socket the same API is served on (go2rtc's key; on Windows warned about and not served). A socket left by a server that did not stop cleanly is replaced; anything else at the path is never removed; the socket is removed at a clean stop. The peer has no address: only the total of connections bounds it, and the credentials still apply (D62) |
| `api.base_path` | path | none | `/`, then segments of letters, digits and `- . _ ~`; 128 bytes at most; a trailing `/` is dropped | every route and page under this prefix (go2rtc's key): `/rtc` serves `/rtc/api/streams`, `/rtc/`, `/rtc/api/webrtc`; a path outside it is `404`; the prefix alone is redirected to itself with a slash. A WHEP answer's `Location` carries it after the proxy's own `X-Forwarded-Prefix` (D62) |
| `api.trusted_proxies` | address or list | none | an address or a network (`192.168.1.5`, `10.0.0.0/8`, `fd00::/8`); 64 at most | MediaMTX's `apiTrustedProxies`: the peers whose `X-Forwarded-For` (then `Forwarded`, then `X-Real-IP`) names the client behind them. The client is the right-most hop of the chain that is not itself a trusted proxy; the limits (WebRTC, HLS, MP4 and WebSocket slots, failed logins), the consumer listing and the logs then count it, not the proxy. From any other peer the headers are never read: a client cannot pose as another by writing one |
| `api.max_streams` | count | `512` | 1 and up | streams at once, from the file and the API together; one more is refused |
| `api.max_dynamic_streams` | count | `256` | 0 to 65536 | streams a `paths:` pattern or `all_others` entry may create from clients' requests at once, counted inside `api.max_streams`; one more is refused (`503`); `0` serves no name that is not written in the file |
| `api.max_consumers_per_stream` | count | `64` | 1 and up | viewers, readers and preloads of one stream; one more is refused (`503` to an offer or an RTSP `DESCRIBE`) |
| `api.max_frame_mib` | MiB | `8` | 1 to 4096 | the largest frame a source may deliver; a larger one is dropped and counted in the source's `rejected`, and a camera's frame still being built is cut there |
| `api.gop_cache_mib` | MiB | `8` | 1 to 4096 | the current group of pictures kept per source: what a new viewer starts from at once and what a viewer's keyframe request is answered with. A longer group is not cached and the log says so once (8 MiB is a 6 s group at about 10.6 Mbit/s) |
| `api.output_memory` | share or size | `12.5%` | `"0.1%"` to `"100%"`, or 1 to 4096 MiB (`256`, `"256MiB"`, `"2GiB"`) | one memory budget for every reader that writes over HTTP or a WebSocket (MP4, MSE, MJPEG, HLS): a share of what the process may still take (its control group's limit less its use, else the memory available), read again every 5 s, at least 32 MiB; when it is full the reader furthest behind skips to its next keyframe. `GET /api` shows it |
| `api.idle_grace_ms` | milliseconds | `5000` | 0 to 3600000 | how long a source with no consumer left keeps running: a viewer who comes back within it finds the camera's session open. go2rtc stops a source with its last consumer |
| `api.transcode_idle_grace_ms` | milliseconds | `0` | 0 to 3600000 | the same for an `ffmpeg:` source that encodes (a transcode costs a core while it waits); one that only copies keeps `api.idle_grace_ms` |
| `api.y4m_max_pixels` | pixels | `2073600` | 64 to 268435456 | the most pixels in a picture of `GET /api/stream.y4m` (1920x1080 by default): a larger picture is scaled down to it, even sides and aspect kept, and a request that names a width and a height over it is `400` (raw video is large: 1080p at 15 pictures a second is 31 MB/s at one byte a pixel) |
| `api.y4m_max_fps` | pictures a second | `15` | 1 to 240 | the most pictures a second of `GET /api/stream.y4m`, and its rate when the request names none (the file is made constant rate: a YUV4MPEG2 file has no timestamps); a request for more is `400` |
| `api.allow_stream_changes` | true/false | `true` | | `PUT`, `PATCH`, `POST` and `DELETE /api/streams`, and a viewer's `src` that names a source (go2rtc's "get or patch"), answer; `false` refuses them `403`. On by default because openIVR and Home Assistant add their cameras that way; a source added so is held to the same rules as the file's (no scheme runs a command or reads a file) |
| `api.allow_config_read` | true/false | `false` | | `GET /api/config` answers the file as written, credentials included |
| `api.allow_config_write` | true/false | `false` | | `POST` and `PATCH /api/config` write the file (and its read answers), and `PUT`/`DELETE /api/streams` write their change into it. What the API may do (`api.allow_*`, `api.allow_unauthenticated`, `rtsp.local_auth`) and the whole `ffmpeg:` section are never changed through it |
| `api.allow_restart` | true/false | `false` | | `POST /api/restart` answers: the file is read again and every listener restarted in the same process |
| `api.allow_exit` | true/false | `false` | | `POST /api/exit?code=N` answers and the process ends with `N` |
| `api.allow_reload` | true/false | `false` | | `POST /api/reload[?check]` and `GET /api/reload` answer ("Reloading" below): the configuration file is read again and applied per component, without stopping anything a change does not touch. `?check` runs everything but commits nothing |
| `api.allow_kick` | true/false | `true` | | `POST /api/v1/streams/{name}/restart` and `/kick`, and the sessions `kick` of `/api/v1/sessions/{id}`: no more power than `DELETE /api/streams`, which is on by default too |
| `api.allow_hooks_test` | true/false | `false` | | `POST /api/hooks/test` answers: it sends one synthetic event to one configured webhook endpoint, at most one a second and 8 under way (F23). `POST /api/hooks/flush` follows `api.allow_kick`; the reads of `/api/hooks` need no key |
| `api.allow_path_changes` | true/false | `false` | | the routes that add, patch, replace and delete a `paths:` entry or `pathDefaults:` while the server runs answer; `false` refuses them `403` (they write the file too only with `api.allow_config_write`) |
| `api.allow_talk` | true/false | `true` | | a page may talk to a stream's speaker with its WebRTC microphone line (`/api/ws` and `POST /api/webrtc`), and `POST /api/ffmpeg`, `POST /api/streams?dst=<stream>&src=` and `DELETE /api/talk` make a camera's speaker play a sound or stop it; `false` refuses them, naming this key; the listing `GET /api/talk` always answers. Sounds (F12C2): `403` naming this key. The reason a page is told (F12B2) is `talking is switched off (api.allow_talk)`: the page's other lines are answered as without it, and `/api/ws` tells the page in a `talk` message. Read at every offer: a reload applies it to the next page, and a page already talking goes on. `webrtc.allow_microphone: false` is the same switch on the WebRTC side (read at the start); either one refuses the line. go2rtc has no such key (a page may always talk to a camera that has a speaker) |
| `api.allow_ingest` | true/false | `false` | | (oxrtc only, F14 TSOUT3) a sender may push media into an existing stream over HTTP: `POST /api/stream.ts?dst=<stream>` (MPEG-TS) and `POST /api/stream?dst=<stream>` (any format the server reads, told from the first bytes), as `ffmpeg -re -i file -c copy -f mpegts http://host:1984/api/stream.ts?dst=camera1` does; the push feeds the stream until its body ends, as one more source after the stream's own: a camera that answers keeps its readers (as go2rtc's), so a stream meant for pushes is declared with no source. `false` refuses them `403`, naming this key; go2rtc allows them to whoever holds the API credential. Read at every request: a reload applies it to the next push, and a push already open goes on. The sender needs the API's credential like every write route, and (with scoped credentials) a grant that may publish to `dst` |
| `api.ingest_max_mbit` | number | `100` | 1 to 10000 | (oxrtc only, F14 TSOUT3) the most one HTTP ingest may write, in megabits a second; a sender above it is slowed by the connection's own flow control, not cut; a sender that was quiet may write one second's worth at once, no more. go2rtc and MediaMTX bound no ingest |
| `api.max_ingests` | count | `8` | 1 to 256 | (oxrtc only, F14 TSOUT3) HTTP ingests open at once, every address together; one more is refused `503` |
| `api.max_ingests_per_ip` | count | `2` | 1 to 64 | (oxrtc only, F14 TSOUT3) HTTP ingests one address keeps open at once; one more is refused `503` |
| `api.reported_version` | `go2rtc` or `oxrtc` | `go2rtc` | | what `GET /api`'s `version` says: `go2rtc`, the go2rtc API this server answers with oxrtc's release as build metadata (`1.9.15+oxrtc.0.2.0`, which Home Assistant's client checks); `oxrtc`, the release alone. `oxrtc_version` has the release either way |
| `api.v3` | true/false | `true` | | serves MediaMTX's control API under `/v3` on the API's listener (paths, forward destinations, static sources; the session kinds as they land), behind the API's credential; `false` answers `404` there and leaves `/api/v1` as it is |
| `api.mediamtx_routes` | true/false | `true` | | serves MediaMTX's WebRTC URL layout on the API's listener: `POST /<name>/whip` and `/<name>/whep` with their session resources, `GET /<name>/index.m3u8` (HLS; these take a name with slashes), and the pages `/<name>/` (player) and `/<name>/publish` (the browser as a camera), behind the API's credential, in MediaMTX's `{"status":"error","error":"..."}` wording; `false` answers `404` there. A stream named like another route (`api`, `ui`, `stream`, ...) is reached through `/api/webrtc` only |
| `api.web_ui` | true/false | `true` | | serves the web interface (`/`, go2rtc's page names, `/ui/`); `false` answers `404` there and leaves the API as it is |
| `api.rtsp_to_web` | true/false | `true` | | serves RTSPtoWeb's API (`/static`, `/streams`, `/stream/<id>/...`, [API.md](API.md#rtsptoweb-routes)) for the programs written against it (the client library of Home Assistant's `rtsp_to_webrtc`); `false` answers `404` there. go2rtc answers a slice of it always |
| `api.rtsp_to_web_max` | number | `16` | 1 to 1024 | streams the RTSPtoWeb routes may make at once (they never count a stream of the operator's); one more is refused `429`; every one also counts against `api.max_streams` |
| `api.rtsp_to_web_idle_s` | seconds | `120` | 1 to 86400 | how long a stream the RTSPtoWeb routes made is kept after its last viewer (or after its last offer, when it never had one) before it is removed, to within an eighth of the time; they are never written to the configuration file |
| `api.head_timeout_seconds` | seconds | `10` | 1 to 300 | a request's head (its line and headers) must arrive within this long of its first byte, or its connection is closed: a client that trickles bytes cannot hold a connection. MediaMTX's `readTimeout` is 10 s too; go2rtc has none |
| `api.idle_timeout_seconds` | seconds | `75` | 6 to 3600, and over `api.slow_request_timeout_seconds` | a connection that neither reads nor writes for this long is closed; longer than the slowest request, so that a request waiting for its answer is never cut |
| `api.request_timeout_seconds` | seconds | `10` | 1 to 300 | the deadline of most requests (`408` past it); `frame.jpeg` takes its own on this one, and the body of a WebRTC offer must arrive within it |
| `api.slow_request_timeout_seconds` | seconds | `60` | 5 to 600, at least `api.request_timeout_seconds`, over `hls.max_wait_seconds` | the deadline of the routes that wait for a source: `/api/webrtc`, `/api/preload`, `stream.mp4`'s head, `frame.mp4`, `stream.mjpeg`, `stream.m3u8`, `stream.mpd`, a session's blocking reloads and the FFmpeg probes (`/api/ffmpeg`, `/api/ffmpeg/devices`, `/api/ffmpeg/hardware`) |

```yaml
api:
  listen: ":1984"                # every interface: set a strong password first
  username: "admin"
  password: "a long random password"
  token: "another long random string, for scripts"
  origin: ""                     # pages of this server only; a list adds others: [http://ha.lan:8123]
  frame_ancestors: []            # sites that may frame the pages: none but this server
  tls_listen: ":8443"            # HTTPS too, with the two keys below (PEM text or a path)
  tls_cert: "/etc/oxrtc/server.crt"
  tls_key: "/etc/oxrtc/server.key"
  trusted_proxies: ["10.0.0.0/8"]  # a proxy in front: its X-Forwarded-For names the client
  allow_stream_changes: true     # openIVR and Home Assistant need it
  allow_config_read: true        # the web interface's configuration page
  allow_restart: true
  output_memory: "256MiB"
  idle_grace_ms: 5000
```

## `rtsp:` - the RTSP server

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `rtsp.listen` | address | `127.0.0.1:8554` | an address | where RTSP readers (recorders, FFmpeg, VLC) read the streams, and where oxrtc's own transcoders publish. go2rtc's default is `:8554` |
| `rtsp.username` | string | none | with `rtsp.password`; no `:`; at most 256 bytes | the credential every RTSP reader must give, as Digest or Basic; both or neither (one alone refuses the file) |
| `rtsp.password` | string | none | with `rtsp.username`; at most 256 bytes | its password |
| `rtsp.local_auth` | true/false | `true` | | whether a reader on loopback must give the credential too; `false` lets loopback in unchecked, which is what go2rtc 1.9.15 always does |
| `rtsp.allow_talk` | true/false | `true` | | (oxrtc only, F12D2) whether a client that asks for ONVIF's back channel (`Require: www.onvif.org/ver20/backchannel`, or go2rtc's `?backchannel=1`) is offered the stream's speakers and may talk to them; `false` makes the tag one this server does not know (`551`). The `551` carries an `Unsupported:` header naming the tag; go2rtc 1.9.15 and MediaMTX 1.21.3 ignore every `Require`, oxrtc answers a tag it does not know with `551` whatever this says (RFC 2326 section 11.1). The talk limits (`talk:`) apply either way, and `talk.max_lines: 0` is the same as `false` |
| `rtsp.publish` | `off`, `streams` or `any` | `off` | those three | (**oxrtc only**, D182) who may publish into a stream over RTSP, `ANNOUNCE rtsp://host/<stream>`: `off`, nobody (a closed server answers `403` and challenges nothing); `streams`, into a stream the file or the API made; `any`, into any name that passes the rules, the stream being made for it and removed with it. `any` takes a name of 1 to 128 of `A-Z a-z 0-9 _ . -` (within `api.max_streams`), and a stream the file made meanwhile stays when its publisher leaves. MediaMTX publishes under any path its `paths:` allow, go2rtc into a declared stream and with no credential asked of loopback; the transcoders' own `_publish/<token>` paths are not this key's |
| `rtsp.publish_username` | string | none | with `rtsp.publish_password`; no `:`; at most 256 bytes | (**oxrtc only**) the credential a publisher must give, as Digest or Basic, when it is not the readers'; both or neither. With neither key set a publisher gives `rtsp.username` and `rtsp.password`. A publisher is never asked for a reader's credential, and a reader's credential publishes nothing once this names another. With no credential at all, only a peer on loopback may publish (`403` for the others) |
| `rtsp.publish_password` | string | none | with `rtsp.publish_username`; at most 256 bytes | its password |
| `rtsp.max_publishers` | count | `64` | 1 to 4096 | (**oxrtc only**, D80) publications held at once, over every protocol that publishes; the next is `503` (MediaMTX has no bound) |
| `rtsp.max_publishers_per_ip` | count | `16` | 1 to 4096; at most `rtsp.max_publishers` | (**oxrtc only**, D80) publications one address holds at once (an IPv6 peer counts for its /64). A client that replaces a publication of its own address takes its place over, so a camera that reconnects before its dead session is noticed is not refused |
| `rtsp.override_publisher` | true/false | `true` | | MediaMTX's `overridePublisher`: a client that publishes into a stream that has a publisher replaces it, whose connection ends and whose readers go on with the newcomer; `false` refuses the newcomer (`400` at `RECORD`, `path already has a publisher`) |
| `rtsp.max_connections` | count | `256` | 1 and up | (**oxrtc only**, D83) RTSP connections held at once, every address together; one more takes the place of a connection that has sent nothing, else it is closed. go2rtc and MediaMTX have no such bound: raise it, `rtsp.max_connections_per_ip` and `api.max_consumers_per_stream` for hundreds of readers of one stream |
| `rtsp.max_connections_per_ip` | count | `128` | 1 and up; effective up to `rtsp.max_connections` | RTSP connections one address holds |
| `rtsp.transports` | list | `[tcp]`, or `[tcp, udp]` when `rtsp.udp_listen` is set and this key is not | `tcp` and `udp`; `multicast` is refused at start; `udp` needs `rtsp.udp_listen` | how the media of an RTSP session may travel, MediaMTX's `rtspTransports` (D78, D161): a `SETUP` takes the first offer of the client's `Transport` header, in the client's order, that this lists and the server runs, and is answered `461` when none is (FFmpeg's `-rtsp_transport udp` then falls back to TCP); a peer on loopback (the server's own FFmpeg) may use TCP whatever is listed (D267). `tcp` always runs; `udp` runs when `rtsp.udp_listen` is set and its sockets bind. A file that names `udp` with no `rtsp.udp_listen`, or sets `rtsp.udp_listen` and a list without `udp`, is refused at start naming both keys; `multicast` (roadmap F13S4) is refused at start. go2rtc answers `461` to everything but TCP |
| `rtsp.udp_listen` | address | none | an address (`:8000`, `127.0.0.1:8000`) | RTP over UDP for readers (D161): where the shared RTP socket listens, MediaMTX's `rtpAddress`; the RTCP socket takes the next port (MediaMTX's `rtcpAddress`), so a firewall or a container publishes two ports however many readers there are (`0` picks a free even port and its neighbour). Unset: no UDP. Set alone, it turns `udp` on in `rtsp.transports`. A pair that cannot be bound (Windows reserves ranges of ports) leaves the server up without UDP and the log says so once. A reader's datagrams go only to the address of its own TCP connection, whatever a `destination=` says. Publishers that `RECORD` over UDP use the same two sockets (D240): their datagrams are believed only from that address and from the `client_port` it announced (a publisher behind a NAT that changes its ports publishes over TCP) |
| `rtsp.udp_max_payload` | bytes | `1472` | 200 to 1472 | the largest datagram sent over UDP, an RTP packet with its 12-byte header, MediaMTX's `udpMaxPayloadSize` (1500 less the IP and UDP headers: a larger one would fragment); the packetizers of a UDP reader size to it when it is below `rtsp.pkt_size` |
| `rtsp.udp_buffer_kib` | KiB | `512` | 0 to 16384 | (**oxrtc only**) the send and receive buffer of each of the two UDP sockets; `0` leaves the system's (Linux caps it at `net.core.rmem_max` and `wmem_max`) |
| `rtsp.tls_listen` | address | none | an address | RTSPS (MediaMTX's `rtspsAddress`): a second RTSP listener where each connection speaks TLS first, the same readers, publishers, authentication and bounds as `rtsp.listen` (they share the totals and the per-address bound). Needs `rtsp.tls_cert` and `rtsp.tls_key`; a handshake that takes more than 5 s is cut (D62) |
| `rtsp.tls_cert` | PEM or path | none | with `rtsp.tls_listen` | its certificate chain, PEM text or a path |
| `rtsp.tls_key` | PEM or path | none | with `rtsp.tls_listen` | its private key, PEM text or a path |
| `rtsp.trusted_proxies` | address or list | none | an address or a network; 64 at most | MediaMTX's `rtspTrustedProxies`: the peers that write a PROXY protocol header (version 1 or 2) before anything else on a connection. The client it names is the one the per-address bound, the logs, the consumer listing and `rtsp.local_auth` see. A listed peer that sends none is served as itself (as MediaMTX: a program on the proxy's own host keeps working), one that sends a bad one or nothing within 5 s is closed; a peer not listed is never read for one, the same bytes being no RTSP request (D62) |
| `rtsp.client` | map | none | | the defaults of the RTSP sources (the cameras oxrtc reads, not the readers it serves): what a source with no `#` option of that name does. oxrtc only: go2rtc 1.9.15 has no such section and reads a file that carries it unchanged |
| `rtsp.client.transport` | `tcp`, `udp`, `multicast` or `auto` | `tcp` | `automatic` is `auto` | how a camera's media reaches oxrtc when its URL has no `#transport=`: go2rtc's default (TCP interleaved in the RTSP connection) and what cameras of a cheap kind need. MediaMTX's `rtspTransport` is `automatic` unless a path says otherwise; oxrtc's default does not move. `tcp`, `udp` (D140) and `auto` (D144: UDP first, TCP when the camera refuses UDP or sends nothing over it, and the source remembers it) are done; `multicast` stops the start, naming the step that brings it, as `rtsp.transports` does, so that a server never runs with every camera refused one by one; a source that names `#transport=` itself is refused when it is created ([SOURCES.md](SOURCES.md)) |
| `rtsp.client.udp_ports` | two ports, `[low, high]` or `"low-high"` | `[32768, 60999]` | 1024 to 65535, `high` above `low` | the local ports a source read over UDP binds (an even one for RTP, the next for RTCP), as MediaMTX's `rtspUDPSourcePortRange` (`mediamtx.yml:643`); go2rtc takes a random pair (measured 60966 on Windows). A range with no free pair stops that source with `no free even/odd UDP port pair in low-high` (D140) |
| `rtsp.client.udp_read_buffer_kib` | KiB | `4096` | 0 to 65536 | the receive buffer asked of the OS for each UDP socket (MediaMTX's `udpReadBufferSize`, whose default leaves the OS's, too small for a 4K keyframe burst); 0 leaves the OS's. The OS may grant less (`net.core.rmem_max` on Linux) |
| `rtsp.client.udp_reorder_ms` | milliseconds | `50` | 0 to 5000 | how long a gap in a UDP stream is waited for before its packets are counted lost and what was held behind it is released in order; 0 holds nothing (a packet out of order is lost). At most 512 packets and 1 MiB held a stream whatever the sender does (D140) |
| `rtsp.client.udp_silence_ms` | milliseconds | `3000` | 0 to 60000 | for a source read with `auto`: how long UDP may send nothing after PLAY before the source reads over TCP instead (MediaMTX 1.21.3's `automatic` waits 3 s, measured); 0 never switches for silence (a camera that answers 461 to a UDP SETUP still reads over TCP at once). After a switch the source stays on TCP for a minute, then tries UDP again, the wait doubling each time UDP fails again, to an hour (D144) |
| `rtsp.client.udp_grace_ms` | milliseconds | `750` | 0 to 60000 | for a source read with `auto`: after how long without a UDP packet a TCP session is opened beside the UDP one, the first of the two to deliver being kept and the other closed, so that a camera behind a network that drops UDP shows its first picture about a round trip after this grace, not after `udp_silence_ms`; 0 never opens it (the silence is waited out, as MediaMTX does) (D144) |
| `rtsp.client.bind` | IP address | none | an address of this host | the local address the RTSP connections and the UDP sockets of a camera source are bound to, for a host with several |
| `rtsp.queue_max_mib` | MiB | `32` | 1 to 4096 | what one RTSP reader's queue holds (a recorder's: it loses nothing while it pauses within this) |
| `rtsp.queue_max_seconds` | seconds | `10` | 1 to 3600 | how long its oldest frame may wait; past either bound the reader resumes at a keyframe and the log says so |
| `rtsp.pkt_size` | bytes | `1200` | 188 to 1460 | the largest RTP payload a reader's packets carry, for every codec: a picture's NAL units fragment (FU-A), sound and JPEG split at it. go2rtc's key (it applies it to H.264 and H.265 only, and not at all unless given); 1200 fits a 1500-byte link with room for a tunnel, 1460 fills an Ethernet frame |
| `rtsp.request_timeout_seconds` | seconds | `10` | 1 to 3600 | one message (a request, an interleaved frame) must arrive within this long of its first byte (`408`): a peer that trickles one cannot hold its connection to the size limit. MediaMTX's `readTimeout` is 10 s |
| `rtsp.session_timeout_seconds` | seconds | `60` | 1 to 3600 | a connection that sends nothing (no request, no RTCP report) for this long is closed; MediaMTX's `rtspSessionTimeout` is 60 s |
| `rtsp.setup_play_timeout_seconds` | seconds | `5` | 1 to 3600 | the longest between `DESCRIBE` or `SETUP` and `PLAY` (or `ANNOUNCE` and `RECORD`) before the session is dropped |

A reader that shows what it reads rather than recording it says
`?queue=live` in its URL and gets the live budget (`webrtc.queue_*`) instead
([OUTPUTS.md](OUTPUTS.md)).

```yaml
rtsp:
  listen: ":8554"
  username: "recorder"
  password: "another long random password"
  local_auth: true
  transports: [tcp]              # the only one that runs today (UDP and multicast are refused)
  tls_listen: ":8322"            # RTSPS as well, with the two keys below
  tls_cert: "/etc/oxrtc/server.crt"
  tls_key: "/etc/oxrtc/server.key"
  queue_max_seconds: 20
```

## `webrtc:` - WebRTC media

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `webrtc.listen` | address | `:8555` | an address | the UDP port every WebRTC session shares, and a TCP listener on the same port for ICE over TCP (a TCP port that cannot be bound is warned about, and only TCP is lost) |
| `webrtc.candidates` | list of strings | none | at most 32 of at most 255 bytes: `"ip"`, `"ip:port"`, `"name:port"`, `"stun:port"` | addresses the answers advertise besides the machine's own: a public address, or one a NAT forwards (`"203.0.113.5:8555"`); an address with its own port is advertised at it for UDP and for ICE-TCP both, as go2rtc does, so a container started with `-p 46974:8555/tcp -p 46974:8555/udp` names `"<host ip>:46974"` and a viewer behind a firewall that lets TCP through only still connects. A name (`"home.duckdns.org:8555"`) is resolved at start and again every 5 minutes (at most 8 of them, the first IPv4 address of each), and go2rtc's `"stun:8555"` is the public address the STUN servers of `webrtc.ice_servers` see, with the port written (a STUN server is needed: none is used by default). The order is the priority |
| `webrtc.filters.candidates` | list of IP addresses | none | at most 32 | which of the addresses found on the machine are advertised (loopback included); `[]` advertises none of them; the entries of `webrtc.candidates` are never filtered by it |
| `webrtc.filters.loopback` | true/false | on | | `false` leaves 127.0.0.1 (and `::1`) out; go2rtc's is off unless asked, but a viewer on the same machine needs it, so here it is on |
| `webrtc.filters.networks` | list | none | `udp4`, `udp6`, `tcp4`, `tcp6` | the transports and families advertised, for the addresses written too (go2rtc filters only the ones found) |
| `webrtc.filters.interfaces` | list of names | none | at most 32 names | where a `listen` with no address (`":8555"`) looks for addresses: these interfaces only |
| `webrtc.filters.ips` | list of IP addresses | none | at most 32 | the addresses a `listen` with no address takes: these only |
| `webrtc.filters.udp_ports` | `[first, last]` | none | two ports, first at most last | the range the UDP port is taken from when `webrtc.listen` has port 0, the first free one from a random start. go2rtc takes a random port of it for each connection; one shared socket has no use for that, and a `listen` with a port ignores it |
| `webrtc.ice_servers` | list of maps | none | 4 TURN and 4 STUN servers at most | STUN and TURN servers for viewers outside the LAN: a reflexive candidate per `stun:` server, a relayed one per `turn:` server, allocated at start and kept. `PUT /api/webrtc/ice` replaces them while the server runs. The same list is the base of every pulled WebRTC source (`#ice_servers=` adds to it): a session opened or reopened after the change uses the new one |
| `webrtc.ice_servers[].urls` | list of strings | | `stun:host[:port]`, `turn:host[:port][?transport=udp\|tcp]`, `turns:host[:port]` | the server's URLs (port 3478 by default, 5349 for `turns:`). `turns:` (R43, RFC 7065) is TURN over TLS on one TCP connection, for a network that lets only TLS through (443 or 5349): the server's certificate must be one the system trusts and carry the URL's name; a TURN server with a certificate of its own is not served yet. `stuns:` is said at start and not used (a reflexive address learned over TCP is not the UDP one a peer reaches) |
| `webrtc.ice_servers[].username` | string | none | | the TURN user name (a `turn:` URL without a user name and credential is not used); the word `AUTH_SECRET` asks for time-limited credentials made from the shared secret in `credential`, as MediaMTX's `webrtcICEServers2` does and coturn's `use-auth-secret` checks. For each allocation oxrtc makes the user name `<expiry>:<20 random characters of a-z0-9>` (the expiry is the Unix time 24 hours ahead) and the password, the base64 of the HMAC-SHA1 of that user name under the secret: the secret never goes on the wire, and a pair that leaks stops working at its expiry. A pair is replaced when half of its day is left: a new allocation is made beside the old one, which ends with the last session it carries, so no viewer is cut. An empty secret leaves the server out, said by its position in the log. MediaMTX's `password` is `credential` here (WebRTC's own name for it) |
| `webrtc.ice_servers[].credential` | string | none | | the TURN credential, or the shared secret when the user name is `AUTH_SECRET`; neither is ever logged |
| `webrtc.max_sessions` | count | `64` | 1 and up | WebRTC sessions at once, every caller together; one more offer is answered `503` |
| `webrtc.max_sessions_per_ip` | count | `32` | 1 and up | sessions one caller address holds |
| `webrtc.max_publishers` | count | `16` | 1 and up | WHIP publishers at once, counted apart from the viewers' `max_sessions` so that a flood of publishers cannot take a viewer's place; one more offer is answered `503`, naming this key |
| `webrtc.max_publishers_per_ip` | count | `8` | 1 and up | publishers one caller address holds at once |
| `webrtc.publish_max_mbps` | count | `60` | 0 to 100000 | megabits a second one publisher may send, `0` for no limit; what is beyond it is dropped and counted, and a publisher that stays over it for 5 s is cut |
| `webrtc.track_gather_timeout_ms` | milliseconds | `3000` | 1 to 600000 | how long a publisher's track list waits for its other lines once the first is ready; a camera's picture needs its first keyframe, so this is longer than MediaMTX's 2 s |
| `webrtc.handshake_timeout_ms` | milliseconds | `10000` | 1 to 600000 | how long ICE and DTLS of a publisher's session may take after its offer is answered (MediaMTX's `webrtcHandshakeTimeout`), then the publication is given back |
| `webrtc.max_pull_sessions` | count | `16` | 1 and up | WebRTC sessions this server opens as a **client** at once, every pulled source together (a camera, a go2rtc or a vendor read over WebRTC: F29); the 17th is refused as busy, naming this key, and retried on the source's backoff. Each holds a UDP socket of its own. go2rtc and MediaMTX cap nothing (D111) |
| `webrtc.pull_stun_timeout_ms` | milliseconds | `5000` | 1 to 600000 | how long a pulled WebRTC source waits for a server-reflexive candidate (when `webrtc.ice_servers` names a STUN server) before it sends its offer regardless. MediaMTX's `whepSTUNGatherTimeout`; go2rtc has none. A source's `#stun_timeout=` (seconds) overrides it |
| `webrtc.pull_handshake_timeout_ms` | milliseconds | `10000` | 1 to 600000 | how long ICE and DTLS of a pulled session may take once signalling is done, then the attempt fails and is retried on the source's backoff. MediaMTX's `whepHandshakeTimeout`. A source's `#handshake_timeout=` overrides it |
| `webrtc.pull_tcp_after_ms` | milliseconds | `2000` | 1 to 600000 | how long a pulled WebRTC source tries UDP before it also connects to the peer's ICE-TCP candidates. Those are the passive ones (D241); at once when nothing can go over UDP. go2rtc and MediaMTX dial no TCP candidate as a client |
| `webrtc.pull_tracks_timeout_ms` | milliseconds | `2000` | 1 to 600000 | how long a pulled session waits for its tracks. MediaMTX's `whepTrackGatherTimeout`. A picture whose packets arrive but whose first keyframe has not come is waited for 8 s at least: a reader that subscribed to a list without it would never get it. A source's `#tracks_timeout=` overrides it |
| `webrtc.pull_interfaces` | list of names | none | at most 32 names | the interfaces a pulled WebRTC session takes its host candidates from (go2rtc's `filters.interfaces`, which in go2rtc applies to the server only); empty is every one |
| `webrtc.pull_ips` | list of IP addresses | none | at most 32 | the local addresses a pulled WebRTC session takes its host candidates from (go2rtc's `filters.ips`); empty is every one |
| `webrtc.pull_networks` | list | none | `udp4`, `udp6`, `tcp4`, `tcp6` | the transports and families a pulled WebRTC session gathers candidates of (go2rtc's `filters.networks`); `udp6` alone binds the session's socket on IPv6, `udp4` and `udp6` together bind IPv4; the `tcp` ones are ICE over TCP, the active side: the session connects to the peer's passive candidates after 2 s without a connection, at once when only `tcp` ones are listed or the peer offers no UDP (D241) |
| `webrtc.pull_loopback` | true/false | auto | | whether a pulled session gathers a loopback host candidate: by default only when the signalling host is itself loopback (go2rtc cannot pull over loopback at all, measured 2026-12-01; MediaMTX can); `true` always, `false` never |
| `webrtc.pull_udp_ports` | `[first, last]` or `"first-last"` | none | 1 to 65535 | the range the UDP port of each pulled WebRTC session is taken from, the first free one from a random start (go2rtc's `filters.udp_ports`, MediaMTX's `LocalRandomUDP` and the range of an interface); a range with no free port is a refusal naming this key |
| `webrtc.queue_max_mib` | MiB | `8` | 1 to 4096 | the queue of a live consumer: a WebRTC viewer, a still, a preload, an RTSP reader that says `queue=live`, a video transcode's own read. One budget for all of them |
| `webrtc.queue_max_seconds` | seconds | `2` | 1 to 3600 | its age bound; past either bound the consumer resumes at a keyframe |
| `webrtc.lip_sync` | true/false | `true` | | `true`: the browser holds the picture for the sound, as with go2rtc and MediaMTX. `false`: the picture is sent with the `playout-delay` extension at 0, which Chromium-based browsers read as "show it as soon as it is decoded"; the sound then trails it by its own buffer |
| `webrtc.max_sound_late_ms` | milliseconds | `400` | 0 to 60000 | sound further behind its stream's clock than this is not sent to a viewer (what a stalled camera delivers at once when it comes back, which a browser would buffer and hold the picture for); `0` sends all of it |
| `webrtc.sound_lag_ms` | milliseconds | `20` | 0 to 40 | with lip sync on, how much later than the picture that arrived with it the sound is dated, so that the browser shows the picture it holds that much sooner; `0` dates both when they arrived |
| `webrtc.stall_hold_ms` | milliseconds | `500` | 0 to 500 | the most a viewer's picture is held, by the `playout-delay` header extension, while its source's keyframes come more than 300 ms late (the owner's XM cameras: 0.4 to 0.9 s every 6.4 s), so that the browser's picture rides over the stall instead of freezing; a hold is as long as the latest keyframes were late, never past this; `0` never holds one; a source whose keyframes come on time is never held and carries no extension (D70, W8) |
| `webrtc.allow_microphone` | true/false | `true` | | `true`: a page's microphone (an audio line it only sends on, go2rtc's `video+audio+microphone`) is answered when the stream has a speaker it can reach, and its sound goes to that speaker; the line is the only one a session takes, and it never joins the viewer's stream. `false`: the line is refused (port 0) and the reason is `microphones are switched off (webrtc.allow_microphone)`. A stream with no speaker, or a speaker that takes nothing the page sends, refuses it too, with the reason (go2rtc answers such a line and drops its sound without a word) |

```yaml
webrtc:
  listen: ":8555"
  candidates: ["192.168.1.20", "203.0.113.5:8555"]
  ice_servers:
    - urls: ["stun:stun.example.net:3478"]
    - urls: ["turn:turn.example.net:3478?transport=udp", "turn:turn.example.net:3478?transport=tcp"]
      username: "user"
      credential: "secret"
  max_sessions: 32
  lip_sync: true
```

A TURN server run with a shared secret (coturn's `use-auth-secret` and `static-auth-secret=...`) takes time-limited credentials: write the word `AUTH_SECRET` for the user name and the secret for the credential, and oxrtc makes the pair itself (the secret stays in this file, which holds every other credential: keep it readable by the service only).

```yaml
webrtc:
  ice_servers:
    - urls: ["turn:turn.example.net:3478?transport=udp"]
      username: AUTH_SECRET
      credential: "the static-auth-secret of the TURN server"
```

## `rtmp:` - the RTMP server

The listener of RTMP (go2rtc's `rtmp.listen`, with the bounds oxrtc puts on it). **It is off
until `rtmp.listen` gives an address**, as in go2rtc; MediaMTX listens on `:1935` by default.
`rtmp: false`, MediaMTX's way of saying so, is read as no listener.

**What it serves today**: the handshake and the `connect` of a client, which is listed and
counted. A `publish` and a `play` are both refused by name (`NetStream.Publish.Failed`,
`NetStream.Play.Failed`), and no credential is asked: publishing and playing, with their
authentication, are later steps (see [ROADMAP.md](ROADMAP.md)).

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `rtmp.listen` | address | none | `:1935`, `127.0.0.1:1935`, `[::1]:1935` | where the listener is; empty, there is none |
| `rtmp.max_connections` | count | `256` | 1 and up | (**oxrtc only**) connections held at once, every address together; one more takes the place of a connection still in its handshake after a second, else it is closed |
| `rtmp.max_connections_per_ip` | count | `128` | 1 and up | (**oxrtc only**) connections one address holds (an IPv6 `/64` is one address) |
| `rtmp.handshake_timeout_seconds` | seconds | `10` | 1 to 3600 | (**oxrtc only**) the whole handshake, however slowly its bytes come |
| `rtmp.read_timeout_seconds` | seconds | `10` | 1 to 3600 | (**oxrtc only**) from the handshake to a `publish` or a `play`, whatever else the client keeps sending |
| `rtmp.write_timeout_seconds` | seconds | `10` | 1 to 3600 | (**oxrtc only**) one write to a client that does not read |
| `rtmp.max_message_mib` | MiB | `absent` | 1 to 16 | (**oxrtc only**) the longest message of a publisher (default: `api.max_frame_mib`). Before `publish` a connection is held to 64 KiB, whatever this says |
| `rtmp.queue_max_mib` | MiB | the live readers' | 1 to 4096 | (**oxrtc only**) a player's queue; read once playing is served |
| `rtmp.queue_max_seconds` | seconds | the live readers' | 1 to 3600 | (**oxrtc only**) how old the oldest item of that queue may be; read once playing is served |
| `rtmp.create_streams` | boolean | `false` | `true` or `false` | (**oxrtc only**) whether publishing to a name nobody configured makes the stream; read once publishing is served |
| `rtmp.override_publisher` | boolean | `true` | `true` or `false` | (**oxrtc only**) whether a new publisher takes the place of the one a stream has (MediaMTX's `overridePublisher`); read once publishing is served |

A message longer than the bound is read past and not kept; 64 chunk streams per connection are
the most. None of the three timeouts and two caps exists in go2rtc 1.9.15, which holds 600 silent
connections of one address; MediaMTX 1.21.3 closes a silent or unpublished connection after 10 s
and caps no number. `GET /api` reports the listener as `"rtmp": {"listen": ...}`.

## `streams:` - the cameras

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `streams.<name>` | string or list of strings | | a name of 1 to 256 bytes (go2rtc's freedom, D136: `a/b`, `a b`, `x:y`, `ü`; no control character, `?`, `#` or `\`, no slash first or last, no `.` or `..` segment, nothing under `_publish`); 1 to 8 sources of at most 4096 bytes each | a stream and its sources, tried by what the reader can take ([SOURCES.md](SOURCES.md)). A stream with no source (go2rtc's `camera1:` with nothing after it, an empty list) is a stream of the one source `publisher:` ([SOURCES.md](SOURCES.md): a client publishes into it, D80; RTSP takes a client's publication, `rtsp.publish`, D182; the others are not wired yet); a source no driver takes is refused with the reason and the other streams start |

A stream's sources are its ways to get media, not a playlist: a reader is
given the first source whose codecs it takes, so a camera's H.265 and an
H.264 transcode of it in one stream let a browser that decodes H.265 have
the camera's own picture and one that does not have the transcode.

```yaml
streams:
  driveway: "rtsp://user:pass@192.168.1.101/Streaming/Channels/101"
  garden:
    - "rtsp://user:pass@192.168.1.100:554/stream1#timeout=15"
    - "ffmpeg:garden#video=h264"
    - "ffmpeg:garden#audio=opus"
  webcam: "http://192.168.1.50/mjpg/video.mjpg"
  garden_alias: "stream:garden?video"
```

## `publish:` - pushes to other servers

go2rtc's section: under a stream's name, the address it is pushed to, or a
list of them.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `publish.<name>` | string or list of strings | | a URL of at most 4096 bytes each; the stream's name as in `streams:` | pushes the stream to each address from the start, and starts it again whenever it ends ([ARCHITECTURE.md](ARCHITECTURE.md): 500 ms doubling to 30 s; 30 s to 10 min after refused credentials; 5 s to 1 min after a refused publication). A stream that does not exist is warned about and its pushes wait for it; an address nothing here pushes to is refused with its scheme named, and the others start |
| `publish.max_per_stream` | number | `8` | at least 1 | pushes of one stream, those added by the API included (oxrtc only) |
| `publish.max_total` | number | `64` | at least 1 | pushes of the server (oxrtc only) |

A stream named `max_per_stream` or `max_total` is still a stream: a text or a
list under that key is its addresses. A push is a consumer of its stream while
its destination takes it (it counts in `api.max_consumers_per_stream` and keeps
an on-demand camera running), and a destination that is down holds nothing.
The address holds a stream key: it is hidden in every listing, log line and
error ([THREAT_MODEL.md](THREAT_MODEL.md)), but it is in clear in this file.

**No protocol of this version takes a push yet**: every address is refused at
start with its scheme named, until the RTMP pusher (F10) is in.

```yaml
publish:
  max_total: 16
  driveway: "rtmp://a.rtmp.youtube.com/live2/xxxx-xxxx-xxxx-xxxx"
  garden:
    - "rtmps://live.example.net/app/your-stream-key"
```

## `preload:` - streams held from the start

go2rtc's section (1.9.11), read as it does: a stream's name and the query that
says which tracks are held. A camera that takes a long time to answer then has
its session open before the first viewer asks.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `preload.<name>` | string | empty (every track) | a stream's name of 1 to 128 bytes; a query of at most 256 bytes; at most 1024 entries | the query of `PUT /api/preload`: `video`, `audio`, `video=h264&audio=opus`; empty is video and audio, any codec. The hold is made once the servers are up, in the background; a stream that is not there yet or whose camera does not answer is asked again after 2 s, doubling to 60 s, until it holds (go2rtc asks once and logs the failure); a request for the same stream, or `DELETE /api/preload`, ends the asking |

`PUT /api/preload?src=<name>` and `DELETE` write the entry into this section
when `api.allow_config_write` is on and the server runs from a file, as
go2rtc's do (the query as Go encodes it, `audio=opus&video=`, every other line
of the file kept), so that the next start holds it again.

```yaml
preload:
  driveway:                      # video and audio, any codec
  garden: "video"                # the picture alone
  porch: "video=h264&audio=opus"
```

## `ffmpeg:` - FFmpeg and its templates

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `ffmpeg.bin` | path | `ffmpeg` | | the FFmpeg program; without it `$OXRTC_FFMPEG`, else `ffmpeg` from the `PATH` |
| `ffmpeg.max_processes` | count | `64` | 1 and up | FFmpeg processes at once, stills included; a source past it fails its start (`ffmpeg: 64 processes already running`, in its `error`) and is retried on its backoff. go2rtc has no bound |
| `ffmpeg.max_memory_mib` | MiB | `4096` | 1 and up | the address space of each FFmpeg, on Linux, where FFmpeg runs confined through `oxrtc-exec` |
| `ffmpeg.native_audio` | true/false | `true` | | a sound transcode of G.711 or L16 to Opus, G.711 or L16 is made inside oxrtc, with no FFmpeg; `false` runs FFmpeg for every `ffmpeg:` source |
| `ffmpeg.video_fallback` | true/false | `true` | | a camera's picture is encoded in H.264 for a viewer that cannot decode it: a WebRTC browser that offers no H.265, VP9 or AV1 it sends, an MSE page that lists none, one whose decoder does not take the camera's profile, and any reader of a Motion JPEG, MPEG-4 or MPEG-2 camera |
| `ffmpeg.h265_to_h264` | true/false | `true` | | the earlier name of `ffmpeg.video_fallback`, which wins when both are set |
| `ffmpeg.allow_files` | list of absolute paths | none | each one absolute | the absolute directories and files an `ffmpeg:` source may read, and `GET /api/ffmpeg/files` lists (media files three levels down, a link only when its target is under the same root); none by default: no file input and a `403` from that route; file only |
| `ffmpeg.allow_devices` | true/false | `false` | | whether `GET /api/ffmpeg/devices` lists the machine's cameras and microphones (and an `ffmpeg:` source may open one); off by default: a list of the hardware is not for every credential holder; file only |
| `ffmpeg.allow_screen` | true/false | `false` | | whether an `ffmpeg:` source may capture the screen (`ffmpeg:screen`, F16 FFIN7); off by default: a screen shows more than any camera; file only |
| `ffmpeg.allow_listen` | true/false | `false` | | whether an `ffmpeg:` input may open a listening socket (`udp://@:port`, a multicast join, `tcp://...?listen=1`, an SRT listener, an RTMP server, F16 FFIN8) instead of connecting out; off by default: a listener takes whatever any host sends it; file only |
| `ffmpeg.<name>` | string | the built-in table below | | an argument template a source names (`#video=<name>`, `#audio=<name>`, `#input=<name>`, `#raw=<name>`): a built-in name replaces go2rtc's template, a new name adds one. The arguments are split as a shell would split them and run with no shell; `{input}`, `{output}` and `{timeout}` are filled in |

go2rtc reads oxrtc's `max_processes`, `max_memory_mib` and
`native_audio` as templates nothing names, so a file that carries them still
runs there. Only the file names templates: a source names one, it never
brings its own arguments.

The built-in templates are go2rtc 1.9.15's, except that `rtsp` has no
`-fflags nobuffer` (it made every transcode wait for the camera's next
keyframe), and `global` is followed by ` -v error` (go2rtc's FFmpeg log level). An x264
encode whose templates name no thread count is given two (`-threads:v 2`):
the same quality for 38 to 43 % less CPU on a 1080p transcode (D49).

`timeout` is not an argument list but the value of `{timeout}` in the RTSP
input templates and in `hls` (as FFmpeg's `-rw_timeout`), in seconds; a source's
`#timeout=N` replaces it.

`hls` is oxrtc's, not go2rtc's (D223): the input template of an `ffmpeg:http(s)://` source whose path ends in
`.m3u8`, or that says `#input=hls`. It reads at the media's own pace (`-re`, D270): a live playlist hands over a whole
segment at once, which a WebRTC viewer drops most of, so the picture runs about three segments behind the newest one and
whole. `#input=http` reads as fast as the origin serves (nearer the live edge, in bursts). Against `http` it accepts a segment URL with no extension
(`-extension_picky 0`: token paths, `/segment/123`; FFmpeg 8.0.1 refuses them by default;
left out for an FFmpeg that has no such option, as 6.1.1, which has no such filter either) and gives up on a segment the
origin holds for longer than `timeout` (`-rw_timeout`: without it FFmpeg waits as long as the origin does, measured: no
picture for the rest of a 32 s run when the origin held one segment for 60 s). A
template of yours named `http` still wins for every http input, playlists included (go2rtc's rule); one named `hls` wins
for playlists. Like every http input it runs under `-protocol_whitelist http,https,tcp,tls,crypto` (D203): a playlist
cannot send FFmpeg to a local file or a socket.

| Template | Arguments |
|---|---|
| `global` | `-hide_banner` |
| `timeout` | `5` |
| `file` | `-re -i {input}` |
| `http` | `-fflags nobuffer -flags low_delay -i {input}` |
| `hls` | `-re -extension_picky 0 -rw_timeout {timeout} -fflags nobuffer -flags low_delay -i {input}` |
| `rtsp` | `-flags low_delay -timeout {timeout} -user_agent go2rtc/ffmpeg -rtsp_flags prefer_tcp -i {input}` |
| `rtsp/udp` | `-fflags nobuffer -flags low_delay -timeout {timeout} -user_agent go2rtc/ffmpeg -i {input}` |
| `output` | `-user_agent ffmpeg/go2rtc -rtsp_transport tcp -f rtsp {output}` |
| `output/mjpeg` | `-f mjpeg -` |
| `output/raw` | `-f yuv4mpegpipe -` |
| `output/aac` | `-f adts -` |
| `output/wav` | `-f wav -` |
| `h264` | `-c:v libx264 -g 50 -profile:v high -level:v 4.1 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p` |
| `h265` | `-c:v libx265 -g 50 -profile:v main -x265-params level=5.1:high-tier=0 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p` |
| `mjpeg` | `-c:v mjpeg` |
| `raw` | `-c:v rawvideo` |
| `raw/gray8` | `-c:v rawvideo -pix_fmt:v gray8` |
| `raw/yuv420p` | `-c:v rawvideo -pix_fmt:v yuv420p` |
| `raw/yuv422p` | `-c:v rawvideo -pix_fmt:v yuv422p` |
| `raw/yuv444p` | `-c:v rawvideo -pix_fmt:v yuv444p` |
| `opus` | `-c:a libopus -application:a lowdelay -min_comp 0` |
| `opus/16000` | `-c:a libopus -application:a lowdelay -min_comp 0 -ar:a 16000 -ac:a 1` |
| `pcmu` | `-c:a pcm_mulaw -ar:a 8000 -ac:a 1` |
| `pcmu/8000` | `-c:a pcm_mulaw -ar:a 8000 -ac:a 1` |
| `pcmu/16000` | `-c:a pcm_mulaw -ar:a 16000 -ac:a 1` |
| `pcmu/48000` | `-c:a pcm_mulaw -ar:a 48000 -ac:a 1` |
| `pcma` | `-c:a pcm_alaw -ar:a 8000 -ac:a 1` |
| `pcma/8000` | `-c:a pcm_alaw -ar:a 8000 -ac:a 1` |
| `pcma/16000` | `-c:a pcm_alaw -ar:a 16000 -ac:a 1` |
| `pcma/48000` | `-c:a pcm_alaw -ar:a 48000 -ac:a 1` |
| `aac` | `-c:a aac` |
| `aac/16000` | `-c:a aac -ar:a 16000 -ac:a 1` |
| `mp3` | `-c:a libmp3lame -q:a 8` |
| `pcm` | `-c:a pcm_s16be -ar:a 8000 -ac:a 1` |
| `pcm/8000` | `-c:a pcm_s16be -ar:a 8000 -ac:a 1` |
| `pcm/16000` | `-c:a pcm_s16be -ar:a 16000 -ac:a 1` |
| `pcm/48000` | `-c:a pcm_s16be -ar:a 48000 -ac:a 1` |
| `pcml` | `-c:a pcm_s16le -ar:a 8000 -ac:a 1` |
| `pcml/8000` | `-c:a pcm_s16le -ar:a 8000 -ac:a 1` |
| `pcml/16000` | `-c:a pcm_s16le -ar:a 16000 -ac:a 1` |
| `pcml/44100` | `-c:a pcm_s16le -ar:a 44100 -ac:a 1` |
| `h264/vaapi` | `-c:v h264_vaapi -g 50 -bf 0 -profile:v high -level:v 4.1 -sei:v 0` |
| `h265/vaapi` | `-c:v hevc_vaapi -g 50 -bf 0 -profile:v main -level:v 5.1 -sei:v 0` |
| `mjpeg/vaapi` | `-c:v mjpeg_vaapi` |
| `h264/v4l2m2m` | `-c:v h264_v4l2m2m -g 50 -bf 0` |
| `h265/v4l2m2m` | `-c:v hevc_v4l2m2m -g 50 -bf 0` |
| `h264/rkmpp` | `-c:v h264_rkmpp -g 50 -bf 0 -profile:v high -level:v 4.1` |
| `h265/rkmpp` | `-c:v hevc_rkmpp -g 50 -bf 0 -profile:v main -level:v 5.1` |
| `mjpeg/rkmpp` | `-c:v mjpeg_rkmpp` |
| `h264/cuda` | `-c:v h264_nvenc -g 50 -bf 0 -profile:v high -level:v auto -preset:v p2 -tune:v ll` |
| `h265/cuda` | `-c:v hevc_nvenc -g 50 -bf 0 -profile:v main -level:v auto` |
| `h264/dxva2` | `-c:v h264_qsv -g 50 -bf 0 -profile:v high -level:v 4.1 -async_depth:v 1` |
| `h265/dxva2` | `-c:v hevc_qsv -g 50 -bf 0 -profile:v main -level:v 5.1 -async_depth:v 1` |
| `mjpeg/dxva2` | `-c:v mjpeg_qsv` |
| `h264/videotoolbox` | `-c:v h264_videotoolbox -g 50 -bf 0 -profile:v high -level:v 4.1` |
| `h265/videotoolbox` | `-c:v hevc_videotoolbox -g 50 -bf 0 -profile:v main -level:v 5.1` |
| `h264/qsv` | `-c:v h264_qsv -g 50 -bf 0 -profile:v high -level:v 4.1 -async_depth:v 1` |
| `h265/qsv` | `-c:v hevc_qsv -g 50 -bf 0 -profile:v main -level:v 5.1 -async_depth:v 1` |
| `mjpeg/qsv` | `-c:v mjpeg_qsv` |
| `h264/amf` | `-c:v h264_amf -g 50 -bf 0 -profile:v high -level:v 4.1 -usage lowlatency` |
| `h265/amf` | `-c:v hevc_amf -g 50 -profile:v main -level:v 5.1 -usage lowlatency` |
| `h264/mf` | `-c:v h264_mf -g 50 -bf 0` |
| `h265/mf` | `-c:v hevc_mf -g 50 -bf 0` |

```yaml
ffmpeg:
  bin: "/usr/bin/ffmpeg"
  max_processes: 16
  h264: "-c:v libx264 -g 50 -preset:v superfast -tune:v zerolatency -pix_fmt:v yuv420p"
  low_delay_input: "-fflags nobuffer -flags low_delay -i {input}"
```

## `hls:` - HLS and DASH sessions

go2rtc has no such section (its session's 5 s keep-alive is a constant) and
reads a file that carries one unchanged.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `hls.max_sessions` | count | `64` | 1 and up | HLS and DASH sessions at once, every client together; one more `stream.m3u8`, `stream.mpd` or `hls` message is refused `503` |
| `hls.max_sessions_per_ip` | count | `16` | 1 and up | sessions one address holds |
| `hls.max_waiting` | count | `128` | 1 and up | requests waiting at once on every session (a blocking playlist reload, a part not complete yet, a first playlist) |
| `hls.max_waiting_per_ip` | count | `32` | 1 and up | the same from one address |
| `hls.max_wait_seconds` | seconds | `30` | 1 to 55 | the longest a request waits, whatever the segments' length (under the 60 s deadline of the slow routes) |
| `hls.idle_seconds` | seconds | `5` | 1 to 3600 | a session no request has touched for this long ends, or after three of its longest segments when that is longer |
| `hls.segment_ms` | milliseconds | `1000` | 200 to 10000 | how long a segment runs before the next keyframe closes it (MediaMTX's `hlsSegmentDuration`, also 1 s): a camera whose keyframes come every 6 s has 6 s segments whatever the key says, and a segment that meets no keyframe is cut at 30 s. Shorter segments start a player sooner and cost it more requests |
| `hls.part_ms` | milliseconds | `100` | 20 to 1000, at most `hls.segment_ms` | a part's target length (Low-Latency HLS; MediaMTX's `hlsPartDuration` is 200 ms, which with its hold-back played hls.js 0.5 s behind the camera against 0.29 s at 100 ms, D47): a part closes before the frame that would take it past this, and a frame longer than it is a part alone |
| `hls.segment_count` | count | `7` | 3 to 30 | segments a playlist lists at most (MediaMTX's `hlsSegmentCount`, 7: it takes 3 at least, 7 in its Low-Latency variant), also bounded by the session's share of `api.output_memory`, which drops the oldest first, two being kept whatever the share |

```yaml
hls:
  max_sessions: 16
  max_sessions_per_ip: 4
  idle_seconds: 10
  segment_ms: 2000               # longer segments, fewer requests
  part_ms: 200
  segment_count: 5
```

## `record:` - recording to disk

go2rtc 1.9.15 has no recorder; MediaMTX 1.21.3 has the same settings on each
path (`record`, `recordPath`, `recordFormat`, `recordPartDuration`,
`recordMaxPartSize`, `recordSegmentDuration`, `recordDeleteAfter`). Nothing is
recorded unless `record.enabled` is `true`, and then only the streams
`record.streams` names. A recorder is a consumer of its stream (listed in
`/api/streams` with the remote `record`): it holds an on-demand source open,
and a stream made only from other streams of this server is left out of `*`
(it would be recorded twice). A recorder that falls behind loses frames,
counted, and resumes at a keyframe; it never costs memory without bound.
The server records fragmented MP4 (`record.format: fmp4`, F19W2, D206) or
MPEG-TS (`record.format: mpegts`, F19W3, D249) as files: a segment is one file, named by `record.path` at the wall time of its first
sample, made when its first part is written and never overwriting a file of the
same name (the name moves on by a microsecond, or a second where the template
has no `%f`); a fragmented MP4 header carries the run and the segment's number
as MediaMTX's does and the duration once the segment is complete. An MPEG-TS
segment (`.ts`) starts with the program tables and a keyframe, so it plays alone
(FFmpeg, VLC, a browser through hls.js), and the segments of one run are one
stream (times and continuity counters go on), so they can be put end to end
(`ffmpeg -i "concat:a.ts|b.ts"`). It takes H.264, H.265, AAC and Opus; another
track (G.711, Motion JPEG) is left out, named once in the log, and a stream with
none of these is not recorded (state `unsupported`). A bad `record.path`
(no `%path`, no time, a root that is not a directory) stops the server at start,
naming the key. The `record.*`
keys are read at start: a change in the file is reported as pending a restart.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `record.enabled` | boolean | `false` | `true` or `false` | master switch: nothing is recorded to disk unless it is `true` |
| `record.streams` | name, list or map | none | each entry a stream name, a `~regular expression` (at most 64, 1024 bytes each, one MiB compiled) or `*`; 1024 entries at most | which streams are recorded: a list, or a map that gives an entry its own keys (`false` leaves a stream out of `*`); an entry is a stream name, a `~regular expression` (MediaMTX's, unanchored) or `*`. An exact name wins over a pattern and a pattern (tried in the byte order of its text) over `*`; a map entry takes any key below except `enabled`, `max_total_mib`, `min_free_mib` and `max_streams` |
| `record.path` | text | `./recordings/%path/%Y-%m-%d_%H-%M-%S-%f_%z` | at most 512 bytes | where a segment goes, MediaMTX's template (`%path` is the stream, the rest is strftime's, `%f` microseconds, `%s` seconds since 1970) with `.mp4` or `.ts` added, so that either server reads the other's tree |
| `record.format` | `fmp4` or `mpegts` | `fmp4` | `fmp4` or `mpegts` | the container of the segments: fragmented MP4 or MPEG-TS |
| `record.part_ms` | milliseconds | `1000` | 100 to 10000 | how often a part is closed and appended to the file: what a crash can lose |
| `record.max_part_mib` | MiB | `32` | 1 to 32 | the most memory one recorder's open part takes; a part is closed before it would pass it |
| `record.segment_seconds` | seconds | `600` | 10 to 86400 | how long a segment is: it is cut at the first keyframe once it holds this much |
| `record.delete_after_seconds` | seconds | `0` | 0 to 31536000, 0 or at least `record.segment_seconds` | how long a recording is kept, measured from the END of a segment; `0` keeps it, otherwise at least `record.segment_seconds` (MediaMTX counts from the start of a segment, so footage inside the window can go) |
| `record.max_stream_mib` | MiB | `0` | 0 to 16777216 | what one stream's recordings may take, oldest first; `0` for no bound |
| `record.max_total_mib` | MiB | `0` | 0 to 16777216 | what every stream's recordings may take together, oldest first; `0` for no bound |
| `record.min_free_mib` | MiB | `2048` | 0 to 1048576 | the free space the volume of the recordings keeps: the oldest segments go first, and the recorders pause when nothing is left to delete |
| `record.max_streams` | count | `64` | 1 to 1024 | recorders at once; a stream past it is not recorded and its state says so |
| `record.fsync` | `none`, `part` or `segment` | `none` | `none`, `part` or `segment` | durability beyond the operating system's: flushed to the disk after every part, after every segment, or left to the system |
| `record.want` | query | none | go2rtc's track query: `video`, `audio`, `video=h264&audio=aac` | the tracks recorded, as go2rtc's `video&audio` query reads them (empty: all of them); what the camera sends is written, never transcoded |

```yaml
record:
  enabled: true
  segment_seconds: 300
  delete_after_seconds: 604800     # a week, counted from the end of a segment
  streams:
    front_door:                    # its own settings
      part_ms: 500
    '~^yard_\d+$':                 # every stream whose name matches
    '*':                           # and every other with a camera of its own
    garage: false                  # except this one
```

## `talk:` - two-way audio

Sound sent to a camera's speaker (an RTSP backchannel; the vendor speakers and
the sources of sound come with the next steps of F12, D66). go2rtc has no such
section: its playback and microphone lines are not bounded (no duration, no
queue bound, one per camera) and it reads a file that carries one unchanged.
MediaMTX has no two-way audio.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `talk.max_lines` | count | `8` | 0 to 64 | lines open at once, every speaker together; one more is refused; `0` turns talk off |
| `talk.queue_kib` | KiB | `64` | 1 to 4096 | what one line's queue holds, on each side of the converter; past it the line loses its oldest frames, which it counts, and its sender is never made to wait |
| `talk.queue_ms` | milliseconds | `500` | 1 to 10000 | how long a frame may wait in a line: older sound is dropped, not played late |
| `talk.max_live_seconds` | seconds | `1800` | 1 to 86400 | how long a line that someone speaks into (a microphone) lasts |
| `talk.max_play_seconds` | seconds | `3600` | 1 to 86400 | how long a file, a live stream or a text played on a camera lasts |
| `talk.idle_seconds` | seconds | `20` | 1 to 86400 | a line with no frame for this long closes its speaker's session; the next frame opens it again (a muted page keeps its line) |
| `talk.open_timeout_seconds` | seconds | `10` | 1 to 60 | how long a probe of a camera's speaker or an open of its session may take before it is abandoned |
| `talk.probe_cache_seconds` | seconds | `60` | 1 to 86400 | how long what a speaker takes is remembered |
| `talk.negative_cache_seconds` | seconds | `600` | 1 to 86400 | how long "this camera has no speaker" is remembered, so that it is not asked again at every request (go2rtc asks every time) |
| `talk.takeover` | string | `replace` | `replace`, `refuse` | what a newer line does to an older one on the same speaker: `replace` ends the older (go2rtc's play stops the previous playback), `refuse` answers the newer `busy` |
| `talk.media_dirs` | list of paths | none | absolute | the absolute directories a `file=` or a bare path may be played from on a camera (`POST /api/ffmpeg`, `POST /api/streams?dst=`), canonicalised so that no link or `..` leaves them; none by default: a local path is refused `403` naming this key, where go2rtc reads any file of the host; file only |
| `talk.allow_urls` | true/false | `true` | | a request may play an `http`, `https`, `rtsp` or `rtsps` address on a camera; no other protocol is ever played (FFmpeg is run with a protocol whitelist); `false` refuses them `403` |
| `talk.allow_private_urls` | true/false | `true` | | such an address may be a loopback, private, link-local or cloud-metadata one (Home Assistant's text to speech proxy and a NAS are private addresses); `false` refuses them `403`, for an API that anyone reaches |
| `talk.go2rtc_input_policy` | true/false | `false` | | read any local path a request names, as go2rtc does; unsafe: every credential holder of the API then reads the files of this host through FFmpeg; file only |
| `talk.enabled` | true/false | `true` | | installs the sound adapter (F12A2, D207): any sound a microphone, a file or a voice sends is turned into what the speaker takes, in process (Opus, G.711, L16, G.722, G.726). `false` leaves only the inputs already in the speaker's own format, which is all go2rtc does (it converts nothing) |
| `talk.max_lead_ms` | milliseconds | `200` | 0 to 2000 | how far ahead of real time a packet may be sent to a speaker: a file decoded faster than real time is held to the speaker's pace with this much in hand against the network's jitter; a live microphone is never delayed by it |
| `talk.volume_percent` | percent | `100` | 0 to 400 | the gain applied to the sound sent to a speaker (saturating, never wrapping); `0` is mute; `100` leaves the sound bit for bit as it was |
| `talk.max_per_ip` | count | `2` | 1 to 16 | lines one address's pages may hold open at once with their microphones (an IPv6 address counts for its `/64`); a page past it is told `unavailable` and its sound is dropped. A line counts from its first packet to its end, so a page that never speaks counts nothing; the page reads `unavailable: too many microphones from your address (talk.max_per_ip 2)` in a `talk` message of `/api/ws`. go2rtc has no such bound (F12B2) |
| `talk.tts` | map | none |  | how a phrase is spoken on a camera (`text=` of `POST /api/ffmpeg`, `ffmpeg:tts?text=`): every key is the file's, a request chooses the text, the voice and the language only (oxrtc only, F12C3, D262; go2rtc has `text=` with `flite` alone and no setting, MediaMTX has no speech) |
| `talk.tts.engine` | string | unset | `flite`, `http` | the engine: FFmpeg's `flite` filter or the HTTP engine of `talk.tts.url`; unset, `flite` when this FFmpeg has it, else `http` when a URL is set, else `500` saying which key to set |
| `talk.tts.url` | string | none | `http://`, `https://` | the HTTP engine's address, `{text}`, `{voice}` and `{lang}` percent-encoded into its path or query (never its host); redirects are not followed; a placeholder in the host, a user or password in it and a space are refused at start; 15 s and 8 MiB per phrase |
| `talk.tts.method` | string | unset | `GET`, `POST` | the HTTP engine's method: `GET`, or `POST` when there is a body |
| `talk.tts.body` | string | none | JSON | the JSON body of a `POST`, `{text}`, `{voice}` and `{lang}` as the content of its strings; sent as `application/json` unless the headers say otherwise |
| `talk.tts.headers` | map | none |  | headers sent to the HTTP engine (an API key or a bearer token among them; `${VAR}` reads it from the environment); never logged |
| `talk.tts.headers.<name>` | string | none |  | the value of one header, with no control character |
| `talk.tts.response_url` | string | none | field name | for an engine that answers with the address of the audio (Home Assistant's `/api/tts_get_url`): the field of its JSON answer that holds it; the headers go with that request only to the same server |
| `talk.tts.voice` | string | none | a token | the voice of a request that names none (`flite`: awb, kal, kal16, rms, slt; unset, FFmpeg's own, as go2rtc) |
| `talk.tts.lang` | string | none | a language tag | the language of a request that names none, for the HTTP engine's `{lang}` (`flite` speaks English only) |

```yaml
talk:
  max_lines: 4
  idle_seconds: 30
  takeover: refuse
```

Speech with an HTTP engine (more in `docs/examples/talk-tts.yaml`):

```yaml
talk:
  tts:
    url: http://127.0.0.1:5002/api/tts?text={text}&voice={voice}
    voice: en_US-lessac-medium
```

## `onvif:` - oxrtc as an ONVIF device

oxrtc answers ONVIF on `/onvif/` (F18, D199): the Device service in this release, Media, Events and PTZ in the
steps that follow ([API.md](API.md), "ONVIF device"). The routes are **outside the API's credential** - an ONVIF
client sends WS-Security or HTTP Digest, never the API's Bearer or Basic - and carry their own: `onvif.username` and
`onvif.password`, else `api.username` and `api.password`. go2rtc's `/onvif/` sits behind the API's middleware (an
ONVIF client cannot reach it once `api.username` is set, except from loopback, which it trusts) and answers its
`Host` header as its serial number; MediaMTX has no ONVIF. The camera side (`onvif://` sources) is
`onvif.client.*`, added by its own step.

With no credential at all the device is served only when the API is open (`api.allow_unauthenticated`); behind an
API that has a credential it is never served open: `onvif.enabled: true` then stops the start, and an unset key
serves nothing and says why.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `onvif.enabled` | true/false | `true` |  | the device on `/onvif/` of `api.listen`, outside the API's credential and with its own; unset serves it when a credential guards it (`onvif.username`, else `api.username`), `true` refuses to start without one unless `api.allow_unauthenticated` is on, `false` serves nothing (go2rtc's `/onvif/` is behind the API's middleware and trusts loopback) |
| `onvif.listen` | address | none | an address | the device on a port of its own too (64 connections, 16 per address, 5 s for a request's head, 20 s for a request), so that a camera network reaches it and not the API; empty: none |
| `onvif.username` | string | none | with `onvif.password`; both or neither, no `:` | the device's user name (WS-Security, HTTP Digest, Basic); unset: `api.username` |
| `onvif.password` | string | none | with `onvif.username` | the device's password; unset: `api.password` |
| `onvif.allow_password_text` | true/false | `true` |  | WS-Security `PasswordText` is accepted (some clients send nothing else); the check is the same constant-time one as the digest's |
| `onvif.manufacturer` | string | `oxrtc` | up to 256 characters | what `GetDeviceInformation` says is the maker |
| `onvif.model` | string | `oxrtc` | up to 256 characters | its model |
| `onvif.serial` | string | none | up to 256 characters | its serial number; unset: derived from the host's name and the configuration path, so that it does not change when the address does (go2rtc answers its `Host` header: `127.0.0.1:1984`, and Home Assistant's unique id follows it) |
| `onvif.name` | string | `oxrtc` | up to 256 characters | the `onvif://www.onvif.org/name/` scope and the hostname |
| `onvif.location` | string | none | up to 256 characters | the `onvif://www.onvif.org/location/` scope |
| `onvif.host` | string | none | up to 256 characters | the host (and port) the services are advertised under, instead of the `Host` the caller used (behind a proxy, or a name the cameras' network knows) |
| `onvif.scopes` | list of strings | none | 32 at most, 256 characters each | scopes added to the device's own, as `onvif://...` URIs (at most 32 of at most 256 characters) |

```yaml
onvif:
  username: cameras
  password: change-me
  listen: ":8081"       # the cameras' network reaches the device, not the API
  name: Front door
```

## `always_available:` - a slate for a stream whose source is away

A stream listed here never goes dark: while its source is connecting for the first reader,
has dropped, has stalled or is refused, the stream carries a generated picture (and sound
when it has any) in the shape the source had, and goes back to the source at its first
keyframe, without any reader reconnecting (F24; [ARCHITECTURE.md](ARCHITECTURE.md), "Gap
filler"). A stream that is not listed behaves exactly as before. go2rtc 1.9.15 has nothing
of the kind (the picture freezes, then the stream ends); MediaMTX 1.21.3 has it per path
(`alwaysAvailable`, `alwaysAvailableTracks`, `alwaysAvailableFile`, `alwaysAvailableRecorded`),
refused on a regular-expression path and with `sourceOnDemand`. Here a stream is selected by
name, by `*`, and (once the regular-expression paths of the later steps land) by `~pattern`,
and an on-demand source is fine: `hold` is the explicit choice to keep a source connected with
no reader.

`streams` takes a name, a list of names, or a map of names to the overrides of that stream
(the map's value may be empty). The other keys of the section are what every listed stream
starts from; a map entry may set any of them for its own stream, except `streams` and
`max_active`. An exact name wins over `*`, and an entry that names `tracks`, `file` or `image`
replaces all three of the section's (they are one choice: `file` is exclusive with `tracks`,
and `image` with both, as in MediaMTX). An error names the key and never the value:
`invalid configuration: always_available.after_ms: expected a whole number from 0 to 600000`.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `always_available.streams` | name, list or map | none | each a stream name (the rule of every stream: 1 to 256 bytes), `*` or a `~pattern`; 4096 entries at most | which streams have a slate; `streams: "*"` is every stream no entry names, `streams: [garden, porch]` two, and `streams: {garden: {text: BACK SOON}}` one with its own keys. Empty (the default) is off for every stream. A `~pattern` is read by the matcher of the `paths:` table (Go's syntax, bounded, matched anywhere in the name; MediaMTX's regular-expression path): an exact name wins over a pattern, the first pattern in file order that matches wins over `*`. A pattern that does not compile is refused with the reason and never its text |
| `always_available.max_active` | count | `64` | 1 to 1024 | slates generated at once; a stream past it behaves as before and says so once |
| `always_available.after_ms` | milliseconds | `500` | 0 to 600000 | a source that was delivering and went away: how long before the slate |
| `always_available.connect_ms` | milliseconds | `2000` | 0 to 600000 | a source being connected for a reader that has no picture yet: how long before the slate (`0` is at once, MediaMTX's behaviour) |
| `always_available.quiet_ms` | milliseconds | derived | 500 to 600000 | a live source silent this long is away; by default four times its longest gap, 2 s at least and never past the stall timeout |
| `always_available.min_ms` | milliseconds | `1000` | 0 to 600000 | the shortest slate, so that a flapping source does not flash |
| `always_available.hold` | true/false | `false` | | keep the source connected with no reader, as MediaMTX always does; the slate itself is generated only while someone reads |
| `always_available.recorded` | true/false | `false` | | whether the recorder records the slate (MediaMTX's `alwaysAvailableRecorded`; its default there is yes, here the recording stays the camera's) |
| `always_available.tracks` | list | none | 1 to 8 tracks, at most one video: `h264`, `h265`, `jpeg`, `av1`, `vp9`, `opus`, `aac`, `pcma`, `pcmu`, `l16` | fixes the slate's shape (MediaMTX's `alwaysAvailableTracks`); without it the shape follows the source. A track is a name, or a map of `codec`, `sample_rate`, `channels` and `mu_law`; `aac` and `l16` need `sample_rate` (22050 and 8000 or more) and `channels`, `pcma` and `pcmu` default to 8000 Hz and 1 channel, `opus` takes neither (48000 Hz, 2 channels). MediaMTX's spellings are read: `H264`, `MPEG4Audio`, `LPCM`, and `G711` with `muLaw: true` for mu-law, with `sampleRate` and `channelCount` |
| `always_available.codec` | text | `same` | `same`, `h264`, `h265`, `jpeg` | the video codec of a slate whose source's codec cannot be made; `same` is the source's |
| `always_available.width` | pixels | `1280` | 16 to 8192 | the picture's width when the source's is not known |
| `always_available.height` | pixels | `720` | 16 to 4320 | the picture's height when the source's is not known |
| `always_available.fps` | pictures a second | derived | 1 to 30 | the slate's picture rate (10 when left out, 1 for JPEG) |
| `always_available.text` | text or map | built-in | 256 bytes a text; the keys `connecting`, `offline`, `refused`, `failed`, `forced` | what the slate says: one text for every cause, or one per cause (`offline` is a source that went away; an error text of the source never goes on the picture). A stream with no text says `STREAM IS OFFLINE`; the letters the font has are printable ASCII and Latin-1, anything else shows as `?` |
| `always_available.clock` | true/false | `true` | | a second line with the time the source has been away, updated each second |
| `always_available.background` | colour | `#202020` | `#rrggbb`, quoted | the picture's background |
| `always_available.foreground` | colour | `#e0e0e0` | `#rrggbb`, quoted | the text's colour |
| `always_available.file` | path | none | a progressive or fragmented MP4 or MOV of at most 64 MiB; the configuration file only, never the API | the operator's own segment, played in a loop (MediaMTX's `alwaysAvailableFile`); read once when the server starts and again at a restart, a file that is missing, empty, too large or not a file stops the start naming this key. **Not played yet (F24 G6): a stream that asks for it has no slate, said once in the log** |
| `always_available.image` | path | none | JPEG, PNG or any still FFmpeg reads, at most 16 MiB; the configuration file only | a still as the slate, encoded once at the start; exclusive with `tracks` and `file`. **Not shown yet (F24 G7): a stream that asks for it has no slate, said once in the log** |

MediaMTX's four path keys map one to one: `alwaysAvailable: yes` is an entry of `streams`,
`alwaysAvailableTracks` is `tracks` (its own spellings are read as they are), `alwaysAvailableFile` is
`file`, `alwaysAvailableRecorded` is `recorded`. `PATCH /api/config` cannot change `file` or
`image` (a file that the server reads from the disk at the start is for the operator to name,
never for a client of the API; `POST /api/config` is held to the same rule).

```yaml
always_available:
  after_ms: 500
  text:
    offline: "CAMERA OFFLINE"
    forced: "BACK AT 5"
  streams:
    "*":
    garden:
      hold: true
    porch:
      tracks: [h264, {codec: aac, sample_rate: 48000, channels: 2}]
```

## `hass:` - Home Assistant

The Home Assistant instance the `hass:` sources talk to, and the bounds of the
client ([SOURCES.md](SOURCES.md) has the spellings). go2rtc 1.9.15 reads only
`hass: {config: <Home Assistant config directory>}` (read here as it is) and
its client has no timeout, no ping, no TLS and one connection per request;
MediaMTX 1.21.3 has nothing of the kind. Here one connection per instance is
shared by every source, opened with the first and closed 30 seconds after the
last, over `ws://` and `wss://` (the certificate is checked unless the file or
the source says otherwise). A wrong token is never a storm: Home Assistant bans
an address after wrong logins (`http: ip_ban_enabled`, after its own
`login_attempts_threshold`), so a refused token backs off slowly and is sent
`hass.auth_attempts` times (3) at most until the token changes (a rotated
`hass.token_file`, an edited source). An error names the key and
never its value; the token is never printed, logged or listed.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `hass.config` | path | none | a directory | Home Assistant's configuration directory (go2rtc's own key): where the camera files are read from. `hass:<name>` is served from them first (title, entity id, names, unique id, entry id; and, for the cameras written in the `camera:` keys of `configuration.yaml` and what it includes, their name or entity id, [D228](DECISIONS.md)), the live API only for what they cannot serve; they are read again when one changes, with no restart ([D184](DECISIONS.md)) |
| `hass.url` | string | none | `http://` or `https://`, no user, query or fragment | the instance a `hass:<camera>` source talks to; `https://` is `wss://` to `/api/websocket` |
| `hass.token` | string | none | up to 4096 characters | a long-lived access token (Home Assistant profile, "Long-lived access tokens"); sent only to the host of `hass.url`, a `hass://` source of another host brings its own `token=` |
| `hass.token_file` | path | none | a plain file of at most 4096 bytes | the token read from a file at each connection (a Docker or Kubernetes secret, rotated without a restart), so that the configuration holds none; excludes `hass.token`; on Unix a file readable by group or others is warned about once |
| `hass.supervisor` | bool | `false` | `true`, `false` | `hass:<camera>` goes through the Supervisor's proxy (`ws://supervisor/core/websocket`) with the add-on's `SUPERVISOR_TOKEN` (or `hass.token`); excludes `hass.url`; with no `hass.url` and `SUPERVISOR_TOKEN` set it is on by itself, `false` turns the proxy off altogether; the add-on's own interface and ingress path are not this key's |
| `hass.supervisor_url` | string | `http://supervisor` | `http://` or `https://`, no user, query or fragment | where the Supervisor is, for tests and unusual networks; only this key moves it, never a source |
| `hass.verify` | bool | `true` | `true`, `false` | check the certificate of an `https://` instance; `false` takes any certificate and warns at every connection; a source's `#insecure` turns the check off for that source alone |
| `hass.ca_file` | path | none | a PEM file | certificates trusted besides the system's (Home Assistant's own self-signed `http: ssl_certificate`, or a private authority) |
| `hass.mode` | string | `auto` | `auto`, `webrtc`, `hls`, `mjpeg`, `snapshot` | how a camera is fetched when the source has no `#mode=` |
| `hass.refresh_s` | seconds | `60` | 1 to 86400 | how often Home Assistant's files (`hass.config`) and the camera listing are looked at again: a stat of three files and of each YAML file the last reading opened, a reading only when one changed; a source also looks at each dial, so a changed address never waits for this |
| `hass.auth_attempts` | count | `3` | 1 to 10 | how many times a token Home Assistant refused (`auth_invalid`, or a 403 from its ban) is sent again before it is held back until the token changes (a rotated `hass.token_file`, an edited source); set it under your `login_attempts_threshold` (1 where Home Assistant bans at the first wrong login) |
| `hass.max_connections` | count | `4` | 1 to 64 | Home Assistant instances connected at once, one connection each |
| `hass.max_sessions` | count | `16` | 1 to 256 | WebRTC sessions through Home Assistant at once, every source together |
| `hass.connect_timeout_ms` | milliseconds | `10000` | 1 to 120000 | the connect, the TLS handshake, the upgrade and the login together |
| `hass.command_timeout_ms` | milliseconds | `15000` | 1 to 120000 | how long a command waits for its answer |
| `hass.max_message_mib` | MiB | `16` | 1 to 256 | the largest message taken from Home Assistant; a larger one ends the connection |
| `hass.entities` | map | empty | up to 512 names | a camera's name and the source that serves it (each a valid source, at most 4096 characters, never itself a `hass:` source): your own table, searched before Home Assistant's files, so `hass:<name>` works with no `hass.config` at all; a name written twice, or a source that is not valid, stops the start naming the key |

The client also holds bounds that are not keys: 64 commands in flight and 16
subscriptions on a connection, a ping every 30 seconds on a quiet connection
and the connection ended when its pong is 10 seconds late.

```yaml
hass:
  url: http://homeassistant.local:8123
  token_file: /run/secrets/ha_token
  max_connections: 2
streams:
  porch: hass:camera.porch
```

## `hooks:` - web hooks

go2rtc has no such section. MediaMTX runs a command per event (`runOnRead` and twelve others); oxrtc never runs a command, so a hook is a web request, signed, retried and bounded (`docs/HOOKS.md` is the page for the events, the envelope and the delivery). A file with no `hooks:` section sends nothing, and the API cannot change the section (a `PUT /api/config` that does is refused `403`, as for `ffmpeg:`).

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `hooks.server_name` | text | `oxrtc` | 1 to 64 printable characters | what the envelope's `server.name` says |
| `hooks.keepalive_seconds` | seconds | `0` | 0 (off), or 5 to 86400 | a `server.keepalive` event every this many seconds, so that a receiver can tell the sender is alive |
| `hooks.unwatched_seconds` | seconds | `0` | 0 to 86400 | a stream nobody has read for this long sends `stream.unwatched`; 0 turns it off |
| `hooks.source_failed_after` | count | `3` | 1 to 100 | consecutive failed connection attempts of a source before it sends `source.failed` |
| `hooks.reader_kinds` | list | absent | a list of the kinds | which kinds of consumer are readers (`reader.started` and `reader.stopped`); by default every kind |
| `hooks.shutdown_flush_ms` | milliseconds | `2000` | 0 to 10000 | how long a stop waits for the queued events to be sent; what is left is dropped and counted |
| `hooks.max_in_flight` | count | `32` | 1 to 1024 | requests in flight at once, every endpoint together, shared between them so that a hung receiver holds only its own |
| `hooks.allow_self` | boolean | `false` | `true` or `false` | lets an endpoint call one of this server's own listeners; refused by default because its events would cause themselves |
| `hooks.endpoints` | map | absent | at most 32 endpoints | the places events are sent to, by name (letters, digits, `-` and `_`, at most 64 bytes); the name is what the API and the log show |
| `hooks.endpoints.<name>.url` | address | absent | an `http` or `https` address | where the request goes: an `http://` or `https://` address, a secret whatever it holds (the log and the API show its scheme, host and port only); `{name}` variables are allowed after the host, never in the scheme, host or port |
| `hooks.endpoints.<name>.method` | word | `POST` | POST, PUT, PATCH or GET | the request's verb; a `GET` carries no body, the event is in the template's variables |
| `hooks.endpoints.<name>.events` | list of names | absent | up to 64 entries | the events the endpoint receives: catalogue names or globs (`reader.*`, `*`); a name no event has is refused; by default every event but `server.keepalive` and `stream.unwatched` |
| `hooks.endpoints.<name>.streams` | list of names | absent | up to 64 entries, an expression of at most 256 bytes | the streams the endpoint is about: an exact name, a `*` glob or a `~expression` (the same patterns as everywhere, its groups are `{g1}` to `{g9}`); by default any |
| `hooks.endpoints.<name>.body` | word | absent | json, form, none or template | the body: `json` (the signed envelope), `form` (its fields), `none`, or `template` with `body_template`; `none` for a `GET`, `json` otherwise |
| `hooks.endpoints.<name>.body_template` | text | absent | at most 4096 bytes | the body as the operator writes it, with `{event}`, `{stream}` and the other variables, escaped for the `content_type` (JSON, form or text) |
| `hooks.endpoints.<name>.content_type` | media type | absent | `type/subtype` | the body's `Content-Type`; by default the one of the body |
| `hooks.endpoints.<name>.headers` | map | absent | at most 16 headers, with `headers_env` | extra headers by name; a value is a template and holds no credential (a credential comes from `headers_env`) |
| `hooks.endpoints.<name>.headers.<header>` | text | absent | 1 to 1024 bytes | the value of one header, a template of at most 1024 bytes with no control character |
| `hooks.endpoints.<name>.headers_env` | map | absent | at most 16 headers, with `headers` | headers whose value is read from an environment variable at load, so that the file holds none |
| `hooks.endpoints.<name>.headers_env.<header>` | text | absent | letters, digits and `_` | the name of the environment variable that holds one header's value; a missing or empty variable is refused at load, naming the variable |
| `hooks.endpoints.<name>.secret_env` | text | absent | letters, digits and `_` | the name of the environment variable that holds the signing secret (`whsec_` and base64, or any text of 16 bytes or more); the request carries the Standard Webhooks signature headers |
| `hooks.endpoints.<name>.secret_env_next` | text | absent | letters, digits and `_` | the next secret during a rotation: the request is signed with both, so that a receiver can switch when it likes |
| `hooks.endpoints.<name>.timeout_ms` | milliseconds | `5000` | 100 to 60000 | the whole request's deadline, from the connection to the last byte of the answer |
| `hooks.endpoints.<name>.connect_timeout_ms` | milliseconds | `2000` | 100 to 30000 | the connection's deadline; at most `timeout_ms` |
| `hooks.endpoints.<name>.retries` | count | `4` | 0 to 10 | attempts after the first, with a growing wait between them |
| `hooks.endpoints.<name>.retry_max_ms` | milliseconds | `60000` | 100 to 600000 | the longest wait between two attempts |
| `hooks.endpoints.<name>.retry_window_seconds` | seconds | `300` | 1 to 86400 | an event still undelivered after this long is dropped as expired, whatever retries are left |
| `hooks.endpoints.<name>.concurrency` | count | `4` | 1 to 64 | requests of this endpoint in flight at once |
| `hooks.endpoints.<name>.ordered` | boolean | `true` | `true` or `false` | the events of one stream are delivered in order, one request at a time |
| `hooks.endpoints.<name>.queue` | count | `256` | 1 to 65536 | events waiting for this endpoint at most |
| `hooks.endpoints.<name>.on_full` | word | `drop_oldest` | drop_oldest or drop_new | what a full queue does: drop the oldest event (the newest state matters) or the new one |
| `hooks.endpoints.<name>.rate_per_second` | count | `50` | 1 to 10000 | requests per second to this endpoint, with a burst of twice that |
| `hooks.endpoints.<name>.batch` | map | absent | `max`, `wait_ms` | several events in one request, as a JSON array of envelopes; needs `body: json` |
| `hooks.endpoints.<name>.batch.max` | count | `50` | 1 to 1000 | events in one request at most |
| `hooks.endpoints.<name>.batch.wait_ms` | milliseconds | `200` | 10 to 60000 | how long the first event of a request waits for company |
| `hooks.endpoints.<name>.tls` | map | absent | `ca_file`, `pin_sha256`, `insecure` | how an `https` address is verified; by default against the system's roots |
| `hooks.endpoints.<name>.tls.ca_file` | path | absent | an existing file | a private authority's certificate, in PEM, trusted in addition to the system's roots |
| `hooks.endpoints.<name>.tls.pin_sha256` | hex | absent | 32 bytes | the SHA-256 of the server's certificate, in hex with or without colons; any other certificate is refused |
| `hooks.endpoints.<name>.tls.insecure` | boolean | `false` | `true` or `false` | no verification at all, which a warning at start says; excludes `ca_file` and `pin_sha256` |
| `hooks.streams` | map | absent | at most 256 rules with the endpoints | MediaMTX's per-stream hooks as web hooks: under a stream's name, a hook's name and the address (or a list of addresses) it calls |
| `hooks.streams.<name>.on_init` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when the stream is configured, at start or by a change of the file, with `stream.created` as the event |
| `hooks.streams.<name>.on_available` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when the stream has a source delivering (MediaMTX's `runOnAvailable`, once `runOnReady`), with `stream.available` as the event |
| `hooks.streams.<name>.on_ready` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called MediaMTX's deprecated name of `on_available`, with `stream.available` as the event |
| `hooks.streams.<name>.on_unavailable` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when the stream's source is gone (MediaMTX's `runOnUnavailable`, once `runOnNotReady`), with `stream.unavailable` as the event |
| `hooks.streams.<name>.on_not_ready` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called MediaMTX's deprecated name of `on_unavailable`, with `stream.unavailable` as the event |
| `hooks.streams.<name>.on_online` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when the stream goes online, with `stream.online` as the event |
| `hooks.streams.<name>.on_offline` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when the stream goes offline, with `stream.offline` as the event |
| `hooks.streams.<name>.on_read` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when a reader starts reading the stream, with `reader.started` as the event |
| `hooks.streams.<name>.on_unread` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when a reader stops reading it, with `reader.stopped` as the event |
| `hooks.streams.<name>.on_record_segment_create` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when a recording segment of the stream is created, with `record.segment.created` as the event |
| `hooks.streams.<name>.on_record_segment_complete` | address or list | absent | an `http` or `https` address, at most 8 | the address (or a list of addresses) called when a recording segment of the stream is complete, with `record.segment.completed` as the event |

```yaml
hooks:
  keepalive_seconds: 60
  endpoints:
    nvr:
      url: http://nvr.lan:7998/hooks/oxrtc        # a secret: never shown in full
      events: ["stream.*", "reader.*", "record.segment.completed"]
      streams: ["cam*", "~^door(\\d+)$"]
      secret_env: NVR_HOOK_SECRET                 # whsec_<base64>, from the environment
      headers_env: {Authorization: NVR_HOOK_AUTH}
      retries: 6
      batch: {max: 20, wait_ms: 500}
  streams:                                        # MediaMTX's hooks, as web addresses
    cam1:
      on_available: http://hass.lan:8123/api/webhook/cam1-up
      on_unavailable: http://hass.lan:8123/api/webhook/cam1-down
      on_read: http://x/webhook?path=$MTX_PATH&reader=$MTX_READER_TYPE
```

Every error names the key and never the value: the address, a header and a secret are credentials. A `curl` or `wget` line that only calls an address (`runOnRead: curl http://...`, MediaMTX's own) is sent as the request it describes (`docs/HOOKS.md`, "MediaMTX's command lines"); any other command is refused with the first word of it and what to write instead, and `on_demand` and `on_undemand` (which start and stop a source) are not notifications: write an endpoint with `events: [stream.demand]` to be told of the demand. Variables in a template are `{name}` or MediaMTX's `$MTX_NAME`; in an address they are percent-encoded and never allowed in the scheme, host or port.

## `sources:` - sockets of the sources that listen

Sources that wait for a sender to push at a port (the raw UDP and RTP sources
of the MPEG-TS family) share two keys. go2rtc 1.9.15 has no such section (it
listens for nothing but its own servers) and reads a file that carries one
unchanged; MediaMTX 1.21.3 has `udpReadBufferSize` (default: the operating
system's) and no bound on how many listening sources a path list holds.
`rtp://` and `udp+rtp://` listen in this build ([SOURCES.md](SOURCES.md#rtp-and-udprtp---an-encoder-pushes-rtp)),
and so do `udp://` and `udp+mpegts://` ([SOURCES.md](SOURCES.md#udp-and-udpmpegts---an-encoder-pushes-mpeg-ts));
the other sockets of the family follow. The keys are read, bounded and
refused out of range, and the listening sources take their buffer and their
slot from them.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `sources.udp_read_buffer_kib` | KiB | `4096` | 0 to 262144 | the receive buffer asked for each UDP listener: 4 MiB holds about 1.6 s of a 20 Mbit/s stream while the server is busy elsewhere. `0` leaves the operating system's (MediaMTX's default, 208 KiB on Linux, 64 KiB on Windows). The size the system granted is read back and a warning names both when it holds less than asked (Linux caps the ask at `net.core.rmem_max` and reports twice what it holds, which is halved before it is compared: raise that limit, or the buffer stays at its value). The buffer is the system's, not the process's: its worst case, with every listener flooded, is this key times `sources.max_listeners` (256 MiB at the defaults) |
| `sources.hls_allow_private_targets` | bool | `false` | `true`, `false` | (**oxrtc only**, D238) an HLS playlist may name a target in a more private network than itself: a playlist read from a public address that names a LAN, loopback, link-local (169.254.169.254, the cloud metadata address) or this server's own listener is refused with `target in a more private network than the playlist (<class>)`. Neither go2rtc 1.9.15 nor MediaMTX 1.21.3 guards the URLs a playlist names. A source says `#allow_private` for itself; the source's own URL is never refused, and this server's own API, RTSP and WebRTC ports stay refused on any setting unless the playlist is itself on loopback |
| `sources.max_listeners` | count | `64` | 1 to 1024 | listening sockets held at once, every listening source together; the next one is refused with `at most N listening sources at once` and the source retries as any source does. A listener holds its port whether or not a sender sends, so an unbounded list of them would bind every port of the host |

A UDP listener never sends, so it cannot be used to amplify; it has no
authentication (UDP has none to give), so it binds only the address the
source's URL names (`0.0.0.0` is a deliberate choice, said in the log), does
not share its port (`SO_REUSEADDR` is on only for a multicast group, where
sharing is the point), and takes a single sender when the URL names one
(`?source=`; a filter on the address, which a host on the same network can
forge). On Windows, another program of the same host can take the datagrams of
one address of a listener on `0.0.0.0` by binding that address at the same
port, as with MediaMTX: name the address the sender uses where that matters.

```yaml
sources:
  udp_read_buffer_kib: 16384   # an encoder that bursts
  max_listeners: 16
  hls_allow_private_targets: false   # an HLS playlist may not point inward
```

## `playback:` - recordings over HTTP (F19)

MediaMTX 1.21.3's playback server (`playback`, `playbackAddress`,
`playbackEncryption`/`playbackServerCert`/`playbackServerKey`,
`playbackAllowOrigins`, `playbackTrustedProxies`): the keys read, oxrtc's own
words. go2rtc 1.9.15 records nothing and has no such section. `/api/recordings/list`
and `/api/recordings/get` are always served under `api.listen` (API.md); this
section only adds the recordings' own listener and its bounds (`GET /api/recordings` and `/segments` list what is kept; until a store is wired to the
routes they answer an empty list, and `list` and `get` MediaMTX's own words
for an empty one, `no recording segments found`).

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `playback.listen` | address | none | an address | MediaMTX's own port for `/list` and `/get`, besides `/api/recordings/list` and `/get` under `api.listen`; none (the default) serves them under the API alone. Needs a credential (`api.username`/`api.password` or `api.token`): the start is refused otherwise, recordings never served to everyone |
| `playback.tls_listen` | address | none | with `playback.tls_cert`/`playback.tls_key` | the same over HTTPS |
| `playback.tls_cert` | PEM or path | none | with `playback.tls_listen` | as `api.tls_cert` |
| `playback.tls_key` | PEM or path | none | with `playback.tls_listen` | as `api.tls_key` |
| `playback.origin` | string or list | none (same host) | as `api.origin` (D59) | the pages that may read `playback.listen`'s answers; MediaMTX lets every page read by default, oxrtc none until listed, the same list shape and the same origin echoed with `Vary: Origin` |
| `playback.trusted_proxies` | address or list | none | as `api.trusted_proxies` | the peers whose `X-Forwarded-Proto` is believed on that listener, for the `url` a `list` writes |
| `playback.max_responses` | count | `32` | 1 and up | `get` responses being sent at once, every client together (the recording's own slots, apart from `api.max_connections`); one more is `503` |
| `playback.max_responses_per_ip` | count | `8` | 1 and up | of them, to one address |
| `playback.max_entries` | count | `10000` | 1 to 1000000 | most entries one `list` or `segments` answers, and the most files one `GET /api/recordings` shows together; more is the next page (`Link: ...; rel="next"`, oxrtc only: MediaMTX answers a list whole), or for `GET /api/recordings` the stream's newest files with its `segmentCount` |
| `playback.max_duration_seconds` | seconds | `86400` | 1 to 31536000 | the longest `get`: a `duration` past it is cut to it |

```yaml
playback:
  listen: ":9996"                # MediaMTX's own clients, unchanged
  origin: ["http://ha.lan:8123"]
  max_responses: 8
```

## `vendors:` - a cloud vendor's API base URL

The *only* place a cloud vendor driver (Ring, Wyze, Xiaomi, Ivideon,
Flussonic...) reads an override of its built-in API host from (C-ENDPOINT,
D89): never a source's own URL fragment, so that a stored account's token can
never be sent to a host an API caller named on the fly by giving a source a
different host than the file's. go2rtc 1.9.15 and MediaMTX 1.21.3 have no
such section: each vendor's host is a constant in the code
(`pkg/ring/api.go`'s `ringUrl`...). Most installations never set this; it
exists for a vendor's own staging host, and for the fake cloud this build's
tests run against.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `vendors.<name>.base_url` | string | — | an `http://` or `https://` URL with a host, at most 2048 bytes, no whitespace | overrides the built-in API host the driver named `<name>` (`ring`, `wyze`, `xiaomi`...) uses, for every request it makes. Unset: the driver's own default. A value that is not such a URL stops the start (it is never quoted in the error) |

```yaml
vendors:
  ring:
    base_url: https://ring.fixture.test   # a test fixture, never the real cloud
```

A vendor driver also keeps the credentials it rotates (an OAuth refresh token, a
session value) under a top-level section of its own, written by the server
itself when `api.allow_config_write` is on (`ring:`, `nest:`, `yandex:`,
`wyze:`, `xiaomi:`; D89): `<section>.<key>: "<value>"`, every other line of the
file kept, comments included. Those sections are accepted silently at start
(they are not unknown keys) and are never read back through `/api/config` by
a vendor name an API caller chose; with `api.allow_config_write` off, or no
file, the value lives in memory until the next restart. The values are
plaintext, as go2rtc keeps them: restrict the file's permissions.

## `log:`

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `log.level` | string | `info` | `trace`, `debug`, `info`, `warn`, `error`, `off` (`disabled`, `warning` and `none` too) | the level written to standard output for every module that has no `log.<module>` of its own, one line an event (`15:04:05.000 INF [api] message key=value`, go2rtc's three-letter levels). An unknown name is `info`, said at start. The newest lines (1 MiB) are also kept for `GET /api/log`, and what passes the level is all it holds, as go2rtc's ring |
| `log.<module>` | string | none | a level, as `log.level`; the module is one of the table below | one module's own level (go2rtc's `log.hls: trace`): its lines at that level, above or below `log.level`, and no other module's. At most 64 entries, a name of 1 to 32 of `a-z0-9_`. A name that is not a module is said in the log with the table (`log.apii is not a module: api, app, ...`) and ignored; a level that is not one is said, and `log.level` applies to that module. The dependencies that flood at debug (the WebRTC stack, the HTTP stack) stay capped at `info` whatever their module's level. Applied with the rest of the file at every start, and again at a restart |
| `log.format` | string | empty | `text`, `color`, `json`, `jsonl` or empty | the console's layout. Empty is `color` on a destination that is a terminal (`stdout` or `stderr`, each asked for itself) with `NO_COLOR` unset and (on Windows) `WT_SESSION` or `TERM` set, and `text` on every other one (a pipe, a file, the service), in the same run; a named format is taken whatever the output. `text` is go2rtc's line, `15:04:05.000 INF [rtsp] listen addr=127.0.0.1:8554` (the level is the second word: openIVR parses it); `color` is the same painted as go2rtc's (time dark grey, level green for info, yellow for warn, red for error and blue for trace, debug unpainted, the message bold, field names cyan); `json` is go2rtc's zerolog line, `{"level":"info","addr":"127.0.0.1:8554","time":1797266188429,"module":"rtsp","message":"[rtsp] listen"}`, with one key more, `module`, after `time` (a field named `level`, `time`, `message` or `module` is written `field_level`...; a name written twice keeps its first value); `jsonl` is MediaMTX's structured line, `{"timestamp":"2026-12-14T17:36:28.429+01:00","level":"INF","message":"[RTSP] listen addr=127.0.0.1:8554"}`, so a Loki or Logstash pipeline written for MediaMTX reads it unchanged (`DEB`, `INF`, `WAR`, `ERR`, and `TRC` for oxrtc's own trace; the fields follow the message as `key=value`). Every layout is one line, a control character is a space, a message is cut at 2 KiB, a value at 256 bytes, a line carries 16 fields, and what `GET /api/log` hides of a credential is hidden here too. `GET /api/log` keeps its JSON lines whatever the console says. An unknown name is said in the log (and refused by a reload) and the empty value stands |
| `log.time` | string | the format's own | `UNIXMS`, `UNIXMICRO`, `UNIXNANO`, `RFC3339` or empty (any case) | what a line's time is. Absent: `HH:MM:SS.mmm` local for `text` and `color`, `UNIXMS` for `json`; `jsonl` always has RFC 3339. A number is milliseconds, microseconds or nanoseconds since the epoch (a JSON number, in `text` the first word); `RFC3339` is `2026-12-14T17:36:28.429+01:00` with the zone's offset (`Z` for UTC; go2rtc 1.9.15 writes the literal `RFC5559` for this value, its option being a Go layout). Empty is no time at all, as go2rtc's. An unknown value is said in the log and the default stands |
| `log.output` | string | absent | `stdout`, `stderr`, `file`, `file:<path>` or empty | go2rtc's single destination. Absent (and no `log.destinations`) is `stdout`. `file` writes to `log.file`, `file:<path>` to that path (a Windows drive letter is part of the path). Empty is no sink: only the ring `GET /api/log` answers keeps the lines. Given together with `log.destinations`, the log goes to both. An unknown value is said in the log and refused by a reload; if none is left the log goes to standard output rather than nowhere. At exit, a destination that takes nothing (a pipe nobody reads) is waited for 2 s and left: a stop request always ends the process. |
| `log.destinations` | list | absent | `stdout`, `stderr`, `file` | MediaMTX's list (`logDestinations`), at most 16. Each destination has its own queue and writer thread, so a file on a stuck disk never starves standard output, and none of them ever blocks a request (a full queue drops the line and the next line written says how many were lost). An empty list is no sink. A repeated name is one sink. `syslog` and `journald` are not destinations yet and are said as unknown |
| `log.file` | string | `oxrtc.log` | a path | the file of the `file` destination, relative to the working directory (as go2rtc's `go2rtc.log` and MediaMTX's `mediamtx.log`). Opened for append, created with mode 0640 on Unix and with share-delete on Windows (a log shipper can read it and a rotating tool can rename it while it is open); the directory is made if it is missing, one level deep. **A file that cannot be opened refuses the start** (exit 1, the path named; MediaMTX does the same, go2rtc silently keeps no file) and a reload to such a file fails and keeps the sinks that run. The path comes from the configuration only, never from the API |
| `log.file_max_mib` | integer | `0` | `0` to `4096` | the size at which the file is rotated; `0` never (both references never rotate). At the limit the file is closed, `oxrtc.log.N` renamed up (`.1` is the newest, logrotate's names), the oldest beyond `log.file_keep` removed and a new file opened, in the writer thread and on Windows too (MediaMTX documents `logrotate` with `copytruncate`, which loses lines and does not exist on Windows). A rotation that is refused (a reader without share-delete holds a file) writes on to the current file, says so once a minute and tries again later. A path that is not a plain file (`/dev/stdout`, `/dev/null`, a pipe) is written to and never renamed. |
| `log.file_keep` | integer | `7` | `0` to `100` | the rotated files kept; `0` keeps none (the file starts over). A rotation that was cut short leaves a gap that the next one fills before it deletes anything |

The modules are the `[module]` of a line. They are the one table in `apps/oxrtc/src/logging/modules.rs` (a crate that logs is named there, a test holds it):

| Module | What logs under it |
|---|---|
| `api` | the HTTP API, the web interface, WHEP, `/api/ws`, the control routes |
| `app` | the binary itself: start, stop, the file, the supervisor |
| `streams` | the core: sources, the relay, the hub, retries |
| `rtsp` | the RTSP server and client, and the `retina` library's own lines |
| `webrtc` | the WebRTC server and its `str0m` stack |
| `ffmpeg` | the FFmpeg processes oxrtc starts |
| `hls`, `mp4`, `mjpeg` | those outputs of the API, split from `api` as go2rtc has them (`oxrtc_api::hls`, `oxrtc_api::mp4` and `fmp4`, `oxrtc_api::mjpeg`) |
| `http` | the HTTP client that reads `http://` sources |
| `net` | the UDP and multicast listeners |
| `rawfmt` | the raw byte formats read and written |
| `record` | recording |
| `rest` | the HTTPS client the vendor cloud sources send their REST calls through |
| `diag` | the span profiler (F21) |
| `metrics` | the `/metrics` page writer (F21) |
| `rtmp` | RTMP |
| `onvif` | WS-Discovery and the ONVIF device client |
| `tplink` | the Tapo and Vigi session layer |
| `hass` | the Home Assistant connection and the `hass:` camera adapters |
| `hooks` | the web hooks delivery engine (F23): an endpoint failing or recovering, events dropped (by endpoint name and reason, never the address) |

```yaml
log:
  level: warn
  hls: debug      # the HLS output's debug lines, besides the warnings
  rtsp: trace
```

## `app:` - the process and its configuration

oxrtc only. go2rtc 1.9.15 has no such section and reads its file once;
MediaMTX 1.21.3 reloads its file on any change with no limit on how often.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `app.reload_min_interval_ms` | milliseconds | `1000` | 0 to 3600000 | at most one reload runs per interval: `POST /api/reload` asked sooner is answered `429` with `Retry-After`. Read at start (a change of it waits for a restart). `0` turns the limit off; the one-at-a-time rule (`409`) stays. SIGHUP is not counted: a signal is the operator's own hand on the process. The watcher counts it too |
| `app.watch` | `true`/`false` | `true` | | the files are watched and reloaded when they change, as MediaMTX's are (its default too). Live: a reload that turns it off or on takes effect at the next look. `POST /api/reload` and SIGHUP work either way |
| `app.watch_poll_ms` | milliseconds | `500` | 100 to 60000 | how often the watcher looks at each file: the length, the modification time, which file it is (inode and device on Unix, creation time on Windows) and where its path leads (a link swapped for another, as a Kubernetes volume does, is a change). A file is read only when one of them moved. No event API is used, so it works on a Docker bind mount, a network file system and a Windows share. Live |
| `app.watch_settle_ms` | milliseconds | `300` | 0 to 10000 | a changed file must stay as it is for this long before it is read, so that a half-written file is never parsed. A writer that never stops (a byte every 10 ms) is waited for 10 seconds, then the file is read once as it is. Live |
| `app.strict` | `true`/`false` | `false` | | an unknown key or a `${NAME}` that is not set is an error, not a warning (MediaMTX's strictness; `--strict` sets it). MediaMTX refuses an unknown key always; go2rtc ignores one, and so does oxrtc unless asked, so that a go2rtc file with sections oxrtc lacks runs. `--strict` sets it as the last source, so it beats a file that says `false`. Read at every load: a reload under it refuses a file with an unknown key and keeps what runs |

The watcher looks at every file given with `-c` (at most 16, 1 MiB read of each)
and at the files directly inside `$CREDENTIALS_DIRECTORY` (at most 64), which a
`${}` may read. A reload follows a change only when the bytes changed: a `touch`
or a save of the same text does nothing (MediaMTX reloads, measured). A file
that vanishes (an editor's delete then create) is not a reload and stops nothing:
the log says once `configuration file X is gone: keeping the running
configuration`, and the file's return is a reload if its bytes differ. A file
that does not parse is one report and one error line, never repeated while the
bytes stay the same, and the next good write applies (MediaMTX exits on it,
measured). The log line a change leaves is MediaMTX's own,
`reloading configuration (file changed)`, followed by the reload's line
(`trigger` is `watch` in `GET /api/reload`). At most one reload runs per
`app.reload_min_interval_ms`, and a burst of writes is one reload.

```yaml
app:
  reload_min_interval_ms: 5000
  watch: true
  watch_poll_ms: 500
  watch_settle_ms: 300
```

## `profiling:` - the profiler's routes

oxrtc only (D152). go2rtc 1.9.15 has no profiler (its `/api/stack` is a
goroutine dump). MediaMTX 1.21.3 has `pprof: yes` and `pprofAddress`, and its
default lets a loopback caller profile with no credential (measured:
`/debug/pprof/` answers 200 to 127.0.0.1 under the default `authInternalUsers`).
oxrtc's section is off, has a credential of its own, and has no default that
opens it.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `profiling.enabled` | boolean | `false` | `true` or `false` | whether the `/debug/pprof` routes and `GET /api/v1/profile` exist; off, they answer `404` |
| `profiling.listen` | string | empty | an address (`":9999"`, `"127.0.0.1:9999"`) or empty | empty: the routes are on the API's own listener under `/debug/pprof` (and under `api.base_path`, with the API's connection limits, `X-Forwarded-For` and CORS). An address: a listener of its own, MediaMTX's `pprofAddress`, that serves the profiler and nothing else (a request for another path is `404`), with the listeners' limits (1,024 connections, 128 per address), timeouts and shutdown. Read at start |
| `profiling.token` | string | none | any text | a bearer token for the profiler alone: `Authorization: Bearer <token>`. The API's credential does not open the profiler, and this one does not open the API |
| `profiling.username` | string | none | any text | HTTP Basic user name for the profiler (`go tool pprof http://user:pass@host:9999/debug/pprof/heap`); needs `profiling.password` |
| `profiling.password` | string | none | any text | its password; needs `profiling.username` |
| `profiling.max_seconds` | seconds | `60` | 1 to 60 | the longest capture: `seconds=N` above it is `400`, never a capture of that length (Go's `net/http/pprof`, so MediaMTX, holds a request for any number of seconds). A request without `seconds`, or with `0`, is 30 seconds (`go tool pprof`'s own default), cut to this limit |
| `profiling.allow_unauthenticated` | boolean | `false` | `true` or `false` | the explicit opt-in to a profiler with no credential, said in the log at every start. `profiling.enabled: true` with no token and no user name and password, and no opt-in, refuses the start (`--check` and a reload say the same) |
| `profiling.sampler` | text | `spans` | `spans` or `native` | what `profile?seconds=N` records: `spans`, busy time per `prof_span!` site, on every platform; `native`, a signal-based CPU sampler of every thread's stack (Linux and macOS, a build with the `profiling-sampler` feature: any other start is refused with the reason). `native` (D170) puts code with no span in the profile, and on a build that cannot sample it is refused at the start with the reason and what to set instead (`--check` and a reload say the same); with the section off it asks nothing |
| `profiling.hz` | number | `99` | 1 to 1000 | the native sampler's rate in samples per second of CPU time; `spans` ignores it |

A change of the section waits for a restart. What the routes answer is in
`docs/API.md` ("The profiler"), how a profile is read is in
`docs/ARCHITECTURE.md` ("Profiling"), and what to build and run for each kind of
profile, on each system, is in [PROFILING.md](PROFILING.md).

```yaml
profiling:
  enabled: true
  listen: "127.0.0.1:9999"   # its own listener, loopback only
  token: ${PROFILER_TOKEN}
  max_seconds: 30
  # sampler: native   # a build with --features profiling-sampler (Linux, macOS)
  # hz: 99
```

## `metrics:` - the Prometheus page

oxrtc only (D166). go2rtc 1.9.15 has no metrics route (`GET /metrics` answers
`404`). MediaMTX 1.21.3 has `metrics: no`, `metricsAddress` (`:9998`) and
`metricsAllowOrigins`, and its default internal user lets a loopback caller
read the page with no credential (read in `conf.go`). oxrtc's section is off,
has a scrape-only credential of its own, and is never open unless the file
says `allow_unauthenticated: true`, loopback included.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `metrics.enabled` | boolean | `false` | `true` or `false` | whether the Prometheus page exists; off, it answers `404` (MediaMTX's `metrics: no`). Off, the section costs nothing: no route, no collector, no sampler. Read at start |
| `metrics.listen` | string | empty | an address (`"127.0.0.1:9998"`) or empty | empty: the page is on the API's own listener at `metrics.path`; an address (`127.0.0.1:9998`), a listener of its own that serves the page and nothing else (MediaMTX's `metricsAddress`), with the per-address and total connection limits and the deadlines of the API's. An address binds that listener at start with the limits of the API's (1,024 connections, 128 per address, the head timeout and the 5 s write deadline); a request there for any other path is `404` |
| `metrics.path` | string | `/metrics` | a path of letters, digits, `-`, `_`, `.` and `/` | where the page is: a path of letters, digits, `-`, `_`, `.` and `/`, at most 128 bytes, not under `/api`, `/debug`, `/static`, `/v3` or `/login`. Under `api.base_path` when the page is on the API's listener |
| `metrics.username` | string | none | any text | HTTP Basic user name of the scrape credential (Prometheus `basic_auth`); needs `metrics.password` |
| `metrics.password` | string | none | any text | its password; needs `metrics.username` |
| `metrics.token` | string | none | any text | a bearer token that reads the page and nothing else (Prometheus `authorization`): `Authorization: Bearer <token>`; with neither it nor a user name, the page is refused at start unless `allow_unauthenticated` is set. The credential reads the page and nothing else: it opens no API route, and the API's own credential reads the page too only on the API's listener (it can do more). Compared in constant time and never written to a log. A wrong one is `401`, and from one address group at most five a minute before it is `429` with `Retry-After` |
| `metrics.allow_unauthenticated` | boolean | `false` | `true` or `false` | the explicit opt-in to a page with no credential, loopback included (MediaMTX's default lets 127.0.0.1 read it), said in the log at every start. `metrics.enabled: true` with no token and no user name and password, and no opt-in, refuses the start (`--check` and a reload say the same) |
| `metrics.compat` | boolean | `true` | `true` or `false` | MediaMTX 1.21.3's families, name for name with its labels (`paths`, `rtsp_sessions`, `paths_inbound_bytes`...), so that its community dashboards run against oxrtc; `false` leaves oxrtc's own `oxrtc_*` families only. The names, labels, section comments and zero rows are measured on MediaMTX 1.21.3 (`docs/COMPATIBILITY.md`). `?type=` and the thirteen filters of MediaMTX work as there, and a filtered page holds MediaMTX's families alone |
| `metrics.sessions` | boolean | `true` | `true` or `false` | the per-session series of MediaMTX's families (`rtsp_sessions{id=...}`, one row for each reader), bounded by `max_series`; `false` keeps the paths and the aggregates |
| `metrics.max_series` | count | `20000` | 1 to 200000 | the most series a page holds: beyond it new series are dropped in a stable order and counted in `oxrtc_metrics_series_dropped`, so streams or sessions an attacker creates cannot make the page grow without bound. oxrtc's own families come first, so that what an attacker creates in thousands is what the cap cuts |
| `metrics.cache_ms` | milliseconds | `250` | 0 to 60000 | scrapes within this time share one render; `0` renders at every scrape (one at a time all the same). Concurrent scrapes (16 pages at most are kept) share the page made within it, so that ten dashboards cost one render |
| `metrics.origin` | string or list | none | empty, `*`, an origin `scheme://host[:port]` or a list of origins (as `api.origin`) | which web pages may read the page from another origin (MediaMTX's `metricsAllowOrigins`), with the rules of `api.origin`: `*`, an origin or a list of them, each answered `Access-Control-Allow-Origin` and a preflight `204` without a credential; empty, none. The API's `api.origin` does not apply to this page, nor this one to the API |
| `metrics.gzip` | boolean | `true` | `true` or `false` | compress the page for a reader that sends `Accept-Encoding: gzip` (Prometheus does); made once for the readers that share a render |

A change of the section waits for a restart. What the page holds is in
`docs/API.md` ("The metrics page"), how it is built in `docs/ARCHITECTURE.md`
("Metrics"), and what a MediaMTX dashboard finds in it in
`docs/COMPATIBILITY.md`.

```yaml
metrics:
  enabled: true
  listen: "127.0.0.1:9998"   # its own listener, loopback only
  token: ${SCRAPE_TOKEN}
  max_series: 20000
```

## `paths:` - MediaMTX's path sections

MediaMTX 1.21.3's notation, read with its keys, units and refusals
([PATHS.md](PATHS.md) lists every key with its type and default). `pathDefaults:`
(a map of settings, not a key of its own in the table below) is what every entry
starts from. A literal entry that gives a source is a stream beside the file's
`streams:` (one name in both merges, both giving a source is refused; a `paths:`
source is held from the start, a `streams:` one waits for a reader; D196, and
"With `streams:`" in [PATHS.md](PATHS.md)); patterns and `all_others` are read
and checked and wait for the hub to resolve names. go2rtc 1.9.15 has no such
section.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `paths.<name>` | map | none | at most 1024 entries | one path: a plain name, a name that starts with `~` (a regular expression) or `all_others`; its keys are [PATHS.md](PATHS.md)'s. An empty entry is all defaults, a key given twice or not in the table is refused naming the closest one, and an error never holds a value |

```yaml
pathDefaults:
  sourceOnDemand: yes
paths:
  cam1:
    source: rtsp://camera.local/stream
```

## `env:` - values for `${NAME}`

go2rtc's section, read as it reads it: names and values that `${NAME}` finds
before the credentials directory and the process environment. It is read from
the raw text of each file as the file is loaded, so a later file sees an
earlier one's. A value is a text, a number or a boolean (a list or a map is
skipped with a warning); a name follows the rule of the substitution above;
at most 256 names a file. Every value is registered as a secret. The values are
used as written: a `${...}` inside one is not expanded when another name
finds it.

| Key | Type | Default | Range | What it does |
|---|---|---|---|---|
| `env.<NAME>` | text | none | a value of any length up to 1 MiB | what `${NAME}` becomes where no `env:` of an earlier file already gave it; hidden from the log |

```yaml
env:
  CAM_PASS: s3cret
streams:
  garden: rtsp://admin:${CAM_PASS}@192.168.1.20/stream1
```

## Not read: go2rtc's other keys

A go2rtc file may carry these; oxrtc warns about each and goes on.

| go2rtc key | Here |
|---|---|
| `api.static_dir` | the web interface is served from the binary; a directory of files is never read |
| `api.allow_paths` | the `api.allow_*` switches instead, each route that changes the server off until the file allows it |
| `rtsp.default_query` | a reader with no query gets every track; give the query in the URL (`?video&audio`) |
| `app.modules`, `exec:`, `echo`, `expr` | no module can run a program: `exec:`, `echo:` and `expr:` sources are refused |
| `srtp:`, `homekit:`, `onvif:`, `ngrok:`, `webtorrent:` | not served yet ([PARITY.md](PARITY.md) names the milestone of each) |
